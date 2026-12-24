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
        // Verify escrow exists without extending TTL (pure read).
        peek_escrow(&env, escrow_id)?;
        // Load history without extending TTL for non-matching escrows
        Ok(load_state_history_no_ttl(&env, escrow_id))
    }

    /// Returns a bounded page of an escrow's state transition history as
    /// `(state, ledger_timestamp)` pairs, oldest first (issue #1491).
    ///
    /// `limit` is clamped to `MAX_MESSAGES_PER_PAGE` (50). Returns
    /// `EscrowNotFound` if `escrow_id` does not exist; returns an empty `Vec`
    /// when `start` is past the end of the retained history or `limit == 0`.
    pub fn get_state_history_page(
        env: Env,
        escrow_id: u64,
        start: u64,
        limit: u64,
    ) -> Result<Vec<(EscrowState, u64)>, ContractError> {
        peek_escrow(&env, escrow_id)?;
        let history = load_state_history_no_ttl(&env, escrow_id);
        let max_limit = limit.min(crate::MAX_MESSAGES_PER_PAGE);
        let total = u64::from(history.len());
        let mut page = Vec::new(&env);
        if start >= total || max_limit == 0 {
            return Ok(page);
        }
        let end = start.saturating_add(max_limit).min(total);
        let mut i = start;
        while i < end {
            let Ok(idx) = u32::try_from(i) else { break };
            if let Some(entry) = history.get(idx) {
                page.push_back(entry);
            }
            i += 1;
        }
        Ok(page)
    }

    /// Retrieves all escrow IDs associated with a specific buyer using
    /// deterministic paged index reads (no fallback linear scan across storage;
    /// issue #1491).
    ///
    /// The index is populated on `fund_escrow`. For escrows created before the
    /// index existed or never funded via `fund_escrow`, call the admin-gated
    /// [`Self::backfill_buyer_index_range`] migration helper.
    pub fn get_escrows_by_buyer(env: Env, buyer: Address) -> Vec<u64> {
        storage::read_buyer_escrow_index(&env, &buyer)
    }

    /// Admin-gated migration helper that scans an explicit escrow ID range
    /// `[start_id, end_id]` (inclusive) and appends any unindexed escrows with
    /// an assigned buyer to that buyer's paged index (issue #1491).
    ///
    /// Returns the number of newly indexed entries. Uses pure `peek_escrow`
    /// reads so non-matching escrows incur no TTL-extension writes.
    pub fn backfill_buyer_index_range(
        env: Env,
        start_id: u64,
        end_id: u64,
    ) -> Result<u32, ContractError> {
        let admin = require_admin(&env)?;
        admin.require_auth();
        if start_id == 0 || end_id < start_id {
            return Err(ContractError::InvalidAmount);
        }
        let mut backfilled = 0u32;
        let mut id = start_id;
        loop {
            if let Ok(escrow) = peek_escrow(&env, id) {
                if let Some(buyer) = escrow.buyer {
                    let existing = storage::read_buyer_escrow_index(&env, &buyer);
                    if !existing.contains(id) {
                        storage::append_buyer_escrow_index(&env, &buyer, id);
                        backfilled = backfilled.saturating_add(1);
                    }
                }
            }
            if id == end_id {
                break;
            }
            id += 1;
        }
        Ok(backfilled)
    }

    /// Batch view: return escrows for the supplied IDs in the same order.
    ///
    /// - A missing ID yields `None` in its slot, so the result is positionally
    ///   aligned with the (possibly truncated) input.
    /// - Input is capped at `MAX_IDS_PER_QUERY` (50). IDs beyond the cap are
    ///   **truncated**, not rejected: only the first `MAX_IDS_PER_QUERY` are
    ///   looked up and the result has at most that many slots.
    /// - Uses pure `peek_escrow` reads so simulation calls incur no persistent
    ///   TTL-extension writes (issue #1492).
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
            match peek_escrow(&env, id) {
                Ok(escrow) => result.push_back(Some(escrow)),
                Err(_) => result.push_back(None),
            }
        }
        result
    }

    /// Tolerant batch view that rejects batches larger than `MAX_IDS_PER_QUERY`
    /// (50) with `InputTooLong` and returns `None` for any missing or expired
    /// escrow ID without reverting the entire call (issue #1492).
    ///
    /// Uses pure `peek_escrow` reads so simulation calls incur no persistent
    /// TTL-extension writes.
    pub fn get_escrows_by_ids_optional(
        env: Env,
        ids: soroban_sdk::Vec<u64>,
    ) -> Result<soroban_sdk::Vec<Option<EscrowData>>, ContractError> {
        if ids.len() > crate::MAX_IDS_PER_QUERY {
            return Err(ContractError::InputTooLong);
        }
        let mut result: soroban_sdk::Vec<Option<EscrowData>> = soroban_sdk::Vec::new(&env);
        for id in ids.iter() {
            match peek_escrow(&env, id) {
                Ok(escrow) => result.push_back(Some(escrow)),
                Err(_) => result.push_back(None),
            }
        }
        Ok(result)
    }

    /// Returns whether the contract has been initialized (safe to call prior
    /// to `initialize` for deployment health-check probes; issue #1494).
    pub fn is_contract_initialized(env: Env) -> bool {
        storage::is_initialized(&env)
    }

    /// Returns the current fee configuration. Reverts with `NotInitialized`
    /// if the contract has not been initialized (issue #1494).
    pub fn get_fee_config(env: Env) -> Result<FeeConfig, ContractError> {
        if !storage::is_initialized(&env) {
            return Err(ContractError::NotInitialized);
        }
        Ok(read_fee_config(&env))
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

    /// Retrieves a page of *active* (non-terminal) escrow IDs for `vendor`
    /// (issue #1493). Separate from the monotonic full-history
    /// [`Self::get_escrows_by_vendor`] index so pruning terminal escrows via
    /// [`Self::prune_terminal_escrows`] never shifts historical cursors.
    pub fn get_active_escrows_by_vendor(
        env: Env,
        vendor: Address,
        start: u64,
        limit: u64,
    ) -> Vec<u64> {
        storage::read_active_vendor_escrow_index_page(
            &env,
            &vendor,
            start,
            limit.min(crate::MAX_ESCROWS_PER_PAGE),
        )
    }

    /// Compacts terminal (`Completed`/`Refunded`/`Canceled`/`Expired`) escrow
    /// IDs out of `user`'s active vendor and buyer index pages while leaving
    /// the monotonic full-history `VendorEscrow` / `BuyerEscrow` indexes and
    /// `Escrow(id)` records untouched (issue #1493).
    ///
    /// Inspects up to `limit` entries (clamped to `MAX_ESCROWS_PER_PAGE`) per
    /// active index, emits `IndexPruned` when at least one ID is removed, and
    /// returns the total number of pruned entries.
    pub fn prune_terminal_escrows(
        env: Env,
        user: Address,
        limit: u64,
    ) -> Result<u32, ContractError> {
        let cap = u32::try_from(limit.min(crate::MAX_ESCROWS_PER_PAGE)).unwrap_or(u32::MAX);
        if cap == 0 {
            return Ok(0);
        }

        let mut pruned_total = 0u32;

        // Compact vendor active index.
        let vendor_ids = storage::read_active_vendor_escrow_index(&env, &user);
        let mut vendor_kept = Vec::new(&env);
        let mut vendor_pruned = 0u32;
        let mut inspected = 0u32;
        for id in vendor_ids.iter() {
            if inspected < cap {
                inspected += 1;
                let remove = match peek_escrow(&env, id) {
                    Ok(escrow) => is_terminal_state(&escrow.state),
                    Err(ContractError::EscrowNotFound) => true,
                    Err(_) => false,
                };
                if remove {
                    vendor_pruned += 1;
                    continue;
                }
            }
            vendor_kept.push_back(id);
        }
        if vendor_pruned > 0 {
            storage::write_active_vendor_escrow_index(&env, &user, &vendor_kept);
            pruned_total = pruned_total.saturating_add(vendor_pruned);
        }

        // Compact buyer active index.
        let buyer_ids = storage::read_active_buyer_escrow_index(&env, &user);
        let mut buyer_kept = Vec::new(&env);
        let mut buyer_pruned = 0u32;
        inspected = 0;
        for id in buyer_ids.iter() {
            if inspected < cap {
                inspected += 1;
                let remove = match peek_escrow(&env, id) {
                    Ok(escrow) => is_terminal_state(&escrow.state),
                    Err(ContractError::EscrowNotFound) => true,
                    Err(_) => false,
                };
                if remove {
                    buyer_pruned += 1;
                    continue;
                }
            }
            buyer_kept.push_back(id);
        }
        if buyer_pruned > 0 {
            storage::write_active_buyer_escrow_index(&env, &user, &buyer_kept);
            pruned_total = pruned_total.saturating_add(buyer_pruned);
        }

        if pruned_total > 0 {
            let remaining = vendor_kept.len().saturating_add(buyer_kept.len());
            emit_index_pruned(&env, user, pruned_total, remaining);
        }

        Ok(pruned_total)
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
    ///
    /// Reverts with `NotInitialized` if the contract has not been initialized
    /// (issue #1494).
    pub fn get_stats(env: Env) -> Result<ContractStats, ContractError> {
        if !storage::is_initialized(&env) {
            return Err(ContractError::NotInitialized);
        }
        Ok(ContractStats {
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
        })
    }

    /// Returns publicly-readable contract configuration: protocol fee,
    /// arbitration fee, pause state, and total escrow count. Callable by anyone.
    /// Reverts with `NotInitialized` if the contract has not been initialized
    /// (issue #1494).
    pub fn get_public_config(env: Env) -> Result<PublicContractConfig, ContractError> {
        if !storage::is_initialized(&env) {
            return Err(ContractError::NotInitialized);
        }
        // Issue #828 (kept intentionally — see Issue re: rent cost on this
        // read-only view): extends instance TTL to prevent archival of the
        // contract instance (Admin, GlobalConfig, EscrowCounter, and every
        // other `DataKey::*` instance-storage singleton) via frequent
        // off-chain polling of this view.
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

        Ok(PublicContractConfig {
            fee_bps: fee_config.protocol_fee_bps,
            arbitration_fee_bps: fee_config.arbitration_fee_bps,
            paused,
            escrow_count,
        })
    }

    /// Returns admin-only contract configuration: admin address, protocol
    /// fee, arbitration fee, fee collector, and total escrow count. Requires
    /// the caller to authenticate as the current admin. Reverts with
    /// `NotInitialized` if the contract has not been initialized.
    pub fn get_contract_config(env: Env) -> Result<ContractConfig, ContractError> {
        if !storage::is_initialized(&env) {
            return Err(ContractError::NotInitialized);
        }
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
