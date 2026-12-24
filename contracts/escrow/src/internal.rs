//! Shared internal helpers used across the instructions, admin, disputes,
//! and queries modules: storage read/write, validation, fee math, and
//! resolver-vote tallying. Not part of the contract's public interface.

use crate::types::BoundedPayees;
use crate::*;
use soroban_sdk::{token, Address, Bytes, Env, String, Symbol, TryFromVal, Vec};

/// Maps an escrow's terminal state to the most specific rejection error, or
/// returns `fallback` for states that have no dedicated code.
///
/// Call sites read as `return Err(terminal_state_error(&escrow.state,
/// ContractError::InvalidState));` so that an action rejected because the
/// escrow is already `Completed`/`Refunded` surfaces `EscrowAlreadyCompleted`/
/// `EscrowAlreadyRefunded` instead of a generic `InvalidState`. Every other
/// state (including the other terminals, `Canceled` and `Expired`) keeps the
/// caller-supplied `fallback`.
pub(crate) fn terminal_state_error(state: &EscrowState, fallback: ContractError) -> ContractError {
    match state {
        EscrowState::Completed => ContractError::EscrowAlreadyCompleted,
        EscrowState::Refunded => ContractError::EscrowAlreadyRefunded,
        _ => fallback,
    }
}

/// Decodes one stored vote, back-filling `reason`/`memo` (added in issue
/// #1413) for entries serialized before they existed. Mirrors
/// [`decode_dispute`]: a `#[contracttype]` struct is stored as a map keyed
/// by field name and fails to decode when a key is missing.
fn decode_vote(env: &Env, mut raw: soroban_sdk::Map<Symbol, soroban_sdk::Val>) -> ResolverVote {
    use soroban_sdk::{IntoVal, TryFromVal};

    let reason_key = Symbol::new(env, "reason");
    if !raw.contains_key(reason_key.clone()) {
        let none: Option<Symbol> = None;
        raw.set(reason_key, none.into_val(env));
    }
    let memo_key = Symbol::new(env, "memo");
    if !raw.contains_key(memo_key.clone()) {
        let none: Option<Bytes> = None;
        raw.set(memo_key, none.into_val(env));
    }
    let val: soroban_sdk::Val = raw.into_val(env);
    ResolverVote::try_from_val(env, &val)
        .unwrap_or_else(|_| soroban_sdk::panic_with_error!(env, ContractError::DisputeNotFound))
}

pub(crate) fn load_resolver_votes(env: &Env, escrow_id: u64) -> Vec<ResolverVote> {
    use crate::DataKey;
    use soroban_sdk::Map;

    // Read as raw field maps so entries serialized before `reason`/`memo`
    // existed still decode (see `decode_vote`).
    let raw: Vec<Map<Symbol, soroban_sdk::Val>> = env
        .storage()
        .persistent()
        .get(&DataKey::ResolverVotes(escrow_id))
        .unwrap_or(Vec::new(env));
    let mut votes = Vec::new(env);
    for entry in raw.iter() {
        votes.push_back(decode_vote(env, entry));
    }
    votes
}

/// Save resolver votes to storage
pub(crate) fn save_resolver_votes(env: &Env, escrow_id: u64, votes: &Vec<ResolverVote>) {
    use crate::DataKey;
    env.storage()
        .persistent()
        .set(&DataKey::ResolverVotes(escrow_id), votes);
    // Extend TTL for votes
    let ext = get_ttl_extension(env);
    env.storage().persistent().extend_ttl(
        &DataKey::ResolverVotes(escrow_id),
        ext / TTL_THRESHOLD_DIVISOR,
        ext,
    );
}

/// Add or update a vote from a resolver, persisting the voter's optional
/// `reason`/`memo` rationale (issue #1413) so it survives below-quorum
/// rounds and remains visible via `get_resolver_votes`.
pub(crate) fn add_or_update_vote(
    env: &Env,
    escrow_id: u64,
    resolver: &Address,
    resolution: ResolutionType,
    reason: Option<Symbol>,
    memo: Option<Bytes>,
) -> Vec<ResolverVote> {
    let mut votes = load_resolver_votes(env, escrow_id);
    let current_time = env.ledger().timestamp();

    // Check if this resolver already voted
    let mut found = false;
    for i in 0..votes.len() {
        if let Some(vote) = votes.get(i) {
            if vote.resolver == *resolver {
                // Update existing vote
                let mut updated = vote.clone();
                updated.resolution = resolution.clone();
                updated.voted_at = current_time;
                updated.reason.clone_from(&reason);
                updated.memo.clone_from(&memo);
                votes.set(i, updated);
                found = true;
                break;
            }
        }
    }

    if !found {
        // Add new vote
        votes.push_back(ResolverVote {
            resolver: resolver.clone(),
            resolution,
            voted_at: current_time,
            reason,
            memo,
        });
    }

    votes
}

/// Picks the rationale persisted for a quorum-completing resolution
/// (issue #1413): the deciding vote's own `reason`/`memo` when it supplied
/// any, otherwise the earliest recorded vote for the same resolution that
/// carries a rationale — so pre-quorum voters' reasons are not lost when
/// the quorum-completing call used the plain `vote()` entry point.
pub(crate) fn quorum_rationale(
    env: &Env,
    votes: &Vec<ResolverVote>,
    final_resolution: &ResolutionType,
    reason: Option<Symbol>,
    memo: Bytes,
) -> (Option<Symbol>, Bytes) {
    if reason.is_some() || !memo.is_empty() {
        return (reason, memo);
    }
    for vote in votes.iter() {
        if &vote.resolution == final_resolution && (vote.reason.is_some() || vote.memo.is_some()) {
            return (
                vote.reason.clone(),
                vote.memo.clone().unwrap_or_else(|| Bytes::new(env)),
            );
        }
    }
    (None, Bytes::new(env))
}

/// Tally votes and determine if resolution should be executed.
/// Returns the winning resolution if threshold is met.
///
/// See [`crate::types::MultiResolver`] for the deadlock risk this threshold
/// check is subject to, and the escape hatches that bound it.
pub(crate) fn tally_votes(
    votes: &Vec<ResolverVote>,
    threshold: u32,
) -> Result<Option<ResolutionType>, ContractError> {
    if votes.is_empty() {
        return Ok(None);
    }

    // Release and Refund keep their historical precedence; a `Split` only
    // wins when resolvers cast the *same* `Split(bps)` (exact match) in
    // numbers that reach the threshold.
    for candidate in [ResolutionType::Release, ResolutionType::Refund] {
        if count_votes_for(votes, &candidate)? >= threshold {
            return Ok(Some(candidate));
        }
    }

    for i in 0..votes.len() {
        if let Some(vote) = votes.get(i) {
            if matches!(vote.resolution, ResolutionType::Split(_))
                && count_votes_for(votes, &vote.resolution)? >= threshold
            {
                return Ok(Some(vote.resolution));
            }
        }
    }

    Ok(None)
}

/// Number of recorded votes that exactly match `resolution`.
fn count_votes_for(
    votes: &Vec<ResolverVote>,
    resolution: &ResolutionType,
) -> Result<u32, ContractError> {
    let mut count = 0u32;
    for vote in votes.iter() {
        if &vote.resolution == resolution {
            count = count.checked_add(1).ok_or(ContractError::ArithmeticError)?;
        }
    }
    Ok(count)
}

/// Weighted deadlock fallback used once a multi-resolver vote can no longer
/// reach its threshold — either because `DISPUTE_DEADLOCK_WINDOW` elapsed with
/// a split vote, or because every committee member has voted and no exact
/// resolution can reach the threshold (issue #1419).
///
/// Every cast vote maps to a seller-side basis-point weight:
/// `Release → 10_000`, `Refund → 0`, `Split(bps) → bps`. The fallback
/// resolution is `Split(floor(sum / vote_count))` — the average seller share
/// across *all* votes, so `Split` votes contribute proportionally instead of
/// collapsing into an arbitrary Release/Refund bucket. The result is clamped
/// to the meaningful range: an average of `0` resolves to `Refund`, an average
/// of `>= 10_000` resolves to `Release`, and anything in between yields
/// `Split(avg)` with `avg` strictly inside `1..=9_999`.
pub(crate) fn tally_votes_deadlock(votes: &Vec<ResolverVote>) -> ResolutionType {
    let mut weight_sum: u64 = 0;
    let mut vote_count: u64 = 0;
    for vote in votes.iter() {
        let weight: u64 = match &vote.resolution {
            ResolutionType::Release => u64::from(BASIS_POINTS),
            ResolutionType::Refund => 0,
            // `Split(bps)` is validated to `bps <= BASIS_POINTS` at vote time;
            // the min is defence in depth against a corrupted vote record.
            ResolutionType::Split(bps) => u64::from(*bps).min(u64::from(BASIS_POINTS)),
        };
        weight_sum = weight_sum.saturating_add(weight);
        vote_count = vote_count.saturating_add(1);
    }

    if vote_count == 0 {
        return ResolutionType::Refund;
    }

    let average = weight_sum / vote_count;
    if average >= u64::from(BASIS_POINTS) {
        ResolutionType::Release
    } else if average == 0 {
        ResolutionType::Refund
    } else {
        // `average` is in `1..=9_999` here, inside the strict Split bounds.
        ResolutionType::Split(u32::try_from(average).unwrap_or(u32::MAX))
    }
}
#[allow(dead_code)]
pub(crate) fn ensure_not_paused(env: &Env) -> Result<(), ContractError> {
    let paused = crate::storage::read_global_config(env).state_flags
        & crate::types::GLOBAL_CONFIG_FLAG_PAUSED
        != 0;
    if paused {
        return Err(ContractError::ContractPaused);
    }
    Ok(())
}

/// Rejects a privileged admin entry point that has been individually paused
/// with `pause_action(Symbol::new(env, action))` (#1237), returning
/// `ContractPaused`.
///
/// Unlike [`ensure_action_not_paused`], this deliberately ignores the global
/// pause flag: a global pause halts user flows during an incident, and the
/// admin must still be able to ship a fix (upgrade, fee correction) while it
/// is in force. Admin operations are only blocked when paused one by one.
/// `pause_action`/`unpause_action` themselves are never guarded, so a paused
/// admin action can always be re-enabled. The full list of guarded symbols
/// is documented in `ADMIN.md` ("Pausable admin actions").
pub(crate) fn ensure_admin_action_not_paused(env: &Env, action: &str) -> Result<(), ContractError> {
    let action_paused: bool = env
        .storage()
        .instance()
        .get(&DataKey::ActionPaused(Symbol::new(env, action)))
        .unwrap_or(false);
    if action_paused {
        return Err(ContractError::ContractPaused);
    }
    Ok(())
}

pub(crate) fn ensure_action_not_paused(env: &Env, action: Symbol) -> Result<(), ContractError> {
    let paused = crate::storage::read_global_config(env).state_flags
        & crate::types::GLOBAL_CONFIG_FLAG_PAUSED
        != 0;
    if paused {
        return Err(ContractError::ContractPaused);
    }
    let action_paused: bool = env
        .storage()
        .instance()
        .get(&DataKey::ActionPaused(action))
        .unwrap_or(false);
    if action_paused {
        return Err(ContractError::ContractPaused);
    }
    Ok(())
}

/// Shared validation for a resolver-supplied [`ResolutionType`], invoked by
/// every entry point that records or acts on a resolution
/// (`resolve_dispute`, `resolve_dispute_with_reason`, `vote`,
/// `vote_with_reason`, and `finalize_dispute`). `Split(bps)` must be a strict
/// partial split in `1..=9_999` basis points; `0` and `10_000` duplicate
/// `Refund` and `Release` and are rejected with `InvalidSplitBps` so full
/// outcomes have exactly one canonical encoding.
pub(crate) fn validate_resolution(res: &ResolutionType) -> Result<(), ContractError> {
    res.validate()
}

pub(crate) fn require_admin(env: &Env) -> Result<Address, ContractError> {
    env.storage()
        .instance()
        .get(&DataKey::Admin)
        .ok_or(ContractError::NotAuthorized)
}

pub(crate) fn require_admin_caller(env: &Env, caller: &Address) -> Result<Address, ContractError> {
    let admin = require_admin(env)?;
    if caller != &admin {
        return Err(ContractError::NotAuthorized);
    }
    Ok(admin)
}

pub(crate) fn read_fee_config(env: &Env) -> FeeConfig {
    crate::storage::read_fee_config(env)
}

pub(crate) fn read_global_config(env: &Env) -> GlobalConfig {
    crate::storage::read_global_config(env)
}

pub(crate) fn write_fee_config(env: &Env, fee_config: &FeeConfig) {
    crate::storage::write_fee_config(env, fee_config);
}

pub(crate) fn contains(list: &soroban_sdk::Vec<Address>, target: &Address) -> bool {
    for item in list.iter() {
        if item == *target {
            return true;
        }
    }
    false
}

