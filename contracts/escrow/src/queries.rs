//! Read-only views over escrow, fee, and contract-wide state.

use crate::internal::*;
use crate::types::Message;
use crate::*;
use soroban_sdk::{contractimpl, token, Address, Env, Vec};

#[contractimpl]
impl Escrow {
    /// Retrieves messages for a given escrow with pagination.
    ///
    /// Returns [`ContractError::EscrowNotFound`] when `escrow_id` does not
    /// exist, so a missing escrow is distinguishable from a valid escrow that
    /// simply has no messages (which returns an empty `Vec`).
    ///
    /// `limit` is **silently clamped** to `MAX_MESSAGES_PER_PAGE` (50), not
    /// rejected — a caller passing `limit = 1000` gets at most 50 messages
    /// back with no error or indication that truncation occurred. Callers
    /// must page by the *returned* `Vec`'s length, not by the `limit` they
    /// requested: advance `start` by `result.len()` and stop once a page
    /// comes back shorter than 50. See "Reading message pages" in
    /// [`docs/INTEGRATION_GUIDE.md`](../../../docs/INTEGRATION_GUIDE.md) for
    /// a worked pagination loop.
    pub fn get_messages(
        env: Env,
        escrow_id: u64,
        start: u64,
        limit: u64,
    ) -> Result<Vec<Message>, ContractError> {
        load_escrow(&env, escrow_id)?;

        let max_limit = if limit > crate::MAX_MESSAGES_PER_PAGE {
            crate::MAX_MESSAGES_PER_PAGE
        } else {
            limit
        };
        // Only the message count is loaded up front; each message is then read
        // through its own `Message(escrow_id, index)` key. Cost is therefore
        // proportional to the requested page, not the whole thread.
        let total = u64::from(storage::read_message_count(&env, escrow_id));
        let mut result = Vec::new(&env);
        if start >= total {
            return Ok(result);
        }
        let end = (start + max_limit).min(total);
        let mut i = start;
        while i < end {
            // `total` came from a u32 count, so every index in range fits.
            let Ok(index) = u32::try_from(i) else { break };
            if let Some(message) = storage::read_message_at(&env, escrow_id, index) {
                result.push_back(message);
            }
            i += 1;
        }
        Ok(result)
    }

    /// Returns the full list of tokens and amounts for a basket escrow.
    /// Returns `None` if the escrow does not exist. Returns `Some(empty Vec)`
    /// for single-token escrows (created via `create_escrow`). Returns
    /// `Some(Vec<TokenEntry>)` for basket escrows. Returns
    /// `BasketIndexOutOfBounds` if stored basket data exceeds the physical cap.
    pub fn get_basket_tokens(
        env: Env,
        escrow_id: u64,
    ) -> Result<Option<Vec<TokenEntry>>, ContractError> {
        // Check if escrow exists first
        if load_escrow(&env, escrow_id).is_err() {
            return Ok(None);
        }
        // Return Some(Vec) - empty for single-token, populated for basket.
        // The query ABI stays `Vec<TokenEntry>`; the bounded wrapper is an
        // internal storage representation only.
        Ok(Some(load_basket_tokens(&env, escrow_id)?.into_inner()))
    }

