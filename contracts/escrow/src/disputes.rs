//! Dispute lifecycle: raising a dispute, resolver voting, appeal window,
//! and finalization.

use crate::internal::*;
use crate::types::EvidenceEntry;
use crate::*;
use soroban_sdk::{contractimpl, token, Address, Bytes, BytesN, Env, Symbol, Vec};

/// Dispute reason symbols accepted by `raise_dispute`. Clients parse the
/// stored `DisputeData::reason` against this fixed set, so anything outside it
/// is rejected with `InvalidDisputeReason`.
pub const DISPUTE_REASONS: [&str; 6] = [
    "ITEM_NOT_RECEIVED",
    "NOT_AS_DESCRIBED",
    "DAMAGED",
    "DEFECTIVE",
    "FRAUD",
    "OTHER",
];

/// Returns true if `reason` is one of [`DISPUTE_REASONS`].
fn is_valid_dispute_reason(env: &Env, reason: &Symbol) -> bool {
    DISPUTE_REASONS
        .iter()
        .any(|allowed| Symbol::new(env, allowed) == *reason)
}

/// Shared validation for evidence attached to a dispute: a non-zero
/// `evidence_hash` commitment and a bounded, non-blank `description`.
///
/// Used by both `raise_dispute` (the buyer's initial evidence) and
/// `submit_dispute_evidence` (supplemental log entries, issue #1412) so the
/// two paths can never drift apart: an all-zero digest is rejected with
/// `InvalidEvidenceHash` (a dispute must be backed by a real evidence
/// commitment), an over-long description with `InputTooLong`, and an empty
/// or all-whitespace description with `InvalidAmount` — the same code
/// `send_message` uses for empty content.
fn validate_evidence_input(
    evidence_hash: &BytesN<32>,
    description: &Bytes,
) -> Result<(), ContractError> {
    // An all-zero digest is the "no evidence" placeholder; reject it so a
    // dispute is always backed by a real evidence commitment (issue #1206).
    if evidence_hash.to_array() == [0u8; 32] {
        return Err(ContractError::InvalidEvidenceHash);
    }
    if description.len() > MAX_DESCRIPTION_LEN {
        return Err(ContractError::InputTooLong);
    }
    let mut has_non_whitespace = false;
    for i in 0..description.len() {
        if let Some(byte) = description.get(i) {
            if !byte.is_ascii_whitespace() {
                has_non_whitespace = true;
                break;
            }
        }
    }
    if !has_non_whitespace {
        return Err(ContractError::InvalidAmount);
    }
    Ok(())
}

/// Returns `(buyer, primary_payee)` for a dispute participant check. The
/// primary payee is treated as the "seller" side throughout the escrow.
fn buyer_and_seller(escrow: &EscrowData) -> Result<(Address, Address), ContractError> {
    let buyer = escrow
        .buyer
        .clone()
        .ok_or(ContractError::EscrowHasNoBuyer)?;
    let seller = escrow
        .payees
        .get(0)
        .ok_or(ContractError::IndexOutOfBounds)?
        .address
        .clone();
    Ok((buyer, seller))
}

/// Concatenates the dispute evidence logs of every appeal round in
/// chronological order: round 0 (the pre-appeal submissions under
/// `DataKey::EvidenceLog`) followed by rounds `1..=appeal_count` (issue
/// #1417). Escrows without a dispute record only ever have round-0 entries.
fn read_all_evidence(env: &Env, escrow_id: u64) -> Vec<EvidenceEntry> {
    let mut all = crate::storage::read_evidence_log(env, escrow_id);
    if let Ok(dispute) = load_dispute(env, escrow_id) {
        for round in 1..=dispute.appeal_count {
            let log = crate::storage::read_evidence_round(env, escrow_id, round);
            for entry in log.iter() {
                all.push_back(entry);
            }
        }
    }
    all
}

/// Returns the address of the first resolver whose recorded vote matches
/// `resolution`, used to attribute a deadlock-fallback resolution.
fn voter_for(votes: &Vec<ResolverVote>, resolution: &ResolutionType) -> Option<Address> {
    for i in 0..votes.len() {
        if let Some(vote) = votes.get(i) {
            if &vote.resolution == resolution {
                return Some(vote.resolver.clone());
            }
        }
    }
    None
}

#[contractimpl]
impl Escrow {
    /// Buyer raises a dispute on a funded or shipped escrow.
    ///
    /// `evidence_hash` is a commitment to evidence that stays off chain —
    /// conventionally the SHA-256 digest of the evidence file. `BytesN<32>`
    /// means the host rejects any other length while decoding the arguments,
    /// so no length check is needed here; the contract cannot verify the
    /// *content*, so consumers must re-hash the evidence and compare it against
    /// the stored digest before treating it as proof. The all-zero digest is
    /// rejected with `InvalidEvidenceHash`: a dispute must carry a non-zero
    /// evidence commitment. `description` must be non-empty and contain at
    /// least one non-whitespace byte (`InvalidAmount` otherwise) and at most
    /// `MAX_DESCRIPTION_LEN` bytes (`InputTooLong`).
    ///
    /// `reason` must be one of [`DISPUTE_REASONS`]; any other symbol reverts
    /// with `InvalidDisputeReason`.
    pub fn raise_dispute(
        env: Env,
        caller: Address,
        escrow_id: u64,
        reason: Symbol,
        description: Bytes,
        evidence_hash: BytesN<32>,
    ) -> Result<(), ContractError> {
        caller.require_auth();
        ensure_action_not_paused(&env, Symbol::new(&env, "raise_dispute"))?;
        let mut escrow = load_escrow(&env, escrow_id)?;

        crate::auth_guard::require_buyer(&escrow, &caller)?;
        let buyer = escrow
            .buyer
            .clone()
            .ok_or(ContractError::EscrowHasNoBuyer)?;

        if escrow.state != EscrowState::Funded && escrow.state != EscrowState::Shipped {
            return Err(terminal_state_error(
                &escrow.state,
                ContractError::InvalidState,
            ));
        }

        if env.ledger().timestamp() >= (escrow.packed_timestamps & 0xFFFF_FFFF) {
            // Code 24 (DisputeWindowStillOpen) is reused for both raise_dispute (window closed, too late)
            // and confirm_delivery (window still open, too early) to maintain ABI stability.
            // See ERROR_CODES.md for both use cases.
            return Err(ContractError::DisputeWindowStillOpen);
        }

        // Shared evidence validation (issue #1412): non-zero hash commitment
        // plus a bounded, non-blank description — identical rules to
        // `submit_dispute_evidence`.
        validate_evidence_input(&evidence_hash, &description)?;

        if !is_valid_dispute_reason(&env, &reason) {
            return Err(ContractError::InvalidDisputeReason);
        }

        let prev_state = escrow.state.clone();
        escrow.state = EscrowState::Disputed;

        let dispute_data = DisputeData {
            escrow_id,
            reason: reason.clone(),
            description: description.clone(),
            evidence_hash: evidence_hash.clone(),
            status: DisputeStatus::Active,
            disputed_at: env.ledger().timestamp(),
            tracking_id: escrow.tracking_id.clone(),
            resolution: 0,
            resolved_by: None,
            appeal_count: 0,
            resolved_at: 0,
            arbitration_fee: 0,
            resolver_fee: 0,
            fees_charged: false,
            compensated_resolvers: Vec::new(&env),
            resolution_reason: None,
            resolution_memo: Bytes::new(&env),
        };

        let transition_index = save_escrow(&env, escrow_id, &escrow, Some(&prev_state))
            .ok_or(ContractError::InvalidStateTransition)?;
        save_dispute(&env, escrow_id, &dispute_data);
        crate::internal::clear_delivery_proposal(&env, escrow_id);
        // Counts unique disputed escrows: bumped here exactly once per escrow
        // (an escrow can only be disputed from a non-disputed state). Appeals
        // (`appeal_dispute`) do not re-increment it; see `COUNTER_KIND_APPEALS`.
        increment_sharded_counter(&env, COUNTER_KIND_DISPUTED, escrow_id)?;
        emit_dispute_raised(
            &env,
            escrow_id,
            transition_index,
            buyer,
            reason,
            description,
            evidence_hash,
            prev_state,
            crate::EscrowState::Disputed,
        );
        Ok(())
    }