/// Returns whether the token allowlist is currently enforced.
///
/// # Security: the allowlist is **off** unless an operator turns it on
///
/// The flag defaults to `false`, so out of the box *any* SEP-41 contract can
/// be used as an escrow token. That is a deliberate backward-compatibility
/// default, **not** a safe production setting: every payout in this contract is
/// an external call into the token contract (`payout`, `distribute_to_payees`,
/// `payout_basket_tokens`, fee transfers), and a hostile token can re-enter the
/// escrow, burn the budget, or misreport balances while settlement is in
/// flight. Escrows created against an untrusted token therefore inherit that
/// token's risk.
///
/// # Deployer requirement (do this before accepting real value)
///
/// 1. Call
///    [`Escrow::set_token_allowlist_enabled`](crate::Escrow::set_token_allowlist_enabled)
///    with `enabled = true` (admin-only; the timelocked pair
///    `queue_set_token_allowlist_enabled` /
///    `execute_set_token_allowlist_enabled` is available when the change should
///    be delayed).
/// 2. Add every vetted token with
///    [`Escrow::add_allowed_token`](crate::Escrow::add_allowed_token), and
///    verify the result with
///    [`Escrow::get_allowed_tokens`](crate::Escrow::get_allowed_tokens).
/// 3. Only then open the contract to users.
///
/// Once enabled, [`is_token_allowed`] rejects any token that is not present in
/// the allowlist with [`ContractError::TokenNotAllowed`], and the check is
/// applied on every escrow-creation path (`create_escrow`,
/// `create_escrow_with_expiration`, `batch_create_escrow`,
/// `create_basket_escrow`). See `SECURITY.md` ("Token Allowlisting") for the
/// full deployment checklist.
pub(crate) fn is_token_allowlist_enabled(env: &Env) -> bool {
    crate::storage::read_global_config(env).state_flags
        & crate::types::GLOBAL_CONFIG_FLAG_TOKEN_ALLOWLIST_ENABLED
        != 0
}

/// Enforces the token allowlist when it is enabled, otherwise accepts any token.
///
/// When [`is_token_allowlist_enabled`] is `true`, `token` must be present in the
/// admin-managed allowlist ([`DataKey::TokenAllowlist`]) or the call fails with
/// [`ContractError::TokenNotAllowed`]. When the flag is `false` the check is a
/// no-op and every token is accepted — see the security notes on
/// [`is_token_allowlist_enabled`] for why operators should enable it before
/// mainnet.
pub(crate) fn is_token_allowed(env: &Env, token: &Address) -> Result<(), ContractError> {
    if !is_token_allowlist_enabled(env) {
        return Ok(());
    }
    // Issue #1463: membership is an O(1) per-address persistent-key lookup;
    // the legacy instance `Vec<Address>` is drained into that layout lazily
    // on first access.
    if crate::storage::is_token_allowlisted(env, token) {
        return Ok(());
    }
    Err(ContractError::TokenNotAllowed)
}

pub(crate) fn read_platform_fee_bps(env: &Env) -> u32 {
    crate::storage::read_global_config(env).platform_fee_bps
}

pub(crate) fn write_platform_fee_bps(env: &Env, fee_bps: u32) {
    crate::storage::update_global_config(env, |c| c.platform_fee_bps = fee_bps);
}

pub(crate) fn read_treasury(env: &Env) -> Result<Address, ContractError> {
    crate::storage::read_global_config(env)
        .treasury
        .ok_or(ContractError::NotInitialized)
}

pub(crate) fn write_treasury(env: &Env, treasury: &Address) {
    crate::storage::update_global_config(env, |c| c.treasury = Some(treasury.clone()));
}

pub(crate) fn validate_escrow_fee_bps(fee_bps: u32) -> Result<(), ContractError> {
    if fee_bps > MAX_ESCROW_FEE_BPS {
        return Err(ContractError::FeeExceedsMax);
    }
    Ok(())
}

/// Rejects shipping windows outside `MIN_SHIPPING_WINDOW..=MAX_SHIPPING_WINDOW`.
///
/// A zero window allows an immediate dispute with no shipping time, while an
/// unbounded value (e.g. `u64::MAX`) would lock funds indefinitely.
pub(crate) fn validate_shipping_window(shipping_window: u64) -> Result<(), ContractError> {
    if !(MIN_SHIPPING_WINDOW..=MAX_SHIPPING_WINDOW).contains(&shipping_window) {
        return Err(ContractError::InvalidShippingWindow);
    }
    Ok(())
}

/// Rejects grace periods above `MAX_GRACE_PERIOD`, which would keep a funded
/// escrow's pending schedule alive (and its funds locked) for an unbounded time.
pub(crate) fn validate_grace_period(grace_period: u64) -> Result<(), ContractError> {
    if grace_period > crate::MAX_GRACE_PERIOD {
        return Err(ContractError::GracePeriodTooLong);
    }
    Ok(())
}

/// Validates resolver set to ensure no conflicts with seller/buyer, and for a
/// `Fallback` set that the backup's `dispute_deadline` lies between
/// `MIN_FALLBACK_DEADLINE_OFFSET` and `MAX_FALLBACK_DEADLINE_OFFSET` past the
/// current ledger timestamp.
pub(crate) fn validate_resolvers(
    resolvers: &ResolverSet,
    payees: &BoundedPayees,
    buyer: Option<&Address>,
) -> Result<(), ContractError> {
    // Ensure resolvers are distinct from every payee and the buyer.
    for payee in payees.inner.iter() {
        if resolvers.contains(&payee.address) {
            return Err(ContractError::ConflictingRoles);
        }
    }

    if let Some(b) = buyer {
        if resolvers.contains(b) {
            return Err(ContractError::ConflictingRoles);
        }
    }

    // For multi-resolver, validate threshold
    if let ResolverSet::Multi(m) = resolvers {
        let count = m.resolvers.len();
        if count == 0 || m.threshold == 0 || m.threshold > count {
            return Err(ContractError::InvalidResolverThreshold);
        }

        // Ensure all resolvers are unique
        let mut seen = soroban_sdk::Vec::new(m.resolvers.env());
        for resolver in m.resolvers.iter() {
            if contains(&seen, &resolver) {
                return Err(ContractError::DuplicateResolver);
            }
            seen.push_back(resolver);
        }
    } else if let ResolverSet::Fallback(f) = resolvers {
        if f.primary == f.backup {
            return Err(ContractError::DuplicateResolver);
        }

        let now = f.primary.env().ledger().timestamp();

        // A deadline in the past (or too close to now) would co-authorize the
        // backup immediately, defeating the primary's exclusive window.
        let min_deadline = now
            .checked_add(MIN_FALLBACK_DEADLINE_OFFSET)
            .ok_or(ContractError::ArithmeticOverflow)?;
        if f.dispute_deadline < min_deadline {
            return Err(ContractError::InvalidFallbackDeadline);
        }

        // An unbounded deadline (e.g. u64::MAX) would never admit the backup,
        // leaving disputed funds locked if the primary stops responding.
        let max_deadline = now
            .checked_add(MAX_FALLBACK_DEADLINE_OFFSET)
            .ok_or(ContractError::ArithmeticOverflow)?;
        if f.dispute_deadline > max_deadline {
            return Err(ContractError::InvalidFallbackDeadline);
        }
    }

    Ok(())
}

pub(crate) fn validate_resolver_fee_bps(fee_bps: u32) -> Result<(), ContractError> {
    if fee_bps > MAX_ESCROW_FEE_BPS {
        return Err(ContractError::FeeExceedsMax);
    }
    Ok(())
}

pub(crate) fn validate_payees(env: &Env, payees: &BoundedPayees) -> Result<(), ContractError> {
    if payees.inner.is_empty() {
        return Err(ContractError::InvalidAddress);
    }

    if payees.inner.len() > crate::types::MAX_PAYEES {
        return Err(ContractError::InvalidAddress);
    }

    let zero = crate::zero_address(env);
    let mut total_bps: u32 = 0;
    for i in 0..payees.inner.len() {
        let payee = payees
            .inner
            .get(i)
            .ok_or(ContractError::PayeeIndexOutOfBounds)?;

        for j in (i + 1)..payees.inner.len() {
            let other = payees
                .inner
                .get(j)
                .ok_or(ContractError::PayeeIndexOutOfBounds)?;
            if payee.address == other.address {
                return Err(ContractError::ConflictingRoles);
            }
        }
        let bps = payee.bps;

        // Reject zero-share payees so every payee strictly increases the cumulative sum.
        if bps == 0 {
            return Err(ContractError::PayeeBpsMismatch);
        }

        // Enforce strict monotonicity and prevent arithmetic wrap/overflow.
        let next_total = total_bps
            .checked_add(bps)
            .ok_or(ContractError::ArithmeticError)?;
        if next_total <= total_bps || next_total > BASIS_POINTS {
            return Err(ContractError::PayeeBpsMismatch);
        }
        total_bps = next_total;

        // Validate each payee address is not zero
        if payee.address == zero {
            return Err(ContractError::InvalidAddress);
        }
    }

    if total_bps != BASIS_POINTS {
        return Err(ContractError::PayeeBpsMismatch);
    }

    Ok(())
}

pub(crate) fn validate_arbitration_fee_bps(fee_bps: u32) -> Result<(), ContractError> {
    if fee_bps > MAX_ARBITRATION_FEE_BPS {
        return Err(ContractError::ArbitrationFeeExceedsMax);
    }
    Ok(())
}

/// Validates that the combined protocol + arbitration fees don't exceed `MAX_COMBINED_FEE_BPS`.
///
/// This prevents the attack where an admin sets both fees to their maximum values,
/// draining entire escrows through fees.
pub(crate) fn validate_combined_fees(
    protocol_fee_bps: u32,
    arbitration_fee_bps: u32,
) -> Result<(), ContractError> {
    let combined = protocol_fee_bps
        .checked_add(arbitration_fee_bps)
        .ok_or(ContractError::ArithmeticError)?;
    if combined > MAX_COMBINED_FEE_BPS {
        return Err(ContractError::FeeExceedsMax);
    }
    Ok(())
}

/// Validates the three global fee rates as both individual bounds and a
/// combined ceiling. Escrow-level resolver fees are checked separately by
/// `validate_total_fee_bps` against `MAX_TOTAL_FEE_BPS`.
pub(crate) fn validate_global_fee_combo(
    protocol_bps: u32,
    platform_bps: u32,
    arbitration_bps: u32,
) -> Result<(), ContractError> {
    if protocol_bps > MAX_ESCROW_FEE_BPS {
        return Err(ContractError::ProtocolFeeExceedsMax);
    }
    if platform_bps > MAX_PLATFORM_FEE_BPS {
        return Err(ContractError::PlatformFeeExceedsMax);
    }
    if arbitration_bps > MAX_ARBITRATION_FEE_BPS {
        return Err(ContractError::ArbitrationFeeExceedsMax);
    }
    let combined = protocol_bps
        .checked_add(platform_bps)
        .and_then(|total| total.checked_add(arbitration_bps))
        .ok_or(ContractError::ArithmeticError)?;
    if combined > MAX_COMBINED_FEE_BPS {
        return Err(ContractError::FeeExceedsMax);
    }
    Ok(())
}

/// Validates that the cumulative sum of all concurrent fee rates
/// (`protocol_fee_bps + platform_fee_bps + arbitration_fee_bps + resolver_fee_bps`)
/// does not exceed `MAX_TOTAL_FEE_BPS` (2,500 = 25%).
pub(crate) fn validate_total_fee_bps(
    protocol_fee_bps: u32,
    platform_fee_bps: u32,
    arbitration_fee_bps: u32,
    resolver_fee_bps: u32,
) -> Result<(), ContractError> {
    let total = protocol_fee_bps
        .checked_add(platform_fee_bps)
        .and_then(|s| s.checked_add(arbitration_fee_bps))
        .and_then(|s| s.checked_add(resolver_fee_bps))
        .ok_or(ContractError::FeeCalculationOverflow)?;
    if total > crate::MAX_TOTAL_FEE_BPS {
        return Err(ContractError::FeeExceedsMax);
    }
    Ok(())
}

pub(crate) fn validate_amount_limits(
    min_amount: i128,
    max_amount: i128,
) -> Result<(), ContractError> {
    if max_amount > crate::MAX_ESCROW_AMOUNT {
        return Err(ContractError::AmountExceedsMaximum);
    }
    if min_amount < crate::MIN_ESCROW_AMOUNT {
        return Err(ContractError::AmountBelowMinimum);
    }
    if min_amount > max_amount {
        return Err(ContractError::InvalidAmount);
    }
    Ok(())
}

/// Validates a proposed new fee collector and returns the current one.
///
/// Applies the same invariants `initialize` enforces on the *initial*
/// collector, so the immediate (`set_fee_collector`) and timelocked
/// (`execute_set_fee_collector`) update paths cannot drift from them:
/// - it may not be the all-zero address (`InvalidAddress`);
/// - it may not be the contract's own address (`InvalidAddress`) — fees sent
///   to the contract are stranded there and cannot be swept by an operator;
/// - it may not equal the current admin (`InvalidAddress`) — the admin and
///   fee-collector roles are kept separate so a single compromised key
///   cannot both govern the contract and sweep its fees;
/// - it may not be a no-op change (`SameAddress`).
///
/// Returns the current collector so the caller can emit
/// `fee_collector_pending`.
pub(crate) fn validate_fee_collector_change(
    env: &Env,
    new_collector: &Address,
) -> Result<Address, ContractError> {
    if *new_collector == crate::zero_address(env) {
        return Err(ContractError::InvalidAddress);
    }

    if *new_collector == env.current_contract_address() {
        return Err(ContractError::InvalidAddress);
    }

    let admin = require_admin(env)?;
    if *new_collector == admin {
        return Err(ContractError::InvalidAddress);
    }

    let old_collector: Address = crate::storage::read_global_config(env)
        .fee_collector
        .ok_or(ContractError::NotInitialized)?;

    if *new_collector == old_collector {
        return Err(ContractError::SameAddress);
    }

    Ok(old_collector)
}