    /// Returns pledged versus custodied balances for every token in a basket
    /// escrow.
    ///
    /// `pledged_amount` is the amount still locked for the escrow's lifetime:
    /// the recorded entry amount while the escrow holds buyer funds
    /// (`Funded`, `Shipped`, `Disputed`, `RefundRequested`,
    /// `PendingFinalization`), and `0` before funding (`Pending`) and after
    /// every terminal transition (`Completed`, `Refunded`, `Canceled`,
    /// `Expired`) — the stored basket definition itself is immutable, so the
    /// state decides whether those tokens are still escrowed. `contract_balance`
    /// is always the contract's live SEP-41 balance for the token, so
    /// integrators can tell whether the basket has been funded, partially
    /// paid out, or already drained.
    ///
    /// Reverts with [`ContractError::EscrowNotFound`] if `escrow_id` does not
    /// exist. Single-token escrows have no stored basket and return an empty
    /// vector. Read-only: the only state touched is the TTL extension of the
    /// basket entry.
    pub fn get_basket_balances(
        env: Env,
        escrow_id: u64,
    ) -> Result<Vec<TokenBalanceInfo>, ContractError> {
        let escrow = load_escrow(&env, escrow_id)?;

        // Funds are only escrowed while the escrow is live: `Pending` has not
        // been funded yet and every terminal state has already paid out (or
        // returned) them, so the locked amount is zero in both cases.
        let funds_locked = matches!(
            escrow.state,
            EscrowState::Funded
                | EscrowState::Shipped
                | EscrowState::Disputed
                | EscrowState::RefundRequested
                | EscrowState::PendingFinalization
        );

        let basket_tokens = load_basket_tokens(&env, escrow_id)?;
        let contract = env.current_contract_address();
        let mut balances = Vec::new(&env);
        for i in 0..basket_tokens.len() {
            let entry = basket_tokens
                .get(i)
                .ok_or(ContractError::BasketIndexOutOfBounds)?;
            let contract_balance = token::Client::new(&env, &entry.token).balance(&contract);
            balances.push_back(TokenBalanceInfo {
                token: entry.token,
                pledged_amount: if funds_locked { entry.amount } else { 0 },
                contract_balance,
            });
        }
        Ok(balances)
    }

    /// Returns the appeal fee, in token units, that the *next*
    /// `appeal_dispute` call on `escrow_id` would charge the appellant.
    ///
    /// Read-only preview for wallets and resolver portals: the fee escalates
    /// with the appeal round (`round = appeal_count + 1` charges
    /// `round * appeal_fee_bps`, capped at `BASIS_POINTS`) and is computed on
    /// the reconstructed funded principal, exactly as `appeal_dispute` will
    /// charge it — both paths share `compute_appeal_fee`, so the preview can
    /// never diverge from the enforced amount. The base rate is also
    /// queryable via `get_appeal_fee`.
    ///
    /// Reverts with `EscrowNotFound` / `DisputeNotFound` for unknown ids,
    /// `MaxAppealsReached` when no appeals remain, or the same arithmetic
    /// errors `appeal_dispute` can hit. Callable by anyone; mutates nothing.
    pub fn calculate_appeal_fee(env: Env, escrow_id: u64) -> Result<i128, ContractError> {
        let escrow = load_escrow(&env, escrow_id)?;
        let dispute = load_dispute(&env, escrow_id)?;
        if dispute.appeal_count >= crate::read_max_appeals(&env) {
            return Err(ContractError::MaxAppealsReached);
        }
        let (fee, _, _) = compute_appeal_fee(
            &env,
            escrow.amount,
            dispute.arbitration_fee,
            dispute.resolver_fee,
            next_round,
            dispute.appeal_count,
        )?;
        Ok(fee)
    }

    /// Returns the full escrow record for `escrow_id`. Reverts with
    /// `EscrowNotFound` if it does not exist.
    pub fn get_escrow(env: Env, escrow_id: u64) -> Result<EscrowData, ContractError> {
        load_escrow(&env, escrow_id)
    }

    /// Returns an escrow record after authenticating `caller`. Buyers,
    /// payees, resolvers, and the contract admin receive the original notes;
    /// other authenticated callers receive the same record with notes masked.
    pub fn get_escrow_private(
        env: Env,
        caller: Address,
        escrow_id: u64,
    ) -> Result<EscrowData, ContractError> {
        caller.require_auth();

        let mut escrow = load_escrow(&env, escrow_id)?;
        let is_buyer = escrow.buyer.as_ref() == Some(&caller);
        let is_payee = escrow
            .payees
            .inner
            .iter()
            .any(|payee| payee.address == caller);
        let is_resolver = escrow.resolvers.contains(&caller);
        let is_admin = require_admin(&env).is_ok_and(|admin| admin == caller);

        if !(is_buyer || is_payee || is_resolver || is_admin) {
            escrow.notes = soroban_sdk::String::from_str(&env, "");
        }

        Ok(escrow)
    }