    /// Appends additional evidence to a dispute's on-chain evidence log, so a
    /// seller/payee can submit rebuttal proof (and a resolver or the buyer can
    /// add further material) before voting occurs. `evidence_hash` is a
    /// commitment to off-chain evidence, as in `raise_dispute`.
    ///
    /// `caller` must be the buyer, a payee, or an assigned resolver of the
    /// escrow, otherwise `NotAuthorized`. The escrow must be `Disputed`
    /// (`InvalidState` otherwise). `description` longer than
    /// `MAX_DESCRIPTION_LEN` reverts with `InputTooLong`, and a log already
    /// holding `MAX_EVIDENCE_ENTRIES` entries *in the current appeal round*
    /// reverts with `EvidenceLimitReached`.
    ///
    /// Evidence is namespaced per appeal round (issue #1417): entries
    /// submitted while `DisputeData::appeal_count == r` are stored under
    /// round `r`, so each appeal reopens a fresh `MAX_EVIDENCE_ENTRIES` budget
    /// instead of inheriting a saturated round-0 log. `get_dispute_evidence`
    /// returns every round in chronological order. Emits
    /// `dispute_evidence_submitted`.
    pub fn submit_dispute_evidence(
        env: Env,
        caller: Address,
        escrow_id: u64,
        evidence_hash: BytesN<32>,
        description: Bytes,
    ) -> Result<(), ContractError> {
        caller.require_auth();
        ensure_action_not_paused(&env, Symbol::new(&env, "submit_dispute_evidence"))?;
        let escrow = load_escrow(&env, escrow_id)?;

        let is_buyer = escrow.buyer.as_ref() == Some(&caller);
        let mut is_payee = false;
        for i in 0..escrow.payees.inner.len() {
            let payee = escrow
                .payees
                .inner
                .get(i)
                .ok_or(ContractError::IndexOutOfBounds)?;
            if payee.address == caller {
                is_payee = true;
                break;
            }
        }
        if !is_buyer && !is_payee && !escrow.resolvers.contains(&caller) {
            return Err(ContractError::NotAuthorized);
        }

        if escrow.state != EscrowState::Disputed {
            return Err(terminal_state_error(
                &escrow.state,
                ContractError::InvalidState,
            ));
        }

        // Same evidence rules as `raise_dispute` (issue #1412): a blank
        // `[0u8; 32]` digest must not burn one of the
        // `MAX_EVIDENCE_ENTRIES` slots.
        validate_evidence_input(&evidence_hash, &description)?;

        // A `Disputed` escrow always has a dispute record; the appeal count
        // selects which round's evidence budget this submission consumes.
        let dispute = load_dispute(&env, escrow_id)?;
        let round = dispute.appeal_count;

        let entry = EvidenceEntry {
            submitter: caller.clone(),
            timestamp: env.ledger().timestamp(),
            evidence_hash: evidence_hash.clone(),
            description: description.clone(),
        };
        crate::storage::append_evidence_round(
            &env,
            escrow_id,
            round,
            &entry,
            MAX_EVIDENCE_ENTRIES,
        )?;
        let entry_count = crate::storage::read_evidence_count(&env, escrow_id);

        emit_dispute_evidence_submitted(
            &env,
            escrow_id,
            caller,
            evidence_hash,
            description,
            entry_count,
        );
        Ok(())
    }

    /// Returns the additional evidence entries submitted for `escrow_id` via
    /// `submit_dispute_evidence`, oldest first, across *all* appeal rounds
    /// (round 0 entries followed by each appealed round's entries in order —
    /// issue #1417). The buyer's initial evidence from `raise_dispute` lives
    /// on the dispute record (`get_dispute`).
    pub fn get_dispute_evidence(env: Env, escrow_id: u64) -> Vec<EvidenceEntry> {
        read_all_evidence(&env, escrow_id)
    }

    /// Returns one page of additional dispute evidence across all appeal
    /// rounds, oldest first. `limit` is clamped to `MAX_IDS_PER_QUERY`; an
    /// out-of-range `start` returns an empty page. Returns `EscrowNotFound`
    /// for an unknown escrow.
    pub fn get_dispute_evidence_page(
        env: Env,
        escrow_id: u64,
        start: u32,
        limit: u32,
    ) -> Result<Vec<EvidenceEntry>, ContractError> {
        load_escrow(&env, escrow_id)?;
        let log = read_all_evidence(&env, escrow_id);
        let mut page = Vec::new(&env);
        let start = start.min(log.len());
        let end = start
            .saturating_add(limit.min(crate::MAX_IDS_PER_QUERY))
            .min(log.len());
        for index in start..end {
            if let Some(entry) = log.get(index) {
                page.push_back(entry);
            }
        }
        Ok(page)
    }