/// Validates a proposed new treasury and returns the current one.
///
/// Mirrors the fee collector invariant checks, but uses the treasury role that
/// receives platform fees and therefore must not be changed by a typo or an
/// accidental admin input. The active treasury is kept unchanged until the new
/// address explicitly calls `accept_treasury`.
///
/// Rejects the all-zero address, the contract's own address, and the current
/// admin, all with `InvalidAddress`; a no-op change is `SameAddress`.
/// Returns `Ok(None)` when no treasury has been configured yet — `initialize`
/// leaves `GlobalConfig.treasury` unset, so the *initial* treasury bootstrap
/// must be allowed through this same validation path (issue #1424). In that
/// case only the zero-address, admin, and fee-collector role-conflict checks
/// apply; the `SameAddress` no-op check is skipped because there is no
/// current treasury to compare against.
pub(crate) fn validate_treasury_change(
    env: &Env,
    new_treasury: &Address,
) -> Result<Option<Address>, ContractError> {
    if *new_treasury == crate::zero_address(env) {
        return Err(ContractError::InvalidAddress);
    }

    if *new_treasury == env.current_contract_address() {
        return Err(ContractError::InvalidAddress);
    }

    let admin = require_admin(env)?;
    if *new_treasury == admin {
        return Err(ContractError::InvalidAddress);
    }

    let config = crate::storage::read_global_config(env);
    if config
        .fee_collector
        .as_ref()
        .is_some_and(|collector| collector == new_treasury)
    {
        return Err(ContractError::InvalidAddress);
    }

    if let Some(old_treasury) = &config.treasury {
        if new_treasury == old_treasury {
            return Err(ContractError::SameAddress);
        }
    }

    Ok(config.treasury)
}

/// Validates a proposed new admin (issue #1453), enforcing the same role
/// separation `initialize` applies to the initial admin so a timelocked or
/// test-helper rotation cannot create a conflicting-role state:
///
/// - the address must be non-zero (`InvalidAddress`);
/// - it must not be the current admin (`SameAddress`);
/// - it must not equal the active fee collector or treasury (`InvalidAddress`);
/// - it must not equal a `PendingFeeCollector` / `PendingTreasury` rotation
///   queued to become active (`InvalidAddress`).
///
/// `config` is the caller's already-loaded [`GlobalConfig`]; the admin itself
/// is read fresh because it lives outside `GlobalConfig`.
pub(crate) fn validate_admin_change(
    env: &Env,
    config: &GlobalConfig,
    new_admin: &Address,
) -> Result<(), ContractError> {
    if *new_admin == crate::zero_address(env) {
        return Err(ContractError::InvalidAddress);
    }
    if *new_admin == require_admin(env)? {
        return Err(ContractError::SameAddress);
    }
    if config.fee_collector.as_ref() == Some(new_admin)
        || config.treasury.as_ref() == Some(new_admin)
    {
        return Err(ContractError::InvalidAddress);
    }
    let instance = env.storage().instance();
    if instance
        .get::<DataKey, Address>(&DataKey::PendingFeeCollector)
        .is_some_and(|pending| &pending == new_admin)
        || instance
            .get::<DataKey, Address>(&DataKey::PendingTreasury)
            .is_some_and(|pending| &pending == new_admin)
    {
        return Err(ContractError::InvalidAddress);
    }
    Ok(())
}

/// Updates the arbitration fee. Validates that arbitration fee + current
/// protocol fee doesn't exceed combined cap.
///
/// Doges not call `caller.require_auth()` — both callers (`set_arbitration_fee`,
/// `execute_set_arbitration_fee`) authenticate `caller` at their own top, per
/// the standardized require_auth-at-entry-point convention.
pub(crate) fn update_arbitration_fee(
    env: &Env,
    caller: &Address,
    fee_bps: u32,
) -> Result<u32, ContractError> {
    let admin = require_admin(env)?;
    if caller != &admin {
        return Err(ContractError::NotAuthorized);
    }
    validate_arbitration_fee_bps(fee_bps)?;
    let mut config = read_fee_config(env);
    let global_config = read_global_config(env);
    validate_global_fee_combo(
        global_config.protocol_fee_bps,
        global_config.platform_fee_bps,
        fee_bps,
    )?;
    validate_total_fee_bps(
        global_config.protocol_fee_bps,
        global_config.platform_fee_bps,
        fee_bps,
        0,
    )?;
    let old_fee = config.arbitration_fee_bps;
    config.arbitration_fee_bps = fee_bps;
    write_fee_config(env, &config);
    Ok(old_fee)
}

/// Effective TTL extension (in ledgers) applied to every `extend_ttl` call:
/// the admin-configured `TtlExtensionLedgers` value, or `DEFAULT_TTL_EXTENSION`
/// when none has been set.
///
/// Thin re-export of [`crate::storage::get_ttl_extension`] so the instructions,
/// admin, and disputes modules — which reach for helpers through `internal` —
/// resolve the value through the exact same code path as the `storage` layer,
/// leaving one implementation to keep correct.
pub(crate) fn get_ttl_extension(env: &Env) -> u32 {
    crate::storage::get_ttl_extension(env)
}

/// Saves the escrow and returns the new history index if the state changed.
/// Callers that already know the pre-mutation state (most do — they hold it
/// from `load_escrow` before overwriting `escrow.state`) should pass it via
/// `prev_state` to avoid a redundant persistent read of the same key that
/// `load_escrow` already paid for. Pass `None` only when there is no prior
/// escrow to compare against (e.g. first save on creation).
pub(crate) fn save_escrow(
    env: &Env,
    id: u64,
    escrow: &EscrowData,
    prev_state: Option<&EscrowState>,
) -> Option<u32> {
    let key = DataKey::Escrow(id);
    let ext = get_ttl_extension(env);
    let state_changed = if let Some(prev) = prev_state {
        *prev != escrow.state
    } else {
        let previous: Option<EscrowData> = env.storage().persistent().get(&key);
        previous
            .as_ref()
            .is_none_or(|existing| existing.state != escrow.state)
    };

    env.storage().persistent().set(&key, escrow);
    env.storage()
        .persistent()
        .extend_ttl(&key, ext / TTL_THRESHOLD_DIVISOR, ext);

    state_changed.then(|| append_state_history(env, id, &escrow.state))
}

/// Decodes a stored escrow, back-filling fee snapshot fields added after the
/// entry was written. Legacy funded escrows default to the current global
/// rates so behavior matches pre-snapshot deployments until they are rewritten.
fn decode_escrow(
    env: &Env,
    mut raw: soroban_sdk::Map<Symbol, soroban_sdk::Val>,
) -> Result<EscrowData, ContractError> {
    use soroban_sdk::{IntoVal, TryFromVal};

    let config = crate::storage::read_global_config(env);
    let platform_key = Symbol::new(env, "platform_fee_bps");
    if !raw.contains_key(platform_key.clone()) {
        let funded = raw
            .get(Symbol::new(env, "packed_timestamps"))
            .and_then(|v| u64::try_from_val(env, &v).ok())
            .is_some_and(|ts| ts != 0);
        let default_platform = if funded { config.platform_fee_bps } else { 0 };
        raw.set(platform_key, default_platform.into_val(env));
    }
    let arbitration_key = Symbol::new(env, "arbitration_fee_bps");
    if !raw.contains_key(arbitration_key.clone()) {
        let funded = raw
            .get(Symbol::new(env, "packed_timestamps"))
            .and_then(|v| u64::try_from_val(env, &v).ok())
            .is_some_and(|ts| ts != 0);
        let default_arbitration = if funded {
            config.arbitration_fee_bps
        } else {
            0
        };
        raw.set(arbitration_key, default_arbitration.into_val(env));
    }
    let val: soroban_sdk::Val = raw.into_val(env);
    // A present-but-undecodable payload is corruption, not a missing record:
    // surface `StorageDecodeError` instead of `EscrowNotFound` (issue #1410).
    EscrowData::try_from_val(env, &val).map_err(|_| ContractError::StorageDecodeError)
}

pub(crate) fn is_terminal_state(state: &EscrowState) -> bool {
    matches!(
        state,
        EscrowState::Completed
            | EscrowState::Refunded
            | EscrowState::Canceled
            | EscrowState::Expired
    )
}

/// Reads an escrow record without extending its persistent storage TTL.
///
/// Used by batch and simulation-oriented read queries (`get_escrows_by_ids`,
/// `get_escrows_by_ids_optional`, `get_state_history_page`) so read paths do
/// not incur persistent write side effects.
pub(crate) fn peek_escrow(env: &Env, id: u64) -> Result<EscrowData, ContractError> {
    let key = DataKey::Escrow(id);
    let raw_val: soroban_sdk::Val = env
        .storage()
        .persistent()
        .get(&key)
        .ok_or(ContractError::EscrowNotFound)?;
    let raw = soroban_sdk::Map::<Symbol, soroban_sdk::Val>::try_from_val(env, &raw_val)
        .map_err(|_| ContractError::StorageDecodeError)?;
    decode_escrow(env, raw)
}

pub(crate) fn load_escrow(env: &Env, id: u64) -> Result<EscrowData, ContractError> {
    let escrow = peek_escrow(env, id)?;
    let key = DataKey::Escrow(id);
    let ext = get_ttl_extension(env);
    env.storage()
        .persistent()
        .extend_ttl(&key, ext / TTL_THRESHOLD_DIVISOR, ext);
    Ok(escrow)
}

/// Number of low bits of a packed history entry given to the timestamp; the
/// remaining high bits hold the `EscrowState` discriminant. 56 bits of Unix
/// seconds vastly outlives any escrow, so this loses no practical range
/// while letting each history entry be stored as a single `u64` instead of
/// a `(EscrowState, u64)` tuple.
const HISTORY_TIMESTAMP_BITS: u32 = 56;
const HISTORY_TIMESTAMP_MASK: u64 = (1u64 << HISTORY_TIMESTAMP_BITS) - 1;
// The history starts with this marker only after pruning begins. Its low
// bits contain the next transition index, while valid entries use state codes.
const HISTORY_INDEX_MARKER: u64 = 0xff << HISTORY_TIMESTAMP_BITS;

fn pack_history_entry(state: &EscrowState, timestamp: u64) -> u64 {
    (u64::from(state.to_history_code()) << HISTORY_TIMESTAMP_BITS)
        | (timestamp & HISTORY_TIMESTAMP_MASK)
}

fn unpack_history_entry(packed: u64) -> (EscrowState, u64) {
    let code = (packed >> HISTORY_TIMESTAMP_BITS) as u8;
    (
        EscrowState::from_history_code(code),
        packed & HISTORY_TIMESTAMP_MASK,
    )
}

fn decode_history(env: &Env, packed: &Vec<u64>) -> Vec<(EscrowState, u64)> {
    let mut result = Vec::new(env);
    for entry in packed
        .iter()
        .filter(|entry| entry & HISTORY_INDEX_MARKER != HISTORY_INDEX_MARKER)
    {
        result.push_back(unpack_history_entry(entry));
    }
    result
}

pub(crate) fn append_state_history(env: &Env, id: u64, state: &EscrowState) -> u32 {
    let key = DataKey::EscrowStateHistory(id);
    let ext = get_ttl_extension(env);
    let mut history: Vec<u64> = env
        .storage()
        .persistent()
        .get(&key)
        .unwrap_or_else(|| Vec::new(env));

    let mut transition_index = history.len();
    if transition_index > MAX_STATE_HISTORY_ENTRIES {
        let marker = history
            .pop_front()
            .unwrap_or_else(|| soroban_sdk::panic_with_error!(env, ContractError::InvalidState));
        transition_index = u32::try_from(marker & HISTORY_TIMESTAMP_MASK).unwrap_or_else(|_| {
            soroban_sdk::panic_with_error!(env, ContractError::ArithmeticOverflow)
        });
    }

    history.push_back(pack_history_entry(state, env.ledger().timestamp()));
    if history.len() > MAX_STATE_HISTORY_ENTRIES {
        history.pop_front();
        let next_index = transition_index.checked_add(1).unwrap_or_else(|| {
            soroban_sdk::panic_with_error!(env, ContractError::ArithmeticOverflow)
        });
        history.push_front(HISTORY_INDEX_MARKER | u64::from(next_index));
    }
    env.storage().persistent().set(&key, &history);
    env.storage()
        .persistent()
        .extend_ttl(&key, ext / TTL_THRESHOLD_DIVISOR, ext);
    transition_index
}