    /// Returns the full state transition history for an escrow as
    /// `(state, ledger_timestamp)` pairs, oldest first.
    ///
    /// Outcomes:
    /// - missing escrow => `EscrowNotFound` (never an empty `Vec`);
    /// - existing escrow => a **non-empty** `Vec`, because creation records a
    ///   `Pending` entry via `append_state_history`, so a freshly created
    ///   escrow always starts with `Pending`. Once an escrow has accumulated
    ///   more than `MAX_STATE_HISTORY_ENTRIES` transitions the oldest entries
    ///   are pruned, so `Pending` is only guaranteed first until that cap.
    pub fn get_state_history(
        env: Env,
        escrow_id: u64,
    ) -> Result<Vec<(EscrowState, u64)>, ContractError> {
        // Verify escrow exists first - this returns EscrowNotFound if missing
        load_escrow(&env, escrow_id)?;
        // Load history without extending TTL for non-matching escrows
        Ok(load_state_history_no_ttl(&env, escrow_id))
    }

    /// Retrieves all escrow IDs associated with a specific buyer.
    ///
    /// Uses the paged `BuyerEscrowIndex` if it has entries; IDs are returned in
    /// ascending order. Otherwise falls back to scanning at most the 1000 most
    /// recent escrow IDs (`counter - 1` down to `counter - 1000`) to avoid
    /// budget exhaustion. The fallback therefore **silently omits** a buyer's
    /// escrows older than that window on contracts with more than 1000
    /// escrows, and still returns ascending order. The scan avoids extending
    /// TTL for non-matching escrows.
    ///
    /// Migration recipe: the index is populated on `fund_escrow`, so escrows
    /// funded before the index existed are only reachable via the fallback.
    /// To backfill, an upgrade/migration step should, for each buyer, collect
    /// their escrow IDs (e.g. from off-chain event history) in ascending order
    /// and call `storage::write_buyer_escrow_index(env, &buyer, &ids)`. Once
    /// every buyer is backfilled the fallback is never taken for them.
    pub fn get_escrows_by_buyer(env: Env, buyer: Address) -> Vec<u64> {
        // Preferred path: the paged buyer index, populated on funding.
        let indexed = storage::read_buyer_escrow_index(&env, &buyer);
        if !indexed.is_empty() {
            return indexed;
        }
        let mut result = Vec::new(&env);
        let counter: u64 = env
            .storage()
            .instance()
            .get(&DataKey::EscrowCounter)
            .unwrap_or(1);

        let max_iterations = 1000;
        // Scan the most recent max_iterations escrows. `zip` bounds the scan
        // without a manual counter. The `has` check avoids extending TTL for
        // non-matching escrows.
        for (id, _) in (1..counter).rev().zip(0..max_iterations) {
            // Check if escrow key exists without TTL extension
            let key = DataKey::Escrow(id);
            if env.storage().persistent().has(&key) {
                // Only extend TTL if this escrow matches the buyer
                if let Ok(escrow) = load_escrow(&env, id) {
                    if escrow.buyer.as_ref() == Some(&buyer) {
                        result.push_back(id);
                    }
                }
            }
        }
        // build in ascending order
        let mut ascending = Vec::new(&env);
        for i in (0..result.len()).rev() {
            if let Some(id) = result.get(i) {
                ascending.push_back(id);
            }
        }
        ascending
    }