    /// Returns the number of additional evidence entries without loading the
    /// full log when its count key is available.
    pub fn get_dispute_evidence_count(env: Env, escrow_id: u64) -> Result<u32, ContractError> {
        load_escrow(&env, escrow_id)?;
        Ok(crate::storage::read_evidence_count(&env, escrow_id))
    }

    /// Casts `caller`'s vote for `resolution` on a disputed escrow. An alias
    /// for `vote` retained for backward compatibility. Reverts with
    /// `InvalidState` if the escrow is not `Disputed`, or `NotAuthorized` if
    /// `caller` is not an eligible resolver right now. Once enough votes are
    /// recorded to meet the resolver set's threshold, transitions the escrow
    /// to `PendingFinalization` (see `finalize_dispute`). Emits
    /// `resolver_vote_recorded`.
    pub fn resolve_dispute(
        env: Env,
        caller: Address,
        escrow_id: u64,
        resolution: ResolutionType,
    ) -> Result<(), ContractError> {
        Self::vote(env, caller, escrow_id, resolution)
    }

    /// Like `resolve_dispute`, but also records *why* the resolver decided as
    /// they did: an optional standardized `reason` symbol (e.g.
    /// `NON_DELIVERY`, `DAMAGED`, `MUTUAL`) and a free-form `memo` (pass an
    /// empty `Bytes` for none). They are stored on `DisputeData`
    /// (`resolution_reason` / `resolution_memo`, readable via `get_dispute`)
    /// when this call moves the escrow to `PendingFinalization`, and the
    /// reason is included in the `DisputePendingFinalization` event. For a
    /// multi-resolver set that is the vote that reaches the threshold. They
    /// are cleared again if the resolution is appealed.
    ///
    /// Reverts with `InputTooLong` if `memo` exceeds `MAX_DESCRIPTION_LEN`
    /// bytes, plus every error `resolve_dispute` can return.
    pub fn resolve_dispute_with_reason(
        env: Env,
        caller: Address,
        escrow_id: u64,
        resolution: ResolutionType,
        reason: Option<Symbol>,
        memo: Bytes,
    ) -> Result<(), ContractError> {
        Self::vote_with_reason(env, caller, escrow_id, resolution, reason, memo)
    }

    /// Cast or change a vote on a disputed escrow.
    /// When threshold is reached, automatically transitions to `PendingFinalization`.
    pub fn vote(
        env: Env,
        caller: Address,
        escrow_id: u64,
        resolution: ResolutionType,
    ) -> Result<(), ContractError> {
        Self::vote_with_reason(
            env.clone(),
            caller,
            escrow_id,
            resolution,
            None,
            Bytes::new(&env),
        )
    }

    /// Like [`Self::vote`], but also records *why* the resolver decided as
    /// they did: an optional standardized `reason` symbol (e.g.
    /// `NON_DELIVERY`, `DAMAGED`, `MUTUAL`) and a free-form `memo` (pass an
    /// empty `Bytes` for none). They are stored on `DisputeData`
    /// (`resolution_reason` / `resolution_memo`, readable via `get_dispute`)
    /// when this call — or the multi-resolver quorum it completes — moves the
    /// escrow to `PendingFinalization`, exactly as
    /// `resolve_dispute_with_reason` does, and the reason is included in the
    /// `DisputePendingFinalization` event. Below the threshold the vote —
    /// including its rationale — is still recorded on `ResolverVote` (readable
    /// via `get_resolver_votes`, issue #1413); if this vote completes the
    /// quorum, or an earlier matching vote supplied the rationale, it is
    /// what gets stored on `DisputeData`. Rationales are cleared again if the
    /// resolution is appealed.
    /// `DisputePendingFinalization` event. Below the threshold the vote is
    /// recorded but the rationale is not persisted — `reason`/`memo` only take
    /// effect on the vote that completes the quorum (or on a `Single` /
    /// `Fallback` resolver's first vote).
    ///
    /// Reverts with `InputTooLong` if `memo` exceeds `MAX_DESCRIPTION_LEN`
    /// bytes — checked before any vote is recorded or state is mutated — plus
    /// every error `vote` can return.
    pub fn vote_with_reason(
        env: Env,
        caller: Address,
        escrow_id: u64,
        resolution: ResolutionType,
        reason: Option<Symbol>,
        memo: Bytes,
    ) -> Result<(), ContractError> {
        caller.require_auth();
        if memo.len() > MAX_DESCRIPTION_LEN {
            return Err(ContractError::InputTooLong);
        }
        crate::resolve_or_vote_internal(&env, caller, escrow_id, resolution, reason, memo)
    }

    /// Get the resolver votes for a disputed escrow (for multi-resolver voting tracking)
    pub fn get_resolver_votes(env: Env, escrow_id: u64) -> Vec<ResolverVote> {
        load_resolver_votes(&env, escrow_id)
    }