pub(crate) fn load_state_history(env: &Env, id: u64) -> Vec<(EscrowState, u64)> {
    let key = DataKey::EscrowStateHistory(id);
    let ext = get_ttl_extension(env);
    let packed: Vec<u64> = env
        .storage()
        .persistent()
        .get(&key)
        .unwrap_or_else(|| Vec::new(env));

    if !packed.is_empty() {
        env.storage()
            .persistent()
            .extend_ttl(&key, ext / TTL_THRESHOLD_DIVISOR, ext);
    }
    decode_history(env, &packed)
}

/// Load state history without extending TTL - used by query functions that
/// should not have side effects on storage rent.
pub(crate) fn load_state_history_no_ttl(env: &Env, id: u64) -> Vec<(EscrowState, u64)> {
    let key = DataKey::EscrowStateHistory(id);
    let packed: Vec<u64> = env
        .storage()
        .persistent()
        .get(&key)
        .unwrap_or_else(|| Vec::new(env));
    decode_history(env, &packed)
}

pub(crate) fn save_dispute(env: &Env, id: u64, dispute: &DisputeData) {
    let key = DataKey::Dispute(id);
    let ext = get_ttl_extension(env);
    env.storage().persistent().set(&key, dispute);
    env.storage()
        .persistent()
        .extend_ttl(&key, ext / TTL_THRESHOLD_DIVISOR, ext);
}

/// Decodes a stored dispute, back-filling fields added after the entry was
/// written. A `#[contracttype]` struct is stored as a map keyed by field name
/// and fails to decode when a key is missing, so any absent
/// `compensated_resolvers` (defaults to an empty `Vec`),
/// `resolution_reason` (defaults to `None`), or `resolution_memo` (defaults to
/// empty) is inserted before converting — covering every dispute layout
/// written before those fields existed, including pre-`compensated_resolvers`
/// records, so in-flight disputes survive upgrades (issue #1410).
/// Current-format entries are untouched.
fn decode_dispute(
    env: &Env,
    mut raw: soroban_sdk::Map<Symbol, soroban_sdk::Val>,
) -> Result<DisputeData, ContractError> {
    use soroban_sdk::{IntoVal, TryFromVal};

    let compensated_key = Symbol::new(env, "compensated_resolvers");
    if !raw.contains_key(compensated_key.clone()) {
        raw.set(
            compensated_key,
            soroban_sdk::Vec::<Address>::new(env).into_val(env),
        );
    }
    let reason_key = Symbol::new(env, "resolution_reason");
    if !raw.contains_key(reason_key.clone()) {
        let none: Option<Symbol> = None;
        raw.set(reason_key, none.into_val(env));
    }
    let memo_key = Symbol::new(env, "resolution_memo");
    if !raw.contains_key(memo_key.clone()) {
        raw.set(memo_key, soroban_sdk::Bytes::new(env).into_val(env));
    }
    let val: soroban_sdk::Val = raw.into_val(env);
    // A present-but-undecodable payload is corruption, not a missing record:
    // surface `StorageDecodeError` instead of `DisputeNotFound` (issue #1410).
    DisputeData::try_from_val(env, &val).map_err(|_| ContractError::StorageDecodeError)
}

pub(crate) fn load_dispute(env: &Env, id: u64) -> Result<DisputeData, ContractError> {
    let key = DataKey::Dispute(id);
    // Read as an untyped `Val` first so a present-but-wrong-shaped payload
    // surfaces `StorageDecodeError` rather than `DisputeNotFound` — `None`
    // storage lookups alone produce `DisputeNotFound` (issue #1410). The raw
    // field map read also lets entries serialized before
    // `compensated_resolvers` / `resolution_reason` / `resolution_memo`
    // existed still decode (see `decode_dispute`).
    let raw_val: soroban_sdk::Val = env
        .storage()
        .persistent()
        .get(&key)
        .ok_or(ContractError::DisputeNotFound)?;
    let raw = soroban_sdk::Map::<Symbol, soroban_sdk::Val>::try_from_val(env, &raw_val)
        .map_err(|_| ContractError::StorageDecodeError)?;
    let dispute = decode_dispute(env, raw)?;
    let ext = get_ttl_extension(env);
    env.storage()
        .persistent()
        .extend_ttl(&key, ext / TTL_THRESHOLD_DIVISOR, ext);
    Ok(dispute)
}

/// Persists a basket as a single capacity-bounded XDR value (issue #1232).
///
/// Writes go to the V2 key so that existing deployments keep reading their
/// legacy `BasketTokens(u64)` vectors unchanged until [`load_basket_tokens`]
/// migrates them on first access.
pub(crate) fn save_basket_tokens(
    env: &Env,
    escrow_id: u64,
    tokens: &BoundedBasket,
) -> Result<(), ContractError> {
    if tokens.len() > crate::MAX_BASKET_SIZE {
        return Err(ContractError::BasketIndexOutOfBounds);
    }
    let key = DataKey::BasketTokensV2(escrow_id);
    let ext = get_ttl_extension(env);
    env.storage().persistent().set(&key, tokens);
    env.storage()
        .persistent()
        .extend_ttl(&key, ext / TTL_THRESHOLD_DIVISOR, ext);
    // Issue #1449: reclaim the rent of any superseded legacy
    // `BasketTokens(escrow_id)` entry — V2 is authoritative once written.
    env.storage()
        .persistent()
        .remove(&DataKey::BasketTokens(escrow_id));
    Ok(())
}

/// Loads a basket, transparently migrating the legacy unbounded-vector layout.
///
/// The V2 key takes precedence. When only the legacy key exists, its value is
/// decoded as `Vec<TokenEntry>`, wrapped in a [`BoundedBasket`], written under
/// V2 and the stale key removed. This keeps deployed state readable without an
/// explicit migration transaction. Storage exceeding the physical basket cap
/// returns `BasketIndexOutOfBounds` without truncating entries or panicking.
pub(crate) fn load_basket_tokens(
    env: &Env,
    escrow_id: u64,
) -> Result<BoundedBasket, ContractError> {
    let key = DataKey::BasketTokensV2(escrow_id);
    let ext = get_ttl_extension(env);
    if let Some(basket) = env
        .storage()
        .persistent()
        .get::<DataKey, BoundedBasket>(&key)
    {
        let basket = BoundedBasket::try_new(basket.inner)
            .map_err(|_| ContractError::BasketIndexOutOfBounds)?;
        env.storage()
            .persistent()
            .extend_ttl(&key, ext / TTL_THRESHOLD_DIVISOR, ext);
        return Ok(basket);
    }

    let legacy_key = DataKey::BasketTokens(escrow_id);
    if !env.storage().persistent().has(&legacy_key) {
        // No basket data at all (single-token escrow): do not write a V2
        // entry — that would add a storage write to every funding.
        return Ok(BoundedBasket::new(soroban_sdk::Vec::new(env)));
    }
    let legacy: soroban_sdk::Vec<TokenEntry> = env
        .storage()
        .persistent()
        .get(&legacy_key)
        .ok_or(ContractError::BasketIndexOutOfBounds)?;
    let basket =
        BoundedBasket::try_new(legacy).map_err(|_| ContractError::BasketIndexOutOfBounds)?;
    env.storage().persistent().set(&key, &basket);
    env.storage()
        .persistent()
        .extend_ttl(&key, ext / TTL_THRESHOLD_DIVISOR, ext);
    env.storage().persistent().remove(&legacy_key);
    Ok(basket)
}

/// Clears stored basket amounts after an administrative full refund while
/// retaining token addresses for post-settlement accounting queries.
pub(crate) fn clear_basket_token_amounts(env: &Env, escrow_id: u64) -> Result<(), ContractError> {
    let mut basket = load_basket_tokens(env, escrow_id)?;
    if basket.is_empty() {
        return Ok(());
    }
    for i in 0..basket.len() {
        let mut entry = basket.get(i).ok_or(ContractError::BasketIndexOutOfBounds)?;
        entry.amount = 0;
        basket.inner.set(i, entry);
    }
    save_basket_tokens(env, escrow_id, &basket)
}

/// Drops any pending admin delivery proposal (`propose_record_delivery`).
/// A proposal can only exist while the escrow is `Shipped` with no recorded
/// delivery, so every transition out of `Shipped` other than
/// `record_delivery` (which consumes it) must call this, or the entry is
/// orphaned in persistent storage. A no-op when no proposal exists.
pub(crate) fn clear_delivery_proposal(env: &Env, escrow_id: u64) {
    let key = DataKey::DeliveryProposal(escrow_id);
    if env.storage().persistent().has(&key) {
        env.storage().persistent().remove(&key);
        crate::events::emit_delivery_proposal_cancelled(env, escrow_id);
    }
}

/// Tops up the TTL of every persistent entry owned by `escrow_id`, and of the
/// contract instance, to the full configured extension without reading or
/// writing any value. Backs the permissionless `extend_escrow_ttl` entry point.
///
/// The opportunistic extensions on reads and writes only fire once an entry's
/// TTL drops below `ext / TTL_THRESHOLD_DIVISOR`; here the caller is
/// explicitly paying rent to keep a dormant escrow alive, so every entry is
/// extended to `ext` regardless. Entries the escrow never created (e.g.
/// `Dispute` on an undisputed escrow) are skipped. Entries that have already
/// been archived cannot be revived this way and need a `RestoreFootprint`
/// operation first.
pub(crate) fn extend_escrow_ttl(env: &Env, escrow_id: u64) -> Result<(), ContractError> {
    let persistent = env.storage().persistent();
    let escrow_key = DataKey::Escrow(escrow_id);
    if !persistent.has(&escrow_key) {
        return Err(ContractError::EscrowNotFound);
    }

    let ext = get_ttl_extension(env);
    persistent.extend_ttl(&escrow_key, ext, ext);
    for key in [
        DataKey::EscrowStateHistory(escrow_id),
        DataKey::Dispute(escrow_id),
        DataKey::Messages(escrow_id),
        DataKey::PendingExpiry(escrow_id),
        DataKey::ResolverVotes(escrow_id),
        DataKey::BasketTokens(escrow_id),
        DataKey::BasketTokensV2(escrow_id),
        DataKey::DeliveryProposal(escrow_id),
        DataKey::EvidenceLog(escrow_id),
        DataKey::EvidenceCount(escrow_id),
    ] {
        if persistent.has(&key) {
            persistent.extend_ttl(&key, ext, ext);
        }
    }

    // Evidence submitted in appeal rounds `>= 1` lives under one
    // `EvidenceLogRound` key per round; extend each round that exists (issue
    // #1417). `appeal_count` bounds the loop (`<= MAX_MAX_APPEALS`).
    if let Ok(dispute) = load_dispute(env, escrow_id) {
        for round in 1..=dispute.appeal_count {
            let key = DataKey::EvidenceLogRound(escrow_id, round);
            if persistent.has(&key) {
                persistent.extend_ttl(&key, ext, ext);
            }
        }
    }

    // Paged messages are stored one key per entry, so extend the count and each
    // message key individually — otherwise a dormant escrow's thread would be
    // the one part of its storage allowed to expire.
    let count_key = DataKey::MessageCount(escrow_id);
    if persistent.has(&count_key) {
        persistent.extend_ttl(&count_key, ext, ext);
    }
    let count: u32 = persistent.get(&count_key).unwrap_or(0);
    let mut index = 0;
    while index < count {
        let key = DataKey::Message(escrow_id, index);
        if persistent.has(&key) {
            persistent.extend_ttl(&key, ext, ext);
        }
        index += 1;
    }

    // The escrow is unusable if the instance (config, fee collector, and the
    // contract code it pins) is archived, so keep that alive too.
    env.storage().instance().extend_ttl(ext, ext);
    Ok(())
}

pub(crate) use crate::helpers::payout::payout;

/// Transfers `amount` of `token_addr` from `from` to `to`.
///
/// This is the only place in the contract that constructs a `token::Client`
/// and calls `transfer` — every escrow funding, refund, payout, and fee
/// transfer routes through this one call site, so there is exactly one spot
/// to audit for the actual cross-contract token transfer, and no call site
/// can drift from the others' argument order or shape.
///
/// This is a thin, direction-agnostic wrapper: unlike [`payout`], it does not
/// skip non-positive amounts or fix `from`/`to` to the contract's own
/// address, since it also serves the "collect from caller" direction used by
/// `fund_escrow`/`fund_basket_escrow`. Callers paying *out* of the contract
/// should prefer [`payout`], which wraps this with that zero-skip behavior.
pub(crate) fn transfer_helper(
    env: &Env,
    token_addr: &Address,
    from: &Address,
    to: &Address,
    amount: i128,
) {
    token::Client::new(env, token_addr).transfer(from, to, &amount);
}