    /// Batch view: return escrows for the supplied IDs in the same order.
    ///
    /// - A missing ID yields `None` in its slot, so the result is positionally
    ///   aligned with the (possibly truncated) input.
    /// - Input is capped at `MAX_IDS_PER_QUERY` (50). IDs beyond the cap are
    ///   **truncated**, not rejected: only the first `MAX_IDS_PER_QUERY` are
    ///   looked up and the result has at most that many slots.
    pub fn get_escrows_by_ids(
        env: Env,
        ids: soroban_sdk::Vec<u64>,
    ) -> soroban_sdk::Vec<Option<EscrowData>> {
        let mut result: soroban_sdk::Vec<Option<EscrowData>> = soroban_sdk::Vec::new(&env);
        let limit = ids.len().min(crate::MAX_IDS_PER_QUERY);

        for i in 0..limit {
            let Some(id) = ids.get(i) else {
                result.push_back(None);
                continue;
            };
            match load_escrow(&env, id) {
                Ok(escrow) => result.push_back(Some(escrow)),
                Err(_) => result.push_back(None),
            }
        }
        result
    }

    /// Returns the current fee configuration.
    pub fn get_fee_config(env: Env) -> FeeConfig {
        read_fee_config(&env)
    }

    /// Retrieves a page of escrow IDs associated with a specific vendor
    /// (seller).
    ///
    /// Ordering is **ascending** (oldest escrow first, i.e. creation order).
    /// `start` is a zero-based offset into that list and `limit` is clamped to
    /// `MAX_ESCROWS_PER_PAGE` (50). An out-of-range `start` or a zero `limit`
    /// returns an empty `Vec`. To walk a full index, call repeatedly with
    /// `start += returned.len()` until an empty page comes back.
    pub fn get_escrows_by_vendor(env: Env, vendor: Address, start: u64, limit: u64) -> Vec<u64> {
        storage::read_vendor_escrow_index_page(
            &env,
            &vendor,
            start,
            limit.min(crate::MAX_ESCROWS_PER_PAGE),
        )
    }

    /// Retrieves a page of escrow IDs associated with a specific seller.
    ///
    /// Alias of [`Self::get_escrows_by_vendor`]: same ascending (creation)
    /// order, same `(start, limit)` semantics, same `MAX_ESCROWS_PER_PAGE` cap.
    pub fn get_escrows_by_seller(env: Env, seller: Address, start: u64, limit: u64) -> Vec<u64> {
        storage::read_vendor_escrow_index_page(
            &env,
            &seller,
            start,
            limit.min(crate::MAX_ESCROWS_PER_PAGE),
        )
    }

    /// Returns on-chain counters for escrow lifecycle events.
    ///
    /// The counters are stored sharded across persistent-storage buckets (see
    /// `increment_sharded_counter`) to avoid a single contended instance key;
    /// this view re-aggregates them, including any value written by a
    /// pre-sharding deployment.
    ///
    /// Dispute accounting: `total_disputed` counts **unique escrows** that
    /// were ever disputed (an appeal does not re-increment it), while
    /// `total_appeals` counts every appeal cycle across the contract. An
    /// escrow disputed once and appealed twice contributes `1` to
    /// `total_disputed` and `2` to `total_appeals`.
    pub fn get_stats(env: Env) -> ContractStats {
        ContractStats {
            total_created: read_counter_total(&env, COUNTER_KIND_CREATED, &DataKey::TotalCreated),
            total_completed: read_counter_total(
                &env,
                COUNTER_KIND_COMPLETED,
                &DataKey::TotalCompleted,
            ),
            total_disputed: read_counter_total(
                &env,
                COUNTER_KIND_DISPUTED,
                &DataKey::TotalDisputed,
            ),
            total_refunded: read_counter_total(
                &env,
                COUNTER_KIND_REFUNDED,
                &DataKey::TotalRefunded,
            ),
            // Appeals have no pre-sharding history, so only the shards count.
            total_appeals: read_sharded_counter_total(&env, COUNTER_KIND_APPEALS),
        }
    }