    /// Pays out a resolved dispute once its appeal window has elapsed.
    /// Reverts with `NotPendingFinalization` if the escrow is not in
    /// `PendingFinalization`, or `AppealWindowActive` if `now <
    /// resolved_at + APPEAL_WINDOW`. Transfers the platform fee to the
    /// treasury (if configured) and the remainder — minus the protocol fee —
    /// to the winning party, then transitions the escrow to `Completed`
    /// (release) or `Refunded` (refund). `Refund` resolutions are
    /// settlement-fee-free for the buyer (issue #1409). Emits
    /// `dispute_resolved`.
    #[allow(clippy::too_many_lines)]
    pub fn finalize_dispute(
        env: Env,
        caller: Address,
        escrow_id: u64,
    ) -> Result<(), ContractError> {
        caller.require_auth();
        ensure_action_not_paused(&env, Symbol::new(&env, "finalize_dispute"))?;
        let mut escrow = load_escrow(&env, escrow_id)?;

        if escrow.state != EscrowState::PendingFinalization {
            return Err(terminal_state_error(
                &escrow.state,
                ContractError::NotPendingFinalization,
            ));
        }

        let mut dispute_data = load_dispute(&env, escrow_id)?;
        let now = env.ledger().timestamp();

        let resolution = dispute_data
            .get_resolution()
            .ok_or(ContractError::InvalidState)?;
        // Re-validate the stored resolution: boundary `Split` codes written
        // before the strict `1..=9_999` range was enforced (or injected via
        // storage) must not reach the payout math.
        validate_resolution(&resolution)?;
        let resolved_by = dispute_data
            .resolved_by
            .clone()
            .ok_or(ContractError::InvalidState)?;

        let appeal_deadline = dispute_data
            .resolved_at
            .checked_add(APPEAL_WINDOW)
            .ok_or(ContractError::ArithmeticError)?;
        if now < appeal_deadline {
            return Err(ContractError::AppealWindowActive);
        }

        let prev_state = escrow.state.clone();
        // For `Split` the event's `recipient` is the primary payee; the buyer
        // is paid its share separately below (see `buyer_split`).
        let recipient = match resolution {
            ResolutionType::Release | ResolutionType::Split(_) => escrow
                .payees
                .get(0)
                .ok_or(ContractError::IndexOutOfBounds)?
                .address
                .clone(),
            ResolutionType::Refund => escrow
                .buyer
                .clone()
                .ok_or(ContractError::EscrowHasNoBuyer)?,
            ResolutionType::Split(_) => escrow
                .buyer
                .clone()
                .ok_or(ContractError::EscrowHasNoBuyer)?,
        };
        let buyer_split = if matches!(resolution, ResolutionType::Split(_)) {
            Some(
                escrow
                    .buyer
                    .clone()
                    .ok_or(ContractError::EscrowHasNoBuyer)?,
            )
        } else {
            None
        };

        let fee_collector = crate::storage::require_fee_collector(&env)?;

        // Arbitration and resolver fees were only recorded provisionally by
        // `execute_resolution_transition`; they are paid here, atomically with
        // the principal payout, so an appeal can never leak them.
        let platform_fee_bps = escrow.platform_fee_bps;

        // ── FEE BASIS (original funded principal) ──
        // `execute_resolution_transition` provisionally subtracted the
        // arbitration and resolver fees from `escrow.amount`. Charging the
        // platform and protocol fees on that reduced remainder would compound
        // every fee on a shrinking base, so reconstruct the original funded
        // principal by adding the two recorded fees back.
        let fee_basis = escrow
            .amount
            .checked_add(dispute_data.arbitration_fee)
            .ok_or(ContractError::ArithmeticError)?
            .checked_add(dispute_data.resolver_fee)
            .ok_or(ContractError::ArithmeticError)?;

        // Buyer refunds are settlement-fee-free (issue #1409): a `Refund`
        // resolution returns the full remaining principal — net only of the
        // arbitration/resolver fees already paid out above — with no protocol
        // or platform fee, matching `cancel_escrow`, `mutual_cancel`,
        // `reclaim_expired`, and `claim_dispute_timeout`.
        let is_refund = matches!(resolution, ResolutionType::Refund);

        let treasury = crate::storage::get_treasury_address(&env);
        let platform_fee = if !is_refund && platform_fee_bps > 0 && treasury.is_some() {
            crate::helpers::payout::calculate_fee(fee_basis, platform_fee_bps)?
        } else {
            0
        };

        // The protocol fee is a flat percentage of the same principal and is
        // independent of the platform fee — no compounding on a reduced base.
        let protocol_fee = if is_refund {
            0
        } else {
            crate::helpers::payout::calculate_fee(fee_basis, escrow.fee_bps)?
        };

        // Net payout: the principal minus the provisional arbitration and
        // resolver fees (`escrow.amount` is already net of them), minus the
        // platform and protocol fees settled here.
        let total_fees = platform_fee
            .checked_add(protocol_fee)
            .ok_or(ContractError::FeeCalculationOverflow)?;
        if total_fees > escrow.amount {
            return Err(ContractError::InsufficientBalance);
        }
        let payout_amount = escrow
            .amount
            .checked_sub(total_fees)
            .ok_or(ContractError::InsufficientBalance)?;

        // ── EFFECTS (state mutations) — must precede all external calls (CEI) ──
        let new_state = match resolution {
            ResolutionType::Release | ResolutionType::Split(_) => EscrowState::Completed,
            ResolutionType::Refund => EscrowState::Refunded,
            ResolutionType::Split(_) => EscrowState::Completed,
        };
        escrow.state = new_state.clone();
        let transition_index = save_escrow(&env, escrow_id, &escrow, Some(&prev_state))
            .ok_or(ContractError::InvalidStateTransition)?;

        dispute_data.status = DisputeStatus::Resolved;
        dispute_data.fees_charged = true;
        save_dispute(&env, escrow_id, &dispute_data);

        // Arbitration-fee accounting is bumped only when the fee is settled.
        let arbitration_fee = dispute_data.arbitration_fee;
        if arbitration_fee > 0 {
            let total_key = DataKey::TotalArbitrationFees(escrow.token.clone());
            let current_total: i128 = env.storage().instance().get(&total_key).unwrap_or(0);
            env.storage().instance().set(
                &total_key,
                &current_total
                    .checked_add(arbitration_fee)
                    .ok_or(ContractError::ArithmeticError)?,
            );
        }

        if protocol_fee > 0 {
            crate::storage::add_accumulated_fee(&env, &escrow.token, protocol_fee)?;
        }

        match resolution {
            ResolutionType::Release | ResolutionType::Split(_) => {
                record_escrow_completed(&env, escrow_id)?;
            }
            ResolutionType::Refund => {
                record_escrow_refunded(&env, escrow_id)?;
            }
            ResolutionType::Split(_) => {
                record_escrow_completed(&env, escrow_id)?;
            }
        }

        // ── INTERACTIONS (external token transfers) ──
        payout(
            &env,
            &escrow.token,
            &fee_collector,
            dispute_data.arbitration_fee,
        );

        // Resolver fee: split equally among every resolver whose vote matches
        // the final resolution (issue #1203). Dust from the integer division
        // goes to `resolved_by` so shares plus dust sum to `resolver_fee`.
        let resolver_fee = dispute_data.resolver_fee;
        if resolver_fee > 0 {
            let winners = if dispute_data.compensated_resolvers.is_empty() {
                let mut w = soroban_sdk::Vec::new(&env);
                w.push_back(resolved_by.clone());
                w
            } else {
                dispute_data.compensated_resolvers.clone()
            };
            let count = i128::from(winners.len());
            let share = resolver_fee / count;
            let dust = resolver_fee - share * count;
            for winner in winners.iter() {
                payout(&env, &escrow.token, &winner, share);
            }
            if dust > 0 {
                payout(&env, &escrow.token, &resolved_by, dust);
            }
        }

        if let Some(ref treasury_addr) = treasury {
            crate::helpers::payout::payout_platform_fee(
                &env,
                escrow_id,
                &escrow.token,
                treasury_addr,
                platform_fee,
            );
        }
        match (&resolution, &buyer_split) {
            (ResolutionType::Split(split_bps), Some(buyer)) => {
                // Seller-side fee precedence (issue #1416): the principal is
                // split fee-free first, then `total_fees` (platform + protocol)
                // is deducted from the payee share. The buyer's share is
                // refunded untaxed whenever the payee share can cover the
                // fees; only an unavoidable shortfall (`payee_gross <
                // total_fees`, e.g. `Split(0)`) spills onto the buyer so that
                // `payee_net + buyer_net + total_fees == escrow.amount` holds
                // exactly. `payout` skips zero shares, so strict tokens that
                // reject 0-amount transfers are never called.
                let (payee_gross, _) =
                    crate::helpers::payout::split_net(escrow.amount, *split_bps)?;
                // `max(0)` floors the share: `saturating_sub` alone can still
                // go negative when the payee share is smaller than the fees.
                let payee_net = payee_gross.saturating_sub(total_fees).max(0);
                let buyer_net = escrow
                    .amount
                    .checked_sub(payee_net)
                    .ok_or(ContractError::InsufficientBalance)?
                    .checked_sub(total_fees)
                    .ok_or(ContractError::InsufficientBalance)?;
                payout(&env, &escrow.token, &recipient, payee_net);
                payout(&env, &escrow.token, buyer, buyer_net);
                crate::internal::payout_basket_tokens_split(
                    &env,
                    escrow_id,
                    &recipient,
                    buyer,
                    *split_bps,
                    escrow.fee_bps,
                )?;
            }
            (ResolutionType::Refund, _) => {
                payout(&env, &escrow.token, &recipient, payout_amount);
                payout_basket_tokens(&env, escrow_id, &recipient, None)?;
            }
            _ => {
                payout(&env, &escrow.token, &recipient, payout_amount);
                payout_basket_tokens(&env, escrow_id, &recipient, Some(escrow.fee_bps))?;
            }
        }
        if dispute_data.arbitration_fee > 0 {
            payout(
                &env,
                &escrow.token,
                &fee_collector,
                dispute_data.arbitration_fee,
            );
        }
        if dispute_data.resolver_fee > 0 {
            payout(&env, &escrow.token, &resolved_by, dispute_data.resolver_fee);
        }
        match resolution {
            ResolutionType::Release => {
                distribute_to_payees(
                    &env,
                    &escrow.token,
                    &escrow.payees,
                    payout_amount,
                    Some(escrow_id),
                )?;
                distribute_basket_tokens(&env, escrow_id, &escrow.payees)?;
            }
            ResolutionType::Refund => {
                payout(&env, &escrow.token, &recipient, payout_amount);
                payout_basket_tokens(&env, escrow_id, &recipient)?;
            }
            ResolutionType::Split(seller_bps) => {
                if seller_bps > BASIS_POINTS {
                    return Err(ContractError::InvalidAmount);
                }
                let buyer = escrow
                    .buyer
                    .clone()
                    .ok_or(ContractError::EscrowHasNoBuyer)?;
                let seller_amount = payout_amount
                    .checked_mul(i128::from(seller_bps))
                    .ok_or(ContractError::ArithmeticError)?
                    .checked_div(i128::from(BASIS_POINTS))
                    .ok_or(ContractError::ArithmeticError)?;
                let buyer_amount = payout_amount
                    .checked_sub(seller_amount)
                    .ok_or(ContractError::ArithmeticError)?;
                distribute_to_payees(
                    &env,
                    &escrow.token,
                    &escrow.payees,
                    seller_amount,
                    Some(escrow_id),
                )?;
                if buyer_amount > 0 {
                    payout(&env, &escrow.token, &buyer, buyer_amount);
                }
                distribute_split_basket_tokens(
                    &env,
                    escrow_id,
                    &escrow.payees,
                    &buyer,
                    seller_bps,
                )?;
            }
        }
        payout(&env, &escrow.token, &fee_collector, protocol_fee);

        emit_dispute_resolved(
            &env,
            escrow_id,
            transition_index,
            resolved_by,
            resolution,
            recipient,
            escrow.amount,
            dispute_data.arbitration_fee,
            dispute_data.resolver_fee,
            platform_fee,
            prev_state,
            new_state,
        );
        Ok(())
    }