/// Distributes the specified `amount` among the `payees` proportionally based on their BPS shares.
///
/// **Rounding Strategy Documented:**
/// To ensure the exact `amount` is fully distributed without leaving dust in the contract,
/// the function calculates the truncated (floor) amount for payees 1 through N, subtracting
/// each from a `remaining` accumulator. The primary payee (index 0) receives the entire
/// `remaining` balance. Because integer division truncates, this strategy intentionally
/// accumulates all rounding dust and awards it to the primary payee. While this silently
/// favors the first payee by up to `N-1` stroops, it guarantees exactly 100% of the funds
/// are distributed and avoids complex sub-stroop accounting.
pub(crate) fn distribute_to_payees(
    env: &Env,
    token_addr: &Address,
    payees: &BoundedPayees,
    amount: i128,
    escrow_id: Option<u64>,
) -> Result<soroban_sdk::Vec<i128>, ContractError> {
    if amount < 0 {
        return Err(ContractError::InvalidAmount);
    }

    // ROUNDING / TRUNCATION PROOF — read before "fixing" anything here.
    //
    // Notation: A = `amount` (>= 0), b_i = `payees[i].bps`, N = payees.len(),
    // with the creation-time invariant sum(b_i for i in 0..N) == 10_000.
    //
    // For every non-primary payee (i >= 1) we pay the floor of its exact share:
    //
    //     p_i = floor(A * b_i / 10_000)
    //
    // Write A * b_i = 10_000 * p_i + r_i with 0 <= r_i < 10_000, so each p_i
    // under-pays its exact share by r_i / 10_000, i.e. by strictly less than
    // one stroop. (A and b_i are non-negative, so `/` truncating toward zero
    // is the same as floor here.)
    //
    // The primary payee then receives everything that is left:
    //
    //     p_0 = A - sum(p_i for i in 1..N)
    //
    // 1. Exact sum: sum(p_i for i in 0..N) == A *by construction* — p_0 is
    //    defined as the complement. No dust stays in the contract and nothing
    //    is over-paid, regardless of the bps values.
    // 2. Non-negative: sum(p_i, i>=1) <= sum(A * b_i / 10_000, i>=1)
    //    = A * (10_000 - b_0) / 10_000 <= A, so p_0 >= 0 and `remaining`
    //    never goes negative.
    // 3. Bounded bias: p_0 - A * b_0 / 10_000 = sum(r_i / 10_000, i>=1)
    //    < N - 1, so the primary payee gains less than one stroop per
    //    non-primary payee, and never less than its own exact share.
    //
    // Invariants future edits MUST preserve:
    // - Do NOT compute p_0 as `A * b_0 / 10_000` too. Flooring every share
    //   independently leaves up to N-1 stroops stranded in the contract and
    //   breaks the exact-sum invariant that settlement/tests rely on.
    // - Do NOT switch to round-half-up / ceiling for i >= 1. Rounding up can
    //   make sum(p_i, i>=1) exceed A - floor(A * b_0 / 10_000), shorting the
    //   primary payee below its own share, and in edge cases could exceed A.
    // - Multiply before dividing. `A / 10_000 * b_i` truncates A first and
    //   loses up to 9_999 * b_i / 10_000 stroops per payee.
    // - Keep `checked_*` arithmetic: A * b_i can overflow i128 for extreme
    //   amounts, and that must surface as `ArithmeticError`, not wrap.
    let mut remaining = amount;
    let mut shares = soroban_sdk::Vec::new(env);
    for _ in 0..payees.inner.len() {
        shares.push_back(0_i128);
    }

    // Pay payees 1..N their floored share (p_i above), tracking what's left.
    for i in 1..payees.inner.len() {
        let payee = payees
            .inner
            .get(i)
            .ok_or(ContractError::PayeeIndexOutOfBounds)?;
        let payee_amount = crate::helpers::payout::floored_payee_share(amount, payee.bps)?;
        shares.set(i, payee_amount);

        if payee_amount == 0 {
            if let Some(escrow_id) = escrow_id {
                crate::events::emit_payee_share_skipped(
                    env,
                    escrow_id,
                    payee.address.clone(),
                    payee.bps,
                    amount,
                );
            }
            continue;
        }

        // By point 2 above this never underflows below zero; checked_sub is a
        // belt-and-braces guard against a violated bps-sum invariant.
        remaining = remaining
            .checked_sub(payee_amount)
            .ok_or(ContractError::ArithmeticError)?;
    }

    // p_0 = A - sum(p_i, i>=1): the primary payee's exact share plus all the
    // truncation dust (< N-1 stroops). This line is what makes the payout sum
    // to exactly `amount`.
    let _first_payee = payees
        .inner
        .get(0)
        .ok_or(ContractError::PayeeIndexOutOfBounds)?;
    shares.set(0, remaining);
    for i in 0..shares.len() {
        let share = shares.get(i).ok_or(ContractError::PayeeIndexOutOfBounds)?;
        if share > 0 {
            let recipient = payees
                .inner
                .get(i)
                .ok_or(ContractError::PayeeIndexOutOfBounds)?;
            crate::helpers::payout::payout(env, token_addr, &recipient.address, share);
        }
    }

    Ok(shares)
}

/// Restores provisional dispute fees back onto the escrow principal.
///
/// The fees were deducted and paid out when a resolution moved the escrow to
/// `PendingFinalization`. Call this only when leaving that state by appeal,
/// sanction, or cancellation, before returning or re-adjudicating the escrow.
pub(crate) fn restore_provisional_dispute_fees(
    escrow: &mut EscrowData,
    dispute: &mut DisputeData,
) -> Result<i128, ContractError> {
    escrow.amount = escrow
        .amount
        .checked_add(dispute.arbitration_fee)
        .ok_or(ContractError::ArithmeticError)?;
    escrow.amount = escrow
        .amount
        .checked_add(dispute.resolver_fee)
        .ok_or(ContractError::ArithmeticError)?;

    let restored = escrow.amount;
    Ok(restored)
}

/// Returns `true` when a stored basket entry must be moved value-for-value:
/// it is not the escrow's primary token and it carries a positive amount.
///
/// `fund_escrow` (buyer → contract) and `payout_basket_tokens` (contract →
/// recipient) are the two legs of a basket escrow and MUST apply the same
/// skip rule. If they disagreed, a duplicated primary entry could be funded
/// twice and paid out twice. Sharing this one predicate makes the two loops
/// structurally identical instead of relying on two hand-copied comparisons
/// (Issue #1053).
pub(crate) fn is_transferable_basket_entry(entry: &TokenEntry, primary_token: &Address) -> bool {
    &entry.token != primary_token && entry.amount > 0
}

/// Transfer all non-primary basket tokens to a recipient after the primary
/// token has been paid out by the calling function.
///
/// # Index-0 Invariant (Issue #708)
///
/// `save_basket_tokens` always stores the primary token (the one recorded in
/// `EscrowData.token`) at index 0, mirroring the order passed to
/// `create_basket_escrow`.  Rather than relying on that positional assumption
/// this function skips any entry whose token address matches `EscrowData.token`
/// by value, so the primary token is never double-paid regardless of the order
/// the basket was originally saved.  This makes the function safe even if the
/// token list is ever persisted in a different order.
///
/// # Fees (Issue #1219)
///
/// `fee_bps` selects the fee treatment:
/// - `Some(fee_bps)` — a release/settlement path. Each secondary token has the
///   protocol fee (`fee_bps`) and, when a treasury is configured, the platform
///   fee (global `platform_fee_bps`) deducted before the remainder is paid to
///   `recipient`; protocol fees accumulate for claim and platform fees go to
///   the treasury.
/// - `None` — a refund path (`cancel_escrow`, `mutual_cancel`,
///   `emergency_drain`, `reclaim_expired`, …). Every basket token is returned
///   to the buyer in full, with no fee deduction.
pub(crate) fn payout_basket_tokens(
    env: &Env,
    escrow_id: u64,
    recipient: &Address,
    fee_bps: Option<u32>,
) -> Result<(), ContractError> {
    let escrow = load_escrow(env, escrow_id)?;
    let primary_token = &escrow.token;
    let basket_tokens = load_basket_tokens(env, escrow_id)?;

    // Resolve fee settings once; protocol fees are accumulated, while platform
    // fees are paid directly to the configured treasury.
    let fee_context = if let Some(fee_bps) = fee_bps {
        let config = crate::storage::read_global_config(env);
        Some((
            fee_bps,
            escrow.platform_fee_bps,
            config.fee_collector,
            config.treasury,
        ))
    } else {
        None
    };

    for i in 0..basket_tokens.len() {
        let entry = basket_tokens
            .get(i)
            .ok_or(ContractError::BasketIndexOutOfBounds)?;
        // Skip the primary token — it is always paid out by the calling
        // function. Shared with `fund_escrow` so both legs skip the same
        // entries (Issue #1053).
        if !is_transferable_basket_entry(&entry, primary_token) {
            continue;
        }
        let (net_amount, fee) =
            if let Some((fee_bps, platform_fee_bps, fee_collector, treasury)) = &fee_context {
                crate::helpers::payout::transfer_basket_with_fees(
                    env,
                    escrow_id,
                    &entry.token,
                    recipient,
                    entry.amount,
                    *fee_bps,
                    *platform_fee_bps,
                    fee_collector.as_ref(),
                    treasury.as_ref(),
                )?
            } else {
                crate::helpers::payout::payout(env, &entry.token, recipient, entry.amount);
                (entry.amount, 0)
            };
        crate::events::emit_basket_token_payout(
            env,
            escrow_id,
            entry.token.clone(),
            recipient.clone(),
            net_amount,
            fee,
        );
        crate::events::emit_basket_token_settled(
            env,
            escrow_id,
            entry.token,
            recipient.clone(),
            net_amount,
        );
    }
    Ok(())
}

/// Pays out every non-primary basket token for a `Split(split_bps)` dispute
/// resolution: fees are deducted per entry (as in [`payout_basket_tokens`]) and
/// the net of each entry is divided between `payee` and `buyer`.
pub(crate) fn payout_basket_tokens_split(
    env: &Env,
    escrow_id: u64,
    payee: &Address,
    buyer: &Address,
    split_bps: u32,
    fee_bps: u32,
) -> Result<(), ContractError> {
    let escrow = load_escrow(env, escrow_id)?;
    let primary_token = &escrow.token;
    let basket_tokens = load_basket_tokens(env, escrow_id)?;

    let config = crate::storage::read_global_config(env);

    for i in 0..basket_tokens.len() {
        let entry = basket_tokens
            .get(i)
            .ok_or(ContractError::BasketIndexOutOfBounds)?;
        if !is_transferable_basket_entry(&entry, primary_token) {
            continue;
        }
        let protocol_fee = crate::helpers::payout::calculate_fee(entry.amount, fee_bps)?;
        let fee_collector = if protocol_fee > 0 {
            Some(crate::storage::require_fee_collector(env)?)
        } else {
            None
        };
        let (payee_net, buyer_net) = crate::helpers::payout::transfer_basket_split_with_fees(
            env,
            escrow_id,
            &entry.token,
            payee,
            buyer,
            entry.amount,
            split_bps,
            fee_bps,
            escrow.platform_fee_bps,
            fee_collector.as_ref(),
            config.treasury.as_ref(),
        )?;
        for (recipient, amount) in [(payee, payee_net), (buyer, buyer_net)] {
            if amount > 0 {
                crate::events::emit_basket_token_settled(
                    env,
                    escrow_id,
                    entry.token.clone(),
                    recipient.clone(),
                    amount,
                );
            }
        }
    }
    Ok(())
}

/// Distributes every non-primary basket token across `payees` in proportion to
/// their basis points.
///
/// This is the multi-payee counterpart to [`payout_basket_tokens`]: instead of
/// sending 100% of each secondary token to one address, it reuses
/// [`distribute_to_payees`] so every payee receives its configured share and
/// any rounding dust is awarded to the primary payee. Used by the release
/// paths (`confirm_delivery`, `auto_release`, `co_signed_release`, and a
/// `Release` dispute resolution); refund paths keep the single-recipient
/// behaviour.
// shortcut: no release path calls this yet (they still use
// payout_basket_tokens); add the call sites when multi-payee basket payouts
// land. Kept rather than deleted because upstream added it for that migration.
pub(crate) fn distribute_basket_tokens(
    env: &Env,
    escrow_id: u64,
    payees: &BoundedPayees,
    fee_bps: u32,
) -> Result<(), ContractError> {
    let escrow = load_escrow(env, escrow_id)?;
    let primary_token = &escrow.token;
    let basket_tokens = load_basket_tokens(env, escrow_id)?;

    let config = crate::storage::read_global_config(env);

    for i in 0..basket_tokens.len() {
        let entry = basket_tokens
            .get(i)
            .ok_or(ContractError::BasketIndexOutOfBounds)?;
        if !is_transferable_basket_entry(&entry, primary_token) {
            continue;
        }
        let protocol_fee = crate::helpers::payout::calculate_fee(entry.amount, fee_bps)?;
        if protocol_fee > 0 {
            crate::storage::require_fee_collector(env)?;
            crate::storage::add_accumulated_fee(env, &entry.token, protocol_fee)?;
        }
        let platform_fee = match config.treasury.as_ref() {
            Some(_) => {
                crate::helpers::payout::calculate_fee(entry.amount, escrow.platform_fee_bps)?
            }
            None => 0,
        };
        let net_amount = entry
            .amount
            .checked_sub(protocol_fee)
            .ok_or(ContractError::AmountCalculationOverflow)?
            .checked_sub(platform_fee)
            .ok_or(ContractError::AmountCalculationOverflow)?;
        let mut remaining = net_amount;
        for payee_index in 1..payees.inner.len() {
            let payee = payees
                .inner
                .get(payee_index)
                .ok_or(ContractError::PayeeIndexOutOfBounds)?;
            let payee_amount = crate::helpers::payout::floored_payee_share(net_amount, payee.bps)?;
            if payee_amount > 0 {
                crate::helpers::payout::payout(env, &entry.token, &payee.address, payee_amount);
                crate::events::emit_basket_token_payout(
                    env,
                    escrow_id,
                    entry.token.clone(),
                    payee.address.clone(),
                    payee_amount,
                    protocol_fee,
                );
                remaining = remaining
                    .checked_sub(payee_amount)
                    .ok_or(ContractError::ArithmeticError)?;
            }
            crate::events::emit_basket_token_settled(
                env,
                escrow_id,
                entry.token.clone(),
                payee.address,
                payee_amount,
            );
        }
        let first_payee = payees
            .inner
            .get(0)
            .ok_or(ContractError::PayeeIndexOutOfBounds)?;
        if remaining > 0 {
            crate::helpers::payout::payout(env, &entry.token, &first_payee.address, remaining);
            crate::events::emit_basket_token_payout(
                env,
                escrow_id,
                entry.token.clone(),
                first_payee.address.clone(),
                remaining,
                protocol_fee,
            );
        }
        if let Some(treasury_addr) = config.treasury.as_ref() {
            crate::helpers::payout::payout_platform_fee(
                env,
                escrow_id,
                &entry.token,
                treasury_addr,
                platform_fee,
            );
        }
    }
    Ok(())
}