    /// Returns publicly-readable contract configuration: protocol fee,
    /// arbitration fee, pause state, and total escrow count. Callable by anyone.
    pub fn get_public_config(env: Env) -> PublicContractConfig {
        // Issue #828 (kept intentionally — see Issue re: rent cost on this
        // read-only view): extends instance TTL to prevent archival of the
        // contract instance (Admin, GlobalConfig, EscrowCounter, and every
        // other `DataKey::*` instance-storage singleton) via frequent
        // off-chain polling of this view.
        //
        // This is NOT redundant with other entry points: most mutating admin
        // setters write `GlobalConfig` through `update_global_config` /
        // `write_global_config` (`storage.rs`) WITHOUT calling
        // `extend_instance_ttl`. The only other call sites are `migrate`
        // (`admin.rs`, run at most once per upgrade) and the timelock
        // proposal read/write helpers (`storage.rs`, only hit by the rare
        // 24h-delayed admin queue/execute flow). In practice, this read-only
        // view is the *primary* defense keeping instance storage alive
        // between deployments — removing it would trade a small, bounded
        // per-call rent cost (one `extend_ttl` host call) for a real risk of
        // instance-storage archival (which would make the whole contract
        // unusable until restored) on any deployment not otherwise exercised
        // by admin or timelock calls. Keep this extension; do not remove it
        // without first wiring TTL extension into the common mutating paths
        // (`create_escrow`, `fund_escrow`, etc.) as a replacement anti-
        // archival mechanism.
        storage::extend_instance_ttl(&env);

        let fee_config = read_fee_config(&env);
        let paused = crate::storage::read_global_config(&env).state_flags
            & crate::types::GLOBAL_CONFIG_FLAG_PAUSED
            != 0;

        let current_counter: u64 = env
            .storage()
            .instance()
            .get(&DataKey::EscrowCounter)
            .unwrap_or(1);
        let escrow_count = current_counter.saturating_sub(1);

        PublicContractConfig {
            fee_bps: fee_config.protocol_fee_bps,
            arbitration_fee_bps: fee_config.arbitration_fee_bps,
            paused,
            escrow_count,
        }
    }

    /// Returns admin-only contract configuration: admin address, protocol
    /// fee, arbitration fee, fee collector, and total escrow count. Requires
    /// the caller to authenticate as the current admin. Reverts with
    /// `NotInitialized` if the contract has not been initialized.
    pub fn get_contract_config(env: Env) -> Result<ContractConfig, ContractError> {
        let admin = require_admin(&env)?;
        admin.require_auth();

        let fee_config = read_fee_config(&env);
        let fee_collector: Address = crate::storage::read_global_config(&env)
            .fee_collector
            .ok_or(ContractError::NotInitialized)?;
        let escrow_count: u64 = env
            .storage()
            .instance()
            .get(&DataKey::EscrowCounter)
            .unwrap_or(1u64)
            .saturating_sub(1);
        Ok(ContractConfig {
            admin,
            fee_bps: fee_config.protocol_fee_bps,
            arbitration_fee_bps: fee_config.arbitration_fee_bps,
            fee_collector,
            escrow_count,
        })
    }

    /// Returns the retained on-chain upgrade records, oldest first.
    ///
    /// Each entry is an [`UpgradeRecord`] appended by `execute_upgrade` and
    /// is immutable after insertion. The history is a bounded ring buffer of
    /// `MAX_UPGRADE_HISTORY_RECORDS` entries (issue #1458): once full, the
    /// oldest record is evicted on each upgrade, so this view returns the most
    /// recent upgrades rather than the complete history. Returns an empty
    /// `Vec` if the contract has never been upgraded. Reading extends the
    /// entry's TTL so the audit log does not silently expire.
    pub fn get_upgrade_history(env: Env) -> soroban_sdk::Vec<crate::types::UpgradeRecord> {
        storage::read_upgrade_history(&env)
    }
}