    /// Reopens a resolved dispute for another round of voting. Callable by
    /// the escrow's buyer or seller while the escrow is `PendingFinalization`
    /// and the appeal window (`resolved_at + APPEAL_WINDOW`) has not yet
    /// elapsed. Reverts with `NotPendingFinalization` if the escrow isn't
    /// awaiting finalization, `MaxAppealsReached` if `appeal_count >=
    /// MAX_APPEALS`, `AppealWindowClosed` if the appeal window has
    /// closed, or `NotAuthorized` if `caller` is neither the buyer nor
    /// seller. On success, transitions the escrow back to `Disputed`, clears
    /// the prior resolution and any recorded votes, and increments
    /// `appeal_count`. Emits `dispute_appealed`.
    ///
    /// # Appeal fee (issue #913)
    ///
    /// When the admin has configured a non-zero appeal fee with
    /// `set_appeal_fee`, the appellant pays
    /// `floor(escrow.amount * appeal_fee_bps / 10_000)` out of pocket to the
    /// fee collector on every appeal, so spamming appeals up to `MAX_APPEALS`
    /// always costs the griefer. A zero fee (the default) preserves the
    /// historical free-appeal behavior.
    ///
    /// # Fee escalation (issue #1205)
    ///
    /// The fee escalates linearly with the appeal round: round `n` (1-based)
    /// charges `n * appeal_fee_bps`, capped at `BASIS_POINTS` (100%). The
    /// exact amount deducted and the round are logged in `dispute_appealed`.
    pub fn appeal_dispute(env: Env, caller: Address, escrow_id: u64) -> Result<(), ContractError> {
        caller.require_auth();
        ensure_action_not_paused(&env, Symbol::new(&env, "appeal_dispute"))?;
        let mut escrow = load_escrow(&env, escrow_id)?;

        if escrow.state != EscrowState::PendingFinalization {
            return Err(terminal_state_error(
                &escrow.state,
                ContractError::NotPendingFinalization,
            ));
        }

        let mut dispute_data = load_dispute(&env, escrow_id)?;
        let now = env.ledger().timestamp();

        if dispute_data.appeal_count >= crate::read_max_appeals(&env) {
            return Err(ContractError::MaxAppealsReached);
        }
        // The upcoming 1-based appeal round is computed exactly once here
        // (issue #1415) and reused for the fee, the stored counter, and the
        // emitted event.
        let next_appeal_count = dispute_data
            .appeal_count
            .checked_add(1)
            .ok_or(ContractError::MaxAppealsReached)?;

        // Appeal window must still be active (based on resolved_at). An
        // expired window is `AppealWindowClosed` (84), not
        // `DisputeWindowStillOpen` (24) — that code covers dispute-window
        // timing on `raise_dispute`/`confirm_delivery` (issue #1415).
        let appeal_deadline = dispute_data
            .resolved_at
            .checked_add(APPEAL_WINDOW)
            .ok_or(ContractError::ArithmeticError)?;
        if now >= appeal_deadline {
            return Err(ContractError::AppealWindowClosed);
        }

        // Only buyer or seller can appeal
        let buyer = escrow
            .buyer
            .clone()
            .ok_or(ContractError::EscrowHasNoBuyer)?;
        let seller_addr = escrow
            .payees
            .get(0)
            .ok_or(ContractError::IndexOutOfBounds)?
            .address
            .clone();
        if caller != buyer && caller != seller_addr {
            return Err(ContractError::NotAuthorized);
        }

        // Resolve the out-of-pocket appeal fee before mutating state. The
        // lookup is a plain storage read (a Check, not an Interaction); the
        // transfer itself happens after the state mutations below, per CEI.
        // Escalation (issue #1205): round `n` charges `n * appeal_fee_bps`
        // (1x, 2x, 3x, ...), so repeated appeals cost progressively more. The
        // multiplier and the escalated rate are bounded by
        // `MAX_APPEAL_FEE_MULTIPLIER` and `BASIS_POINTS` respectively. The fee
        // is always pulled from `caller`'s own balance — never skimmed from
        // the escrowed principal — and computed on the reconstructed funded
        // basis by `compute_appeal_fee`, shared with the read-only
        // `calculate_appeal_fee` preview query.
        let appeal_round = dispute_data
            .appeal_count
            .checked_add(1)
            .ok_or(ContractError::MaxAppealsReached)?;
        let (appeal_fee, fee_basis, _appeal_fee_bps) = compute_appeal_fee(
            &env,
            escrow.amount,
            dispute_data.arbitration_fee,
            dispute_data.resolver_fee,
            next_appeal_count,
            dispute_data.appeal_count,
        )?;
        let fee_collector: Option<Address> = if appeal_fee > 0 {
            Some(
                crate::storage::read_global_config(&env)
                    .fee_collector
                    .ok_or(ContractError::NotInitialized)?,
            )
        } else {
            None
        };

        let prev_state = escrow.state.clone();
        restore_provisional_dispute_fees(&mut escrow, &mut dispute_data)?;
        escrow.state = EscrowState::Disputed;

        let mut updated_dispute = dispute_data;
        updated_dispute.status = DisputeStatus::Active;
        updated_dispute.clear_resolution();
        updated_dispute.appeal_count = next_appeal_count;

        // Clear votes so a fresh round begins. `ResolverVotes(escrow_id)` holds
        // the whole tally as one entry, so a single `remove` drops every voter
        // for `Multi` and `Fallback` sets alike (and `Single`). Together with
        // `clear_resolution()` above (resolution = 0, resolved_by = None,
        // resolved_at = 0) no round-1 state survives. Resolver eligibility is
        // never cached — `can_resolve_now` is recomputed on every call — so the
        // resolver who ruled in round 1 (primary or backup) may rule again.
        env.storage()
            .persistent()
            .remove(&DataKey::ResolverVotes(escrow_id));

        // ── EFFECTS (state mutations) — must precede all external calls (CEI) ──
        let transition_index = save_escrow(&env, escrow_id, &escrow, Some(&prev_state))
            .ok_or(ContractError::InvalidStateTransition)?;
        save_dispute(&env, escrow_id, &updated_dispute);
        // Accounting invariant: an appeal re-enters `Disputed` but is NOT a new
        // disputed escrow, so `COUNTER_KIND_DISPUTED` (unique disputed escrows,
        // bumped once in `raise_dispute`) is intentionally left untouched.
        // Appeal volume is tracked in its own counter instead.
        increment_sharded_counter(&env, COUNTER_KIND_APPEALS, escrow_id)?;

        // ── INTERACTIONS (external token transfers) ──
        // The state transition above is already persisted, so a re-entrant
        // token cannot re-appeal the same `PendingFinalization` round twice.
        // A failing transfer (e.g. appellant cannot cover the fee) reverts the
        // whole invocation, including the state changes.
        if let Some(fee_collector) = fee_collector {
            token::Client::new(&env, &escrow.token).transfer(&caller, &fee_collector, &appeal_fee);
        }

        emit_dispute_appealed(
            &env,
            escrow_id,
            transition_index,
            caller,
            appeal_fee,
            next_appeal_count,
            fee_basis,
        );
        Ok(())
    }