/// Splits secondary basket tokens: the seller share goes proportionally to
/// payees and the buyer remainder goes directly to the buyer.
pub(crate) fn distribute_split_basket_tokens(
    env: &Env,
    escrow_id: u64,
    payees: &BoundedPayees,
    buyer: &Address,
    seller_bps: u32,
    fee_bps: u32,
) -> Result<(), ContractError> {
    if seller_bps > BASIS_POINTS {
        return Err(ContractError::InvalidAmount);
    }
    let escrow = load_escrow(env, escrow_id)?;
    if payees.inner.len() == 1 {
        let payee = payees
            .inner
            .get(0)
            .ok_or(ContractError::PayeeIndexOutOfBounds)?;
        return payout_basket_tokens_split(
            env,
            escrow_id,
            &payee.address,
            buyer,
            seller_bps,
            escrow.fee_bps,
        );
    }
    let basket_tokens = load_basket_tokens(env, escrow_id)?;
    let config = crate::storage::read_global_config(env);
    for i in 0..basket_tokens.len() {
        let entry = basket_tokens
            .get(i)
            .ok_or(ContractError::BasketIndexOutOfBounds)?;
        if !is_transferable_basket_entry(&entry, &escrow.token) {
            continue;
        }
        let protocol_fee = crate::helpers::payout::calculate_fee(entry.amount, fee_bps)?;
        let platform_fee = match config.treasury.as_ref() {
            Some(_) => {
                crate::helpers::payout::calculate_fee(entry.amount, escrow.platform_fee_bps)?
            }
            None => 0,
        };
        if protocol_fee > 0 {
            crate::storage::require_fee_collector(env)?;
            crate::storage::add_accumulated_fee(env, &entry.token, protocol_fee)?;
        }
        let seller_amount = entry
            .amount
            .checked_mul(i128::from(seller_bps))
            .ok_or(ContractError::ArithmeticError)?
            .checked_div(i128::from(BASIS_POINTS))
            .ok_or(ContractError::ArithmeticError)?;
        let buyer_amount = entry
            .amount
            .checked_sub(seller_amount)
            .ok_or(ContractError::ArithmeticError)?;
        let total_fee = protocol_fee
            .checked_add(platform_fee)
            .ok_or(ContractError::AmountCalculationOverflow)?;
        let seller_fee = total_fee.min(seller_amount);
        let buyer_fee = total_fee
            .checked_sub(seller_fee)
            .ok_or(ContractError::AmountCalculationOverflow)?;
        let seller_net = seller_amount
            .checked_sub(seller_fee)
            .ok_or(ContractError::AmountCalculationOverflow)?;
        let buyer_net = buyer_amount
            .checked_sub(buyer_fee)
            .ok_or(ContractError::AmountCalculationOverflow)?;
        distribute_to_payees(env, &entry.token, payees, seller_net, Some(escrow_id))?;
        payout(env, &entry.token, buyer, buyer_net);
        if let Some(treasury_addr) = config.treasury.as_ref() {
            crate::helpers::payout::payout_platform_fee(
                env,
                escrow_id,
                &entry.token,
                treasury_addr,
                platform_fee,
            );
        }
        let mut remaining_seller = seller_net;
        for index in 1..payees.inner.len() {
            let payee = payees
                .inner
                .get(index)
                .ok_or(ContractError::PayeeIndexOutOfBounds)?;
            let share = crate::helpers::payout::floored_payee_share(seller_net, payee.bps)?;
            remaining_seller = remaining_seller
                .checked_sub(share)
                .ok_or(ContractError::ArithmeticError)?;
            crate::events::emit_basket_token_settled(
                env,
                escrow_id,
                entry.token.clone(),
                payee.address,
                share,
            );
        }
        if let Some(first_payee) = payees.inner.get(0) {
            crate::events::emit_basket_token_settled(
                env,
                escrow_id,
                entry.token.clone(),
                first_payee.address,
                remaining_seller,
            );
        }
        crate::events::emit_basket_token_settled(
            env,
            escrow_id,
            entry.token.clone(),
            buyer.clone(),
            buyer_net,
        );
    }
    Ok(())
}

/// State and timing gate for [`Escrow::auto_release`](crate::Escrow::auto_release).
///
/// `auto_release` is permissionless — anyone may call it — so the safety of the
/// flow rests entirely on these checks. They live here, separate from the
/// payout, so the release-eligibility rules are in one place and can be
/// reasoned about (and tested) on their own.
///
/// Returns `Ok(())` only when every condition holds:
/// - the escrow is `Funded` or `Shipped` (`InvalidState` otherwise);
/// - no dispute has been raised (`InvalidState`);
/// - the applicable no-dispute window has fully elapsed:
///   - delivery recorded: `now >= delivered_at + DELIVERY_RELEASE_WINDOW`,
///     else `ShippingWindowNotElapsed`;
///   - `Shipped` but no recorded delivery: `DeliveryNotRecorded` (delivery must
///     be recorded first);
///   - otherwise the buyer's dispute window must have opened
///     (`DeliveryBeforeDisputeWindow`) and the shipping window measured from
///     `shipped_at` — or `funded_at` if the escrow was never shipped — must
///     have elapsed (`ShippingWindowNotElapsed`).
pub(crate) fn ensure_auto_release_eligible(
    env: &Env,
    escrow: &EscrowData,
    escrow_id: u64,
) -> Result<(), ContractError> {
    if escrow.state != EscrowState::Funded && escrow.state != EscrowState::Shipped {
        return Err(terminal_state_error(
            &escrow.state,
            ContractError::InvalidState,
        ));
    }

    if load_dispute(env, escrow_id).is_ok() {
        return Err(ContractError::InvalidState);
    }

    let now = env.ledger().timestamp();

    if let Some(delivered_at) = escrow.delivered_at {
        let eligible_at = delivered_at
            .checked_add(DELIVERY_RELEASE_WINDOW)
            .ok_or(ContractError::ArithmeticOverflow)?;
        if now < eligible_at {
            return Err(ContractError::ShippingWindowNotElapsed);
        }
    } else if escrow.state == EscrowState::Shipped {
        return Err(ContractError::DeliveryNotRecorded);
    } else {
        if now < (escrow.packed_timestamps & 0xFFFF_FFFF) {
            return Err(ContractError::DeliveryBeforeDisputeWindow);
        }
        let funded_at = escrow.packed_timestamps >> 32;
        let shipped_or_funded_at = if escrow.shipped_at > 0 {
            escrow.shipped_at
        } else {
            funded_at
        };
        let window_elapsed_at = shipped_or_funded_at
            .checked_add(escrow.shipping_window)
            .ok_or(ContractError::ArithmeticError)?;
        if now < window_elapsed_at {
            return Err(ContractError::ShippingWindowNotElapsed);
        }
    }

    Ok(())
}

/// Shared settlement path for payee releases: confirm delivery, auto release,
/// and co-signed release.
///
/// Takes protocol and snapshotted platform fees off the gross primary amount,
/// accumulates the protocol fee for pull withdrawal, splits the remainder across
/// `escrow.payees`, distributes secondary basket proceeds across those payees
/// after the same fee treatment, then closes the escrow.
///
/// `fee_bps` is passed in rather than read here because the callers source it
/// differently — `auto_release` uses the current global protocol fee,
/// `confirm_delivery` uses the rate snapshotted on the escrow — and that
/// difference is preserved deliberately.
///
/// Returns `(prev_state, first_payee)` so the caller can emit its own
/// completion event.
pub(crate) fn settle_escrow_to_payees(
    env: &Env,
    escrow: &mut EscrowData,
    escrow_id: u64,
    fee_bps: u32,
) -> Result<(EscrowState, Address, u32), ContractError> {
    let first_payee_addr = escrow
        .payees
        .inner
        .get(0)
        .ok_or(ContractError::PayeeIndexOutOfBounds)?
        .address
        .clone();

    let prev_state = escrow.state.clone();
    escrow.state = EscrowState::Completed;
    let transition_index = save_escrow(env, escrow_id, escrow, Some(&prev_state))
        .ok_or(ContractError::InvalidStateTransition)?;
    record_escrow_completed(env, escrow_id)?;
    // A delivery proposal can only exist while the escrow is Shipped, so every
    // completion transition must drop it or the entry is orphaned in storage.
    clear_delivery_proposal(env, escrow_id);

    let (protocol_fee, _) = crate::helpers::payout::calculate_protocol_fee(escrow.amount, fee_bps)?;
    let treasury = crate::storage::get_treasury_address(env);
    let platform_fee = if treasury.is_some() {
        crate::helpers::payout::calculate_fee(escrow.amount, escrow.platform_fee_bps)?
    } else {
        0
    };
    let total_fees = protocol_fee
        .checked_add(platform_fee)
        .ok_or(ContractError::FeeCalculationOverflow)?;
    if total_fees > escrow.amount {
        return Err(ContractError::InsufficientBalance);
    }
    let net_amount = escrow
        .amount
        .checked_sub(total_fees)
        .ok_or(ContractError::InsufficientBalance)?;

    // ── INTERACTIONS (external token transfers) ──
    //
    // The `Completed` transition, the lifecycle counters, and the delivery
    // proposal cleanup are all persisted above, so a malicious or re-entrant
    // token invoked mid-transfer cannot observe an escrow that is still
    // `Funded`/`Shipped` while its funds are already moving. A re-entrant call
    // into `cancel_escrow`, `raise_dispute`, or `auto_release` therefore sees a
    // terminal `Completed` escrow and is rejected.
    if protocol_fee > 0 {
        crate::storage::require_fee_collector(env)?;
        crate::storage::add_accumulated_fee(env, &escrow.token, protocol_fee)?;
    }
    if let Some(treasury_addr) = treasury.as_ref() {
        crate::helpers::payout::payout_platform_fee(
            env,
            escrow_id,
            &escrow.token,
            treasury_addr,
            platform_fee,
        );
    }
    distribute_to_payees(
        env,
        &escrow.token,
        &escrow.payees,
        net_amount,
        Some(escrow_id),
    )?;
    distribute_basket_tokens(env, escrow_id, &escrow.payees, fee_bps)?;

    Ok((prev_state, first_payee_addr, transition_index))
}

/// Check if an escrow has an active `PendingExpiry` scheduled (Issue #811).
/// This function only checks expiry for escrows still in Pending state; the
/// `PendingExpiry` key is semantically bound to Pending lifetime. Callers must
/// ensure they remove `DataKey::PendingExpiry` when transitioning away from Pending
/// (`fund_escrow`, `fund_basket_escrow`, `reclaim_expired`, `cancel_escrow`,
/// `auto_cancel_pending`). Without removal,
/// this check will incorrectly reject valid operations on funded escrows.
pub(crate) fn ensure_not_expired(env: &Env, escrow_id: u64) -> Result<(), ContractError> {
    let escrow = load_escrow(env, escrow_id)?;
    ensure_loaded_not_expired(env, escrow_id, &escrow)
}

/// [`ensure_not_expired`] for a caller that already holds the loaded escrow,
/// avoiding a second `load_escrow` storage read.
fn ensure_loaded_not_expired(
    env: &Env,
    escrow_id: u64,
    escrow: &EscrowData,
) -> Result<(), ContractError> {
    // Check custom expiration stored in Escrow
    if let Some(expires_at) = escrow.expires_at {
        if env.ledger().timestamp() >= expires_at {
            return Err(ContractError::EscrowExpired);
        }
    }

    ensure_pending_expiry_not_elapsed(env, escrow_id)
}

/// Check a persisted expiry schedule, including legacy records where the
/// schedule remains after funding.
pub(crate) fn ensure_pending_expiry_not_elapsed(
    env: &Env,
    escrow_id: u64,
) -> Result<(), ContractError> {
    if let Some(schedule) = env
        .storage()
        .persistent()
        .get::<DataKey, crate::ExpirySchedule>(&DataKey::PendingExpiry(escrow_id))
    {
        if env.ledger().timestamp() >= schedule.expires_at {
            return Err(ContractError::EscrowExpired);
        }
    }
    Ok(())
}

/// Return the canonical deadline for an unfunded escrow's blanket expiry.
///
/// Keeping this arithmetic in one helper ensures funding and permissionless
/// auto-cancellation use the same overflow behavior and window definition.
pub(crate) fn pending_expiry_deadline(created_at: u64) -> Result<u64, ContractError> {
    created_at
        .checked_add(crate::PENDING_EXPIRY_WINDOW)
        .ok_or(ContractError::ArithmeticOverflow)
}

/// Persist an explicit pending-expiry schedule and keep it alive for the
/// configured contract TTL. Creation paths call this after saving the escrow.
pub(crate) fn save_pending_expiry(env: &Env, escrow_id: u64, expires_at: u64, grace_period: u64) {
    let schedule = crate::ExpirySchedule {
        expires_at,
        grace_period,
    };
    let key = DataKey::PendingExpiry(escrow_id);
    let ext = get_ttl_extension(env);
    env.storage().persistent().set(&key, &schedule);
    env.storage()
        .persistent()
        .extend_ttl(&key, ext / TTL_THRESHOLD_DIVISOR, ext);
}

/// Check that a pending escrow has not expired before funding.
/// Covers custom expiration (`escrow.expires_at`), explicit `PendingExpiry` schedule
/// (via [`ensure_not_expired`]), and the blanket `PENDING_EXPIRY_WINDOW` after creation.
/// Shared by `fund_escrow` and `fund_basket_escrow` (Issues #1096, #1169, #1170).
pub(crate) fn ensure_funding_not_expired(env: &Env, escrow_id: u64) -> Result<(), ContractError> {
    let escrow = load_escrow(env, escrow_id)?;
    ensure_escrow_funding_not_expired(env, escrow_id, &escrow)
}

/// [`ensure_funding_not_expired`] for a caller that already loaded the escrow
/// (e.g. `fund_basket_escrow`), so the guard performs no extra `load_escrow`.
/// Performs the complete check (custom `expires_at`, `PendingExpiry` schedule
/// and blanket `PENDING_EXPIRY_WINDOW`) exactly once.
pub(crate) fn ensure_escrow_funding_not_expired(
    env: &Env,
    escrow_id: u64,
    escrow: &EscrowData,
) -> Result<(), ContractError> {
    ensure_loaded_not_expired(env, escrow_id, escrow)?;

    let now = env.ledger().timestamp();
    let created_at = escrow_created_at(env, escrow_id);
    let blanket_deadline = pending_expiry_deadline(created_at)?;
    if now > blanket_deadline {
        return Err(ContractError::EscrowExpired);
    }
    Ok(())
}

/// Counter kind discriminants used by [`increment_sharded_counter`] and
/// [`read_sharded_counter_total`]. Keep stable: they are persisted in storage.
pub(crate) const COUNTER_KIND_CREATED: u32 = 0;
pub(crate) const COUNTER_KIND_COMPLETED: u32 = 1;
/// Counts **unique escrows** that have ever been disputed, not dispute
/// proceedings. It is incremented exactly once per escrow, by `raise_dispute`
/// (which only accepts an escrow that is not yet disputed). `appeal_dispute`
/// moves an escrow `PendingFinalization -> Disputed` again but deliberately
/// does **not** touch this counter, so `ContractStats::total_disputed` is never
/// inflated by appeal cycles. Appeal volume is tracked separately by
/// [`COUNTER_KIND_APPEALS`].
pub(crate) const COUNTER_KIND_DISPUTED: u32 = 2;
pub(crate) const COUNTER_KIND_REFUNDED: u32 = 3;
/// Counts appeal cycles across the contract: incremented once for every
/// successful `appeal_dispute`. Monotonically increasing; an escrow appealed
/// `n` times contributes `n`. Complements [`COUNTER_KIND_DISPUTED`] (unique
/// disputed escrows). New counter, so it has no legacy singleton key.
pub(crate) const COUNTER_KIND_APPEALS: u32 = 4;

/// Records a *completion* of `escrow_id`.
///
/// Every path that transitions an escrow to `Completed` — the shared
/// [`settle_escrow_to_payees`] helper used by `confirm_delivery` and
/// `auto_release`, `co_signed_release`, and a `finalize_dispute` Release — must
/// go through this single helper so `TotalCompleted` advances by exactly one
/// per completed escrow.
///
/// The legacy singleton key (`DataKey::TotalCompleted`) is deliberately **not**
/// written here. [`read_counter_total`] still sums it as pre-sharding history,
/// so writing it alongside the shard would double-count every completion (one
/// from the legacy value, one from the shard) and make the counters disagree
/// depending on which path completed the escrow.
pub(crate) fn record_escrow_completed(env: &Env, escrow_id: u64) -> Result<(), ContractError> {
    increment_sharded_counter(env, COUNTER_KIND_COMPLETED, escrow_id)
}

/// Records a *refund* of `escrow_id`.
///
/// Single helper for the same reason as [`record_escrow_completed`]: every
/// refund path — `cancel_escrow`, `finalize_dispute` Refund,
/// `cancel_pending_finalization`, `recovery_withdraw`, and `emergency_drain` —
/// advances the sharded `TotalRefunded` counter by exactly one, with no legacy
/// dual-write. `emergency_drain` calling this exactly once per drain is what
/// keeps `get_stats().total_refunded` consistent with the number of drains.
pub(crate) fn record_escrow_refunded(env: &Env, escrow_id: u64) -> Result<(), ContractError> {
    increment_sharded_counter(env, COUNTER_KIND_REFUNDED, escrow_id)
}

/// Increments lifecycle counter `kind` in one of `crate::COUNTER_SHARDS`
/// persistent-storage buckets, chosen from `seed` (the escrow id). Spreading
/// writers across distinct keys avoids the serialization a single global
/// instance-storage counter imposes on every escrow transition.
pub(crate) fn increment_sharded_counter(
    env: &Env,
    kind: u32,
    seed: u64,
) -> Result<(), ContractError> {
    // The remainder is < COUNTER_SHARDS (a u32), so the conversion never fails.
    let bucket = u32::try_from(seed % u64::from(crate::COUNTER_SHARDS)).unwrap_or(0);
    let key = DataKey::ShardedCounter(kind, bucket);
    let current: u64 = env.storage().persistent().get(&key).unwrap_or(0);
    let next = current
        .checked_add(1)
        .ok_or(ContractError::ArithmeticError)?;
    env.storage().persistent().set(&key, &next);
    let ext = get_ttl_extension(env);
    env.storage()
        .persistent()
        .extend_ttl(&key, ext / TTL_THRESHOLD_DIVISOR, ext);
    Ok(())
}

/// Sums every shard of lifecycle counter `kind`. Read-only: does not extend
/// TTL, since these are analytics counters rather than escrow-critical state.
pub(crate) fn read_sharded_counter_total(env: &Env, kind: u32) -> u64 {
    let mut total: u64 = 0;
    for bucket in 0..crate::COUNTER_SHARDS {
        let key = DataKey::ShardedCounter(kind, bucket);
        let value: u64 = env.storage().persistent().get(&key).unwrap_or(0);
        total = total.saturating_add(value);
    }
    total
}

/// Total for a lifecycle counter: the legacy singleton value (written by
/// deployments before sharding) plus the sum of its shards, so pre-existing
/// statistics are preserved across the upgrade.
pub(crate) fn read_counter_total(env: &Env, kind: u32, legacy_key: &DataKey) -> u64 {
    let legacy: u64 = env.storage().instance().get(legacy_key).unwrap_or(0);
    legacy.saturating_add(read_sharded_counter_total(env, kind))
}

#[cfg(any(test, feature = "testutils"))]
pub(crate) fn assert_contract_invariants(env: &Env) {
    let created = read_counter_total(env, COUNTER_KIND_CREATED, &DataKey::TotalCreated);
    let completed = read_counter_total(env, COUNTER_KIND_COMPLETED, &DataKey::TotalCompleted);
    let refunded = read_counter_total(env, COUNTER_KIND_REFUNDED, &DataKey::TotalRefunded);
    let disputed = read_counter_total(env, COUNTER_KIND_DISPUTED, &DataKey::TotalDisputed);

    let escrow_counter: u64 = env
        .storage()
        .instance()
        .get(&DataKey::EscrowCounter)
        .unwrap_or(1);
    assert_eq!(
        created,
        escrow_counter.saturating_sub(1),
        "TotalCreated must equal the number of escrows created"
    );

    let finalized = completed
        .checked_add(refunded)
        .expect("completed + refunded counter overflow");
    assert!(
        finalized <= created,
        "TotalCompleted ({completed}) + TotalRefunded ({refunded}) must not exceed TotalCreated ({created})"
    );
    assert!(
        disputed <= created,
        "TotalDisputed ({disputed}) must not exceed TotalCreated ({created})"
    );
}

/// Reads the admin-configured maximum dispute duration, falling back to
/// [`crate::DEFAULT_DISPUTE_TIMEOUT`] when the admin has not set one.
pub(crate) fn read_dispute_timeout(env: &Env) -> u64 {
    crate::storage::read_global_config(env).dispute_timeout
}

pub(crate) fn write_dispute_timeout(env: &Env, timeout: u64) {
    crate::storage::update_global_config(env, |c| c.dispute_timeout = timeout);
}

/// Reads the appeal fee in basis points charged to the appellant on
/// `appeal_dispute` (issue #913). Defaults to
/// [`crate::DEFAULT_APPEAL_FEE_BPS`] (0 = disabled) until the admin sets one
/// with `set_appeal_fee`.
pub(crate) fn read_appeal_fee_bps(env: &Env) -> u32 {
    crate::storage::read_global_config(env).appeal_fee_bps
}

pub(crate) fn write_appeal_fee_bps(env: &Env, fee_bps: u32) {
    crate::storage::update_global_config(env, |c| c.appeal_fee_bps = fee_bps);
}

/// Validates an appeal fee: `0` disables the fee, otherwise it must lie in
/// `MIN_APPEAL_FEE_BPS..=MAX_APPEAL_FEE_BPS` so a nominal fee cannot be used
/// to keep griefing effectively free.
pub(crate) fn validate_appeal_fee_bps(fee_bps: u32) -> Result<(), ContractError> {
    if fee_bps == 0 {
        return Ok(());
    }
    if fee_bps < crate::MIN_APPEAL_FEE_BPS {
        return Err(ContractError::AppealFeeBelowMinimum);
    }
    if fee_bps > crate::MAX_APPEAL_FEE_BPS {
        return Err(ContractError::AppealFeeExceedsMax);
    }
    Ok(())
}

/// Computes the out-of-pocket appeal fee for the *next* appeal round of an
/// escrow awaiting finalization: round `n = appeal_count + 1` (1-based)
/// charges `n * appeal_fee_bps`, capped at `BASIS_POINTS` (issue #1205),
/// applied to the original funded principal — `escrow_amount` plus the
/// provisional arbitration and resolver fees recorded on the dispute
/// (issue #1202).
///
/// Returns `(fee, fee_basis, escalated_bps)`. When the appeal fee is disabled
/// (`appeal_fee_bps == 0`) the basis reconstruction is skipped and the result
/// is `(0, escrow_amount, 0)`. Shared by `appeal_dispute` (which collects the
/// fee) and the read-only `calculate_appeal_fee` query so previews always
/// match what the contract will charge.
pub(crate) fn compute_appeal_fee(
    env: &Env,
    escrow_amount: i128,
    arbitration_fee: i128,
    resolver_fee: i128,
    appeal_count: u32,
) -> Result<(i128, i128, u32), ContractError> {
    let appeal_round = appeal_count
        .checked_add(1)
        .ok_or(ContractError::MaxAppealsReached)?;
    let multiplier = appeal_round.min(crate::MAX_APPEAL_FEE_MULTIPLIER);
    let appeal_fee_bps = read_appeal_fee_bps(env)
        .checked_mul(multiplier)
        .ok_or(ContractError::ArithmeticError)?
        .min(crate::BASIS_POINTS);
    if appeal_fee_bps == 0 {
        return Ok((0, escrow_amount, 0));
    }
    let fee_basis = escrow_amount
        .checked_add(arbitration_fee)
        .ok_or(ContractError::ArithmeticError)?
        .checked_add(resolver_fee)
        .ok_or(ContractError::ArithmeticError)?;
    let fee = crate::helpers::payout::calculate_fee(fee_basis, appeal_fee_bps)?;
    Ok((fee, fee_basis, appeal_fee_bps))
}