    /// Returns the dispute record for `escrow_id`, or `None` if no dispute
    /// has ever been raised on it.
    pub fn get_dispute(env: Env, escrow_id: u64) -> Option<DisputeData> {
        load_dispute(&env, escrow_id).ok()
    }

    /// Forced-refund escape hatch for a dispute that no resolver ever
    /// concludes. Callable by either party (buyer or the primary payee) once
    /// `dispute.disputed_at + dispute_timeout` has elapsed, where
    /// `dispute_timeout` is admin-configurable via `set_dispute_timeout`
    /// (default 30 days). This prevents a resolver who has gone permanently
    /// offline from locking the escrowed funds forever.
    ///
    /// Immediately refunds a disputed escrow after the timeout. No arbitration
    /// or resolver fee is charged because no resolver acted, and no protocol
    /// or platform settlement fee is charged on the buyer refund (issue
    /// #1409). Reverts with `InvalidState` if the escrow is not
    /// `Disputed`, `NotAuthorized` if `caller` is neither party, or
    /// `DisputeTimeoutNotElapsed` before the deadline.
    pub fn claim_dispute_timeout(
        env: Env,
        caller: Address,
        escrow_id: u64,
    ) -> Result<(), ContractError> {
        caller.require_auth();
        ensure_action_not_paused(&env, Symbol::new(&env, "claim_dispute_timeout"))?;
        let mut escrow = load_escrow(&env, escrow_id)?;

        if escrow.state != EscrowState::Disputed {
            return Err(ContractError::InvalidState);
        }

        let (buyer, seller) = buyer_and_seller(&escrow)?;
        if caller != buyer && caller != seller {
            return Err(ContractError::NotAuthorized);
        }

        let dispute_data = load_dispute(&env, escrow_id)?;
        let deadline = dispute_data
            .disputed_at
            .checked_add(read_dispute_timeout(&env))
            .ok_or(ContractError::ArithmeticOverflow)?;
        if env.ledger().timestamp() < deadline {
            return Err(ContractError::DisputeTimeoutNotElapsed);
        }

        let mut dispute_data = dispute_data;
        // Buyer refunds are settlement-fee-free (issue #1409): the full
        // escrowed principal returns to the buyer with no protocol or
        // platform fee, matching the `Refund` branch of `finalize_dispute`.
        let payout_amount = escrow.amount;

        let prev_state = escrow.state.clone();
        // The contract address is the stable event/data marker for a timeout:
        // no resolver acted, so neither the caller nor a dormant resolver is
        // misidentified as the resolving party.
        let timeout_resolver = env.current_contract_address();
        escrow.state = EscrowState::Refunded;
        dispute_data.status = DisputeStatus::Resolved;
        dispute_data.set_resolution(ResolutionType::Refund);
        dispute_data.resolved_by = Some(timeout_resolver.clone());
        dispute_data.resolved_at = env.ledger().timestamp();
        dispute_data.arbitration_fee = 0;
        dispute_data.resolver_fee = 0;
        dispute_data.fees_charged = true;
        let transition_index = save_escrow(&env, escrow_id, &escrow, Some(&prev_state))
            .ok_or(ContractError::InvalidStateTransition)?;
        save_dispute(&env, escrow_id, &dispute_data);
        record_escrow_refunded(&env, escrow_id)?;

        payout(&env, &escrow.token, &buyer, payout_amount);
        // Secondary basket tokens are refunded gross, matching the existing
        // refund paths and ensuring no dormant resolver receives them.
        payout_basket_tokens(&env, escrow_id, &buyer, None)?;

        emit_dispute_resolved(
            &env,
            escrow_id,
            transition_index,
            timeout_resolver,
            ResolutionType::Refund,
            buyer,
            escrow.amount,
            0,
            0,
            0,
            prev_state,
            EscrowState::Refunded,
        );
        Ok(())
    }