/// Returns whether recovery mode is enabled (issue #914). When true,
/// `recovery_withdraw` lets buyers reclaim custodied funds without going
/// through the standard state machine, e.g. after a sunset or an
/// unpatchable vulnerability. Defaults to false.
pub(crate) fn is_recovery_mode(env: &Env) -> bool {
    crate::storage::read_global_config(env).state_flags
        & crate::types::GLOBAL_CONFIG_FLAG_RECOVERY_MODE
        != 0
}

pub(crate) fn write_recovery_mode(env: &Env, enabled: bool) {
    crate::storage::update_global_config(env, |c| {
        if enabled {
            c.state_flags |= crate::types::GLOBAL_CONFIG_FLAG_RECOVERY_MODE;
        } else {
            c.state_flags &= !crate::types::GLOBAL_CONFIG_FLAG_RECOVERY_MODE;
        }
    });
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_lines)]
pub(crate) fn create_escrow_internal(
    env: &Env,
    payees: BoundedPayees,
    buyer: Option<Address>,
    resolver: Address,
    token: Address,
    amount: i128,
    fee_bps: u32,
    resolver_fee_bps: u32,
    shipping_window: u64,
    notes: String,
    expires_at: Option<u64>,
    grace_period: u64,
) -> Result<u64, ContractError> {
    // Does not call `payees[0].require_auth()` — every caller (`create_escrow`,
    // `create_escrow_with_expiration`, `batch_create_escrow`) authenticates
    // the seller/first payee at its own top, per the standardized
    // require_auth-at-entry-point convention. Do not call this helper from a
    // new entry point without adding that check there first.
    if payees.inner.is_empty() {
        return Err(ContractError::InvalidAddress);
    }
    // Authentication is the entry point's responsibility: `create_escrow`,
    // `create_escrow_with_expiration`, and `batch_create_escrow` each call
    // `payees[0].require_auth()` (or `seller.require_auth()`) at their top
    // before delegating here. Requiring it again inside this helper would be a
    // second `require_auth` for the same address in the same invocation, which
    // the host rejects with `Error(Auth, ExistingValue)` ("frame is already
    // authorized"). Do not call this helper from a new entry point without
    // adding that check there first.

    ensure_action_not_paused(env, Symbol::new(env, "CREATE"))?;

    if amount <= 0 {
        return Err(ContractError::InvalidAmount);
    }

    let global_config = read_global_config(env);
    if amount > global_config.max_amount {
        return Err(ContractError::AmountExceedsMaximum);
    }

    if amount < global_config.min_amount {
        return Err(ContractError::AmountBelowMinimum);
    }

    validate_shipping_window(shipping_window)?;

    validate_grace_period(grace_period)?;

    let vendor = payees
        .inner
        .get(0)
        .ok_or(ContractError::PayeeIndexOutOfBounds)?
        .address
        .clone();
    let fee_bps = fee_bps.saturating_sub(crate::storage::merchant_fee_discount_bps(env, &vendor));

    validate_escrow_fee_bps(fee_bps)?;
    validate_resolver_fee_bps(resolver_fee_bps)?;
    validate_total_fee_bps(
        fee_bps,
        global_config.platform_fee_bps,
        global_config.arbitration_fee_bps,
        resolver_fee_bps,
    )?;
    validate_payees(env, &payees)?;

    // Validate notes length
    if notes.len() > MAX_NOTES_LEN {
        return Err(ContractError::InputTooLong);
    }

    // Security: resolver must be distinct from all payees and buyer
    for i in 0..payees.inner.len() {
        let payee = payees
            .inner
            .get(i)
            .ok_or(ContractError::PayeeIndexOutOfBounds)?;
        if resolver == payee.address {
            return Err(ContractError::ConflictingRoles);
        }
        if let Some(ref b) = buyer {
            if b == &payee.address {
                return Err(ContractError::ConflictingRoles);
            }
        }
    }
    if let Some(ref b) = buyer {
        if resolver == *b {
            return Err(ContractError::ConflictingRoles);
        }
    }

    // Issue #393: resolver registry — reject unknown resolvers in strict mode.
    // Issue #1463: O(1) per-address membership key (legacy vector drained
    // lazily on first access).
    if crate::storage::read_global_config(env).state_flags
        & crate::types::GLOBAL_CONFIG_FLAG_RESOLVER_STRICT
        != 0
        && !crate::storage::is_resolver_approved(env, &resolver)
    {
        return Err(ContractError::UnauthorizedResolver);
    }

    // Token allowlist check
    is_token_allowed(env, &token)?;

    // Issue #813: Use centralized next_escrow_id helper to consolidate counter
    // management. This function (create_escrow_internal) is the core implementation
    // used by create_escrow and other entry points. By using next_escrow_id here
    // instead of duplicating the counter increment + TTL extension logic, we ensure
    // all paths stay synchronized. create_escrow_with_fallback also duplicated
    // this logic and has been consolidated as well.
    let escrow_id = next_escrow_id(env)?;

    let resolvers = ResolverSet::Single(resolver.clone());
    let escrow = EscrowData {
        payees: payees.clone(),
        buyer,
        resolvers,
        token: token.clone(),
        amount,
        fee_bps,
        resolver_fee_bps,
        platform_fee_bps: 0,
        arbitration_fee_bps: 0,
        shipping_window,
        packed_timestamps: 0,
        state: EscrowState::Pending,
        shipped_at: 0,
        delivered_at: None,
        tracking_id: None,
        notes,
        expires_at,
        grace_period,
    };

    let transition_index =
        save_escrow(env, escrow_id, &escrow, None).ok_or(ContractError::InvalidStateTransition)?;

    let first_payee_addr = payees
        .inner
        .get(0)
        .ok_or(ContractError::PayeeIndexOutOfBounds)?
        .address
        .clone();
    storage::append_vendor_escrow_index(env, &first_payee_addr, escrow_id);

    increment_sharded_counter(env, COUNTER_KIND_CREATED, escrow_id)?;
    emit_escrow_created(
        env,
        escrow_id,
        transition_index,
        first_payee_addr,
        resolver,
        escrow.token.clone(),
        escrow.amount,
        escrow.fee_bps,
        escrow.resolver_fee_bps,
        escrow.shipping_window,
        escrow.expires_at,
        crate::EscrowState::Pending,
    );
    Ok(escrow_id)
}

/// Resolvers whose recorded vote matches `final_resolution`, in vote order.
/// The finalizing voter (`caller`) is always included: it is the sole winner
/// when no recorded vote matches (and the dust recipient otherwise).
fn winning_resolvers(
    env: &Env,
    votes: &Vec<ResolverVote>,
    final_resolution: &ResolutionType,
    caller: &Address,
) -> Vec<Address> {
    let mut winners: Vec<Address> = Vec::new(env);
    for vote in votes.iter() {
        if &vote.resolution == final_resolution && !winners.contains(&vote.resolver) {
            winners.push_back(vote.resolver.clone());
        }
    }
    if winners.is_empty() {
        winners.push_back(caller.clone());
    }
    winners
}

/// Execute the resolution transition once a resolution has been determined.
/// Transitions the escrow to `PendingFinalization`.
///
/// When `charge_fees` is true, the arbitration and resolver fees are computed
/// and *provisionally* recorded in `DisputeData` (together with the winning
/// resolvers). `escrow.amount` is reduced by the provisional fees so the
/// payout math stays consistent, but **no external token transfer happens
/// here**: the contract's token balance is unchanged until `finalize_dispute`
/// settles the fees atomically with the principal payout. `PendingFinalization`
/// is not terminal (the parties can appeal), so paying fees out early would
/// leak them irreversibly. An appeal clears the provisional allocations and
/// restores `escrow.amount`; the next round records fresh allocations for the
/// final resolver. Timeout fallbacks pass `charge_fees = false`, since no
/// resolver actually decided the outcome.
pub(crate) fn execute_resolution_transition(
    env: &Env,
    escrow_id: u64,
    escrow: EscrowData,
    caller: Address,
    final_resolution: ResolutionType,
    votes: Vec<ResolverVote>,
    charge_fees: bool,
    reason: Option<Symbol>,
    memo: soroban_sdk::Bytes,
) -> Result<(), ContractError> {
    let mut dispute_data = load_dispute(env, escrow_id)?;

    let (arbitration_fee, resolver_fee) = if charge_fees {
        // Guard order (issue #1065):
        // 1. Compute each fee with checked math (`calculate_fee`).
        // 2. Reject a combined fee larger than the escrow amount *before* any
        //    state mutation. This is the semantic guard that keeps the payout
        //    non-negative.
        // 3. Only then deduct both fees with `checked_sub` below.
        let arbitration_fee =
            crate::helpers::payout::calculate_fee(escrow.amount, escrow.arbitration_fee_bps)?;
        let resolver_fee =
            crate::helpers::payout::calculate_fee(escrow.amount, escrow.resolver_fee_bps)?;

        let combined_fee = arbitration_fee
            .checked_add(resolver_fee)
            .ok_or(ContractError::ArithmeticError)?;
        if combined_fee > escrow.amount {
            return Err(ContractError::FeeExceedsMax);
        }

        (arbitration_fee, resolver_fee)
    } else {
        (0, 0)
    };

    let prev_state = escrow.state.clone();
    let mut updated_escrow = escrow;
    updated_escrow.amount = updated_escrow
        .amount
        .checked_sub(arbitration_fee)
        .ok_or(ContractError::ArithmeticError)?
        .checked_sub(resolver_fee)
        .ok_or(ContractError::ArithmeticError)?;

    // Store resolution in dispute data and transition to PendingFinalization
    let now = env.ledger().timestamp();
    if now < dispute_data.disputed_at {
        return Err(ContractError::TimestampInvariantViolated);
    }
    let appeal_deadline = now
        .checked_add(APPEAL_WINDOW)
        .ok_or(ContractError::ArithmeticError)?;

    dispute_data.set_resolution(final_resolution.clone());
    dispute_data.set_resolution_note(reason.clone(), memo);
    dispute_data.resolved_by = Some(caller.clone());
    dispute_data.resolved_at = now;
    dispute_data.arbitration_fee = arbitration_fee;
    dispute_data.resolver_fee = resolver_fee;
    dispute_data.compensated_resolvers = winning_resolvers(env, &votes, &final_resolution, &caller);
    // `fees_charged` is only set to `true` by `finalize_dispute`.

    updated_escrow.state = EscrowState::PendingFinalization;

    // ── EFFECTS (state mutations) ──
    let transition_index = save_escrow(env, escrow_id, &updated_escrow, Some(&prev_state))
        .ok_or(ContractError::InvalidStateTransition)?;
    save_dispute(env, escrow_id, &dispute_data);
    save_resolver_votes(env, escrow_id, &votes);

    // No INTERACTIONS: fee payouts are deferred to `finalize_dispute`.

    emit_dispute_pending_finalization(
        env,
        escrow_id,
        transition_index,
        caller,
        final_resolution,
        updated_escrow.amount,
        appeal_deadline,
        reason,
    );
    Ok(())
}

pub(crate) fn escrow_created_at(env: &Env, escrow_id: u64) -> u64 {
    load_state_history(env, escrow_id)
        .get(0)
        .map_or(0, |(_, ts)| ts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{BoundedPayees, Payee};
    use soroban_sdk::{testutils::Address as _, Address, Env, Vec};

    #[test]
    fn validate_payees_rejects_zero_bps_and_non_monotonic_sum() {
        let env = Env::default();
        let p1 = Address::generate(&env);
        let p2 = Address::generate(&env);

        let mut list = Vec::new(&env);
        list.push_back(Payee {
            address: p1.clone(),
            bps: 10_000,
        });
        list.push_back(Payee {
            address: p2.clone(),
            bps: 0,
        });
        assert_eq!(
            validate_payees(&env, &BoundedPayees { inner: list }),
            Err(ContractError::PayeeBpsMismatch)
        );
    }

    #[test]
    fn validate_payees_rejects_overflow() {
        let env = Env::default();
        let p1 = Address::generate(&env);
        let p2 = Address::generate(&env);

        let mut list = Vec::new(&env);
        list.push_back(Payee {
            address: p1,
            bps: 5_000,
        });
        list.push_back(Payee {
            address: p2,
            bps: u32::MAX,
        });
        assert_eq!(
            validate_payees(&env, &BoundedPayees { inner: list }),
            Err(ContractError::ArithmeticError)
        );
    }

    #[test]
    fn validate_payees_accepts_strictly_monotonic_10000() {
        let env = Env::default();
        let p1 = Address::generate(&env);
        let p2 = Address::generate(&env);

        let mut list = Vec::new(&env);
        list.push_back(Payee {
            address: p1,
            bps: 6_000,
        });
        list.push_back(Payee {
            address: p2,
            bps: 4_000,
        });
        assert_eq!(
            validate_payees(&env, &BoundedPayees { inner: list }),
            Ok(())
        );
    }

    #[test]
    fn validate_total_fee_bps_enforces_global_cap() {
        assert_eq!(validate_total_fee_bps(1_000, 500, 500, 500), Ok(()));
        assert_eq!(
            validate_total_fee_bps(1_000, 501, 500, 500),
            Err(ContractError::FeeExceedsMax)
        );
        assert_eq!(
            validate_total_fee_bps(u32::MAX, 1, 0, 0),
            Err(ContractError::FeeCalculationOverflow)
        );
    }
}