    /// Permissionless escape hatch for a multi-resolver deadlock. Once
    /// `DISPUTE_DEADLOCK_WINDOW` has elapsed since the dispute was raised
    /// with votes cast but no threshold reached — *or* immediately once every
    /// committee member has voted, since no further vote can arrive (issue
    /// #1419) — resolves by weighted average: each vote maps to a seller-side
    /// basis-point weight (`Release → 10_000`, `Refund → 0`,
    /// `Split(bps) → bps`) and the resolution is `Split` of the integer mean,
    /// clamped to `Release`/`Refund` at the extremes. The resolver fee (if
    /// any) is paid to a resolver who backed the winning side.
    ///
    /// Reverts with `InvalidState` if the escrow is not `Disputed` (including
    /// when a prior call already moved it to `PendingFinalization`) or the
    /// dispute is not `Active`, `DisputeNotDeadlocked` if the window has not
    /// strictly elapsed and not all resolvers have voted, or `NoResolverVotes`
    /// when no resolver voted (that resolver-inaction case is handled by
    /// `claim_dispute_timeout`).
    ///
    /// Idempotency / CEI: every guard below runs before any tallying or event
    /// emission, and `execute_resolution_transition` persists the
    /// `PendingFinalization` state before any token transfer or event. A
    /// second (or re-entrant) call therefore fails immediately on the state
    /// check and cannot transition the escrow twice.
    pub fn resolve_deadlocked_dispute(env: Env, escrow_id: u64) -> Result<(), ContractError> {
        ensure_action_not_paused(&env, Symbol::new(&env, "resolve_deadlocked_dispute"))?;
        let escrow = load_escrow(&env, escrow_id)?;

        if escrow.state != EscrowState::Disputed {
            return Err(ContractError::InvalidState);
        }

        let dispute_data = load_dispute(&env, escrow_id)?;
        if dispute_data.status != DisputeStatus::Active {
            return Err(ContractError::InvalidState);
        }

        let votes = load_resolver_votes(&env, escrow_id);
        if votes.is_empty() {
            return Err(ContractError::NoResolverVotes);
        }

        // If the threshold is actually met the escrow would already have moved
        // to PendingFinalization when the deciding vote was cast.
        if tally_votes(&votes, escrow.resolvers.threshold())?.is_some() {
            return Err(ContractError::DisputeNotDeadlocked);
        }

        // The deadlock window must have strictly elapsed (`now == deadline` is
        // rejected) — unless every committee member has already voted, in
        // which case no additional vote can change the outcome and the
        // fallback may run immediately (issue #1419).
        let deadline = dispute_data
            .disputed_at
            .checked_add(crate::DISPUTE_DEADLOCK_WINDOW)
            .ok_or(ContractError::ArithmeticOverflow)?;
        let all_voted = votes.len() >= escrow.resolvers.count();
        if env.ledger().timestamp() <= deadline && !all_voted {
            return Err(ContractError::DisputeNotDeadlocked);
        }

        // Weighted-average fallback: `Split(bps)` votes contribute their `bps`
        // rather than collapsing into a Release/Refund bucket, and a
        // unanimous lean resolves directly to `Release`/`Refund` while a
        // mixed vote yields `Split(avg)` with `avg` in `1..=9_999` (issue
        // #1416 Part B / #1419 Part A).
        let resolution = tally_votes_deadlock(&votes);
        // A synthetic `Split(avg)` may match no recorded vote exactly, so fall
        // back to the first voter for `resolved_by` attribution; either way a
        // non-empty vote set always yields an actor.
        let actor = voter_for(&votes, &resolution)
            .or_else(|| votes.get(0).map(|vote| vote.resolver.clone()))
            .ok_or(ContractError::NoResolverVotes)?;
        execute_resolution_transition(
            &env,
            escrow_id,
            escrow,
            actor,
            resolution,
            votes,
            true,
            // Canonical marker so indexers can distinguish a deadlock-fallback
            // ruling from a resolver-supplied reason (issue #1416 Part B).
            Some(Symbol::new(&env, "DEADLOCK")),
            Bytes::new(&env),
        )
    }

    /// Cancels an escrow in `PendingFinalization` by mutual agreement of the
    /// buyer and the primary seller (payee).
    ///
    /// Both parties must authorize the same call (`buyer.require_auth()` and
    /// `seller.require_auth()`), mirroring `mutual_cancel`: neither side can
    /// unwind a pending resolver ruling unilaterally. Gated by
    /// `ensure_action_not_paused`, so a global or per-action pause blocks it.
    /// The unconditional admin escape hatch is
    /// [`Escrow::admin_cancel_finalization`]. Reverts with
    /// `NotPendingFinalization` unless the escrow awaits finalization.
    ///
    /// On success the escrow transitions to `Canceled`, the provisional
    /// arbitration/resolver fees recorded by the resolution transition are
    /// restored to `escrow.amount`, the full principal and every basket token
    /// are refunded to the buyer, and the dispute is marked `Resolved` with
    /// its resolution cleared. Emits `escrow_canceled` with `cancelled_by`
    /// set to `caller`.
    pub fn cancel_pending_finalization(
        env: Env,
        caller: Address,
        escrow_id: u64,
    ) -> Result<(), ContractError> {
        caller.require_auth();
        ensure_action_not_paused(&env, Symbol::new(&env, "cancel_pending_finalization"))?;
        let escrow = load_escrow(&env, escrow_id)?;
        // Admin recovery path: gated per-action but deliberately NOT by the
        // global pause, so governance can unstick a `PendingFinalization`
        // escrow (maxed appeals, finalization bug) while user flows stay
        // frozen during an incident.
        ensure_admin_action_not_paused(&env, "cancel_pending_finalization")?;
        require_admin_caller(&env, &caller)?;
        let mut escrow = load_escrow(&env, escrow_id)?;

        if escrow.state != EscrowState::PendingFinalization {
            return Err(ContractError::NotPendingFinalization);
        }

        let buyer = escrow
            .buyer
            .clone()
            .ok_or(ContractError::EscrowHasNoBuyer)?;

        let prev_state = escrow.state.clone();
        let mut dispute = load_dispute(&env, escrow_id)?;
        restore_provisional_dispute_fees(&mut escrow, &mut dispute)?;
        dispute.arbitration_fee = 0;
        dispute.resolver_fee = 0;
        dispute.fees_charged = false;
        escrow.state = EscrowState::Refunded;
        record_escrow_refunded(&env, escrow_id)?;

        if let Ok(mut dispute) = load_dispute(&env, escrow_id) {
            dispute.status = DisputeStatus::Resolved;
            dispute.resolved_by = Some(caller.clone());
            dispute.set_resolution(ResolutionType::Refund);
            dispute.resolved_at = env.ledger().timestamp();
            save_dispute(&env, escrow_id, &dispute);
        }

        let transition_index = save_escrow(&env, escrow_id, &escrow, Some(&prev_state))
            .ok_or(ContractError::InvalidStateTransition)?;

        execute_cancel_pending_finalization(&env, escrow_id, &caller)
    }

    /// Admin override to cancel an escrow in `PendingFinalization`.
    ///
    /// Unconditional escape hatch for the cases the co-signed
    /// `cancel_pending_finalization` cannot cover — e.g. an unresponsive
    /// party, exhausted appeals, or a finalization bug — so funds never stay
    /// locked in `PendingFinalization` forever. Requires the stored admin
    /// (`require_admin_caller`) and is gated only by the per-action admin
    /// pause (`ensure_admin_action_not_paused`), deliberately ignoring the
    /// global pause flag so the admin can still unwind escrows during an
    /// incident. Shares [`execute_cancel_pending_finalization`] with the
    /// co-signed path; `cancelled_by` in the emitted `escrow_canceled` event
    /// records the admin address.
    pub fn admin_cancel_finalization(
        env: Env,
        caller: Address,
        escrow_id: u64,
    ) -> Result<(), ContractError> {
        caller.require_auth();
        ensure_admin_action_not_paused(&env, "admin_cancel_finalization")?;
        require_admin_caller(&env, &caller)?;
        execute_cancel_pending_finalization(&env, escrow_id, &caller)
    }
}

/// Shared core of `cancel_pending_finalization` and
/// `admin_cancel_finalization` (issue #1418): transitions a
/// `PendingFinalization` escrow to `Canceled`, restores the provisional
/// arbitration/resolver fees that `execute_resolution_transition` deducted
/// from `escrow.amount` (they were never transferred, so restoring them keeps
/// `escrow.amount` equal to the custodied principal — the refund therefore
/// returns *everything*, leaving no unallocated residual), marks the dispute
/// resolved with its resolution cleared, refunds the full primary amount and
/// every basket token to the buyer, and emits `escrow_canceled` with
/// `cancelled_by = actor` so indexers can distinguish a party-agreed cancel
/// from an admin-forced one.
fn execute_cancel_pending_finalization(
    env: &Env,
    escrow_id: u64,
    actor: &Address,
) -> Result<(), ContractError> {
    let mut escrow = load_escrow(env, escrow_id)?;

    if escrow.state != EscrowState::PendingFinalization {
        return Err(ContractError::NotPendingFinalization);
    }

    let buyer = escrow
        .buyer
        .clone()
        .ok_or(ContractError::EscrowHasNoBuyer)?;
    let seller_addr = escrow
        .payees
        .get(0)
        .ok_or(ContractError::IndexOutOfBounds)?
        .address
        .clone();

    // Restore the provisional dispute fees before refunding: they were
    // deducted from `escrow.amount` at resolution time but never transferred,
    // so the contract still custodies `escrow.amount + a + r`. Adding them
    // back makes the refund equal the full funded principal (same restore as
    // `appeal_dispute`).
    let mut dispute = load_dispute(env, escrow_id).ok();
    if let Some(ref d) = dispute {
        escrow.amount = escrow
            .amount
            .checked_add(d.arbitration_fee)
            .ok_or(ContractError::ArithmeticError)?
            .checked_add(d.resolver_fee)
            .ok_or(ContractError::ArithmeticError)?;
    }

    let prev_state = escrow.state.clone();
    escrow.state = EscrowState::Canceled;
    record_escrow_refunded(env, escrow_id)?;

    if let Some(ref mut d) = dispute {
        d.status = DisputeStatus::Resolved;
        d.clear_resolution();
        d.resolved_by = Some(actor.clone());
        d.resolved_at = env.ledger().timestamp();
        save_dispute(env, escrow_id, d);
    }

    let transition_index = save_escrow(env, escrow_id, &escrow, Some(&prev_state))
        .ok_or(ContractError::InvalidStateTransition)?;

    // ── INTERACTIONS (external token transfers) — state already persisted ──
    payout(env, &escrow.token, &buyer, escrow.amount);
    payout_basket_tokens(env, escrow_id, &buyer, None)?;

    emit_escrow_canceled(
        env,
        escrow_id,
        transition_index,
        seller_addr,
        actor.clone(),
        prev_state,
        escrow.state.clone(),
    );

    Ok(())
}
