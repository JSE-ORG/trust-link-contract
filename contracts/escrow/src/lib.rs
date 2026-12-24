#![no_std]
#![allow(clippy::too_many_arguments)]
#![allow(
    clippy::doc_markdown,
    clippy::single_match_else,
    clippy::useless_conversion
)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]
use crate::internal::{
    add_or_update_vote, ensure_action_not_paused, execute_resolution_transition, get_ttl_extension,
    load_escrow, quorum_rationale, save_resolver_votes, tally_votes, terminal_state_error,
    validate_resolution,
};
use soroban_sdk::{contract, contracttype, Address, Env, Symbol, Val, Vec};

pub mod auth_guard;
pub mod errors;
pub mod events;
pub mod helpers;
pub mod storage;
pub mod types;

mod admin;
mod disputes;
pub use crate::disputes::DISPUTE_REASONS;
mod instructions;
mod internal;
mod queries;
pub use crate::errors::ContractError;
pub use crate::events::*;
pub use crate::types::{
    BoundedBasket, CancelProposal, ContractConfig, ContractStats, DataKey, DisputeData,
    DisputeStatus, Escrow as EscrowData, EscrowInput, EscrowState, EvidenceEntry, ExpirySchedule,
    FallbackResolver, FeeConfig, GlobalConfig, MultiResolver, Payee, PublicContractConfig,
    ResolutionType, ResolverSet, ResolverVote, TimelockOperation, TimelockProposal,
    TokenBalanceInfo, TokenEntry, UpgradeRecord, BASKET_CAPACITY,
};

/// A single call descriptor used by the `multicall` batching function.
/// `function` is the name of the contract method to invoke; `args` are its
/// Soroban-serialised arguments.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContractCall {
    pub function: Symbol,
    pub args: Vec<Val>,
}

/// Maximum escrow fee in basis points (300 = 3%).
///
/// This applies to the per-escrow `fee_bps` value supplied at creation time,
/// and to the legacy `set_fee` helper that persists `DefaultFeeBps`.
const MAX_ESCROW_FEE_BPS: u32 = 300;

/// Maximum arbitration fee in basis points (500 = 5%).
///
/// Arbitration fees are deducted from escrows during dispute resolution.
/// Capped at 5% to preserve incentive alignment in dispute outcomes.
const MAX_ARBITRATION_FEE_BPS: u32 = 500;

/// Maximum protocol fee in basis points (500 = 5%).
///
/// `set_fee` and `set_protocol_fee` reject any value above this with
/// `ProtocolFeeExceedsMax`, and also enforce the combined cap
/// (`MAX_COMBINED_FEE_BPS`) together with the arbitration fee.
///
/// This constant and both setters are cfg-gated to `test` / `testutils`
/// builds and never ship in the production contract.
#[cfg(any(test, feature = "testutils"))]
const MAX_PROTOCOL_FEE_BPS: u32 = 500;

/// Maximum combined protocol + arbitration fee in basis points (1000 = 10%).
///
/// Ensures that `protocol_fee_bps` + `arbitration_fee_bps` cannot exceed 10%,
/// preventing the malicious admin attack where combined fees drain entire escrows.
const MAX_COMBINED_FEE_BPS: u32 = 1_000;

/// Global cumulative maximum across all concurrent fee rates
/// (`protocol_fee_bps + platform_fee_bps + arbitration_fee_bps + resolver_fee_bps`)
/// in basis points (2500 = 25%).
pub const MAX_TOTAL_FEE_BPS: u32 = 2_500;

/// The semantic version of the contract.
pub const CONTRACT_VERSION: u32 = 1;

/// The on-chain storage schema version this build expects.
///
/// Bump this whenever the layout of a stored type changes, and extend
/// [`Escrow::migrate`] with the corresponding step. Initialized contracts
/// deployed before versioning existed report version 1; see `docs/UPGRADES.md`.
pub const STORAGE_VERSION: u32 = 3;

/// Maximum platform fee in basis points (200 = 2%).
///
/// Platform fees are per-escrow fees forwarded to the treasury on successful release.
/// Capped at 2% to ensure meaningful payouts to sellers.
const MAX_PLATFORM_FEE_BPS: u32 = 200;

/// Appeal window duration in seconds (86400 = 24 hours).
///
/// After a dispute is resolved, the losing party has this window to appeal.
const APPEAL_WINDOW: u64 = 86_400;

/// Maximum appeal fee in basis points (500 = 5%).
///
/// The appeal fee is charged to the appellant on `appeal_dispute` and
/// forwarded to the fee collector, so griefing via repeated appeals always
/// costs the attacker. Capped at 5% so a legitimate appeal stays affordable.
const MAX_APPEAL_FEE_BPS: u32 = 500;

/// Minimum non-zero appeal fee in basis points (10 = 0.1%).
///
/// A non-zero appeal fee below this is rejected with
/// `AppealFeeBelowMinimum`, preventing a nominal fee that fails to deter
/// griefing. Zero remains valid and disables the fee entirely.
const MIN_APPEAL_FEE_BPS: u32 = 10;

/// Default appeal fee in basis points (0 = disabled).
///
/// Preserved for backward compatibility: deployments that never call
/// `set_appeal_fee` keep the historical free-appeal behavior until the admin
/// opts in.
const DEFAULT_APPEAL_FEE_BPS: u32 = 0;

/// Default minimum escrow amount in stroops.
///
/// This is only the **default**: the canonical bound enforced by
/// `create_escrow` and `create_basket_escrow` is `GlobalConfig::min_amount`,
/// which is seeded from this constant by `storage::default_global_config` and
/// can be changed by the admin through `set_amount_limits`. Validation always
/// reads the stored config, so this constant alone does not describe what an
/// initialized contract accepts.
pub const MIN_ESCROW_AMOUNT: i128 = 1;

/// Length of the dispute window in seconds (`172_800` = 48 hours).
///
/// On `fund_escrow` the contract sets `dispute_deadline = funded_at +
/// DISPUTE_WINDOW`. Until that deadline the buyer may `raise_dispute`, and
/// `confirm_delivery` is rejected; once the deadline passes the funds become
/// releasable to the seller.
const DISPUTE_WINDOW: u64 = 172_800;
const DELIVERY_RELEASE_WINDOW: u64 = 172_800;
pub const MIN_TTL_EXTENSION: u32 = 1_000;
/// Maximum allowed TTL extension in ledgers.
///
/// Keeping this bounded prevents admin misconfiguration from setting an
/// excessive duration that inflates rent fees across many persistent entries.
pub const MAX_TTL_EXTENSION: u32 = 2_592_000; // ~30 days at 10s/ledger
const DEFAULT_TTL_EXTENSION: u32 = 120_960;
/// Divisor used when computing the threshold for TTL extension.
/// TTL is extended to `ext / TTL_THRESHOLD_DIVISOR` on the low end,
/// giving the contract a window to re-extend before the entry expires.
const TTL_THRESHOLD_DIVISOR: u32 = 2;
/// How long (in seconds) a Pending escrow waits for funding before it can be
/// auto-cancelled.  Default: 7 days.
const PENDING_EXPIRY_WINDOW: u64 = 604_800;

/// Longest a fallback escrow's primary resolver may hold sole authority over
/// a dispute before the backup must be allowed to act (`2_592_000` = 30 days).
const FALLBACK_PRIMARY_GRACE: u64 = 2_592_000;

/// Shortest window (in seconds) a fallback escrow's primary resolver is
/// guaranteed exclusive authority over a dispute (`86_400` = 1 day).
/// `FallbackResolver::dispute_deadline` must be at least this far past the
/// creation timestamp (`dispute_deadline >= now + MIN_FALLBACK_DEADLINE_OFFSET`).
const MIN_FALLBACK_DEADLINE_OFFSET: u64 = 86_400;

/// Furthest past the creation timestamp a `FallbackResolver::dispute_deadline`
/// may be set. A dispute can be raised no later than `PENDING_EXPIRY_WINDOW +
/// DISPUTE_WINDOW` after creation (fund within 7 days, dispute within 48h of
/// funding), so the backup is always able to act at most
/// `FALLBACK_PRIMARY_GRACE` after the latest possible dispute.
const MAX_FALLBACK_DEADLINE_OFFSET: u64 =
    PENDING_EXPIRY_WINDOW + DISPUTE_WINDOW + FALLBACK_PRIMARY_GRACE;

/// Maximum number of entries kept in an escrow's state history.
/// Once reached, the oldest entry is dropped for each new one appended,
/// bounding storage size for high-churn escrows (e.g. disputed <->
/// `pending_finalization` cycles).
const MAX_STATE_HISTORY_ENTRIES: u32 = 50;

/// Basis points denominator (100% = `10_000` basis points).
pub const BASIS_POINTS: u32 = 10_000;
pub const DELIVERY_TIMELOCK: u64 = 86_400;

/// Maximum grace period in seconds (7 days = 604,800 seconds).
pub const MAX_GRACE_PERIOD: u64 = 604_800;

/// Maximum length for user-supplied string fields.
/// - `tracking_id`: 64 characters
/// - `description` in `raise_dispute`: 256 characters
/// - `notes`: 500 characters
pub const MAX_TRACKING_ID_LEN: u32 = 64;
pub const MAX_DESCRIPTION_LEN: u32 = 256;
pub const MAX_NOTES_LEN: u32 = 500;
pub const MAX_MESSAGE_LEN: u32 = 500;
pub const MAX_MESSAGES_PER_ESCROW: u32 = 100;

/// Maximum number of additional evidence entries that may be appended to an
/// escrow's `EvidenceLog` via `submit_dispute_evidence`. Bounds the size of the
/// single storage entry; the buyer's initial `raise_dispute` evidence is stored
/// separately on `DisputeData` and does not count toward this cap.
pub const MAX_EVIDENCE_ENTRIES: u32 = 5;

/// Maximum number of tokens allowed in a basket escrow. Bounds iteration cost
/// in `save_basket_tokens` and `payout_basket_tokens`, and keeps the basket
/// well within Soroban storage entry size limits.
///
/// Lowered from 20 to 5: `fund_basket_escrow` and `payout_basket_tokens` issue
/// one cross-contract `token::Client::transfer` per entry, and a Soroban
/// transaction has strict instruction/resource limits. Empirically fewer than
/// ~10 sequential cross-contract transfers fit comfortably in one transaction,
/// so 20 leaves headroom for the surrounding escrow lifecycle work rather than
/// risking a mid-transaction abort.
pub const MAX_BASKET_SIZE: u32 = 20;

/// Maximum number of calls accepted in a single `multicall` or reclaim batch.
///
/// Each entry dispatches a full contract call, so an unbounded batch lets a
/// caller construct a transaction that exhausts the instruction or read/write
/// limits and aborts midway. Capping the batch keeps a multicall within budget
/// and fails fast (with `MulticallBatchTooLarge`) instead of running out of
/// resources partway through. `batch_reclaim_expired` uses the same limit.
pub const MAX_MULTICALL_BATCH_SIZE: u32 = 20;

/// Number of escrow ids stored per page of a buyer/vendor index entry.
///
/// The index used to be one unbounded `Vec` per address; sharding it into
/// fixed-size pages keeps every individual storage entry well under Soroban's
/// per-entry size limit and makes each read/write touch only the page that
/// changed.
pub const ESCROW_INDEX_PAGE_SIZE: u32 = 20;

/// Minimum shipping window in seconds (1 second).
/// A value of 0 would allow an immediate dispute with no shipping time, which is invalid.
pub const MIN_SHIPPING_WINDOW: u64 = 1;

/// Maximum shipping window in seconds (approximately 2 years).
/// Prevents accidental or malicious use of `u64::MAX` which would lock funds indefinitely.
pub const MAX_SHIPPING_WINDOW: u64 = 63_072_000;

/// Default shipping window in seconds (3600 = 1 hour), used as a fallback by
/// the legacy 7-argument `create_escrow_7` entry point.
pub const DEFAULT_SHIPPING_WINDOW: u64 = 3600;

/// Maximum number of messages returned per page by `get_messages`, regardless
/// of the caller-supplied `limit`.
pub const MAX_MESSAGES_PER_PAGE: u64 = 50;

/// Maximum number of ids `get_escrows_by_ids` will look up in one call.
///
/// Independent of [`MAX_MESSAGES_PER_PAGE`]: id-batch size and message paging
/// are unrelated concerns and can be tuned separately. Extra ids beyond the cap
/// are silently **truncated** (the call never errors), so callers must send at
/// most this many ids per request.
pub const MAX_IDS_PER_QUERY: u32 = 50;

/// Maximum number of escrow ids returned per page by `get_escrows_by_vendor`
/// and `get_escrows_by_seller`, regardless of the caller-supplied `limit`.
pub const MAX_ESCROWS_PER_PAGE: u64 = 50;

/// Maximum number of [`UpgradeRecord`] entries retained in the bounded
/// `DataKey::UpgradeHistory` ring buffer (issue #1458). Once the buffer is
/// full, appending a new record evicts the oldest so the single persistent
/// entry can never grow past Soroban's per-entry serialization budget.
pub const MAX_UPGRADE_HISTORY_RECORDS: u32 = 50;

/// Default maximum escrow amount, capped to preserve arithmetic safety for fee
/// calculations and aggregate accounting operations.
///
/// Like [`MIN_ESCROW_AMOUNT`], this is only the **default**. The canonical
/// bound is `GlobalConfig::max_amount` (seeded from this constant by
/// `storage::default_global_config`), and the admin may lower or raise it with
/// `set_amount_limits`; validation reads the stored config rather than this
/// constant.
pub const MAX_ESCROW_AMOUNT: i128 = i128::MAX / 10_000;

#[contract]
pub struct Escrow;

/// Default maximum number of appeals allowed per dispute. Admin can override
/// via `queue_set_max_appeals` / `execute_set_max_appeals`.
pub const MAX_APPEALS: u32 = 3;

/// Upper bound on the appeal-fee escalation multiplier. Round `n` (1-based)
/// charges `n * appeal_fee_bps`; `MAX_MAX_APPEALS + 1` is the largest multiplier
/// reachable under the configurable appeal cap, and the escalated rate is
/// additionally capped at `BASIS_POINTS` (100%).
pub const MAX_APPEAL_FEE_MULTIPLIER: u32 = MAX_MAX_APPEALS + 1;

/// Minimum value accepted by `set_max_appeals`.
pub const MIN_MAX_APPEALS: u32 = 1;

/// Maximum value accepted by `set_max_appeals`.
pub const MAX_MAX_APPEALS: u32 = 10;

/// Minimum value accepted by `set_max_basket_size`.
pub const MIN_MAX_BASKET_SIZE: u32 = 1;

/// Returns the admin-configured maximum number of appeals, falling back to
/// `GlobalConfig::max_appeals`.
pub(crate) fn read_max_appeals(env: &Env) -> u32 {
    env.storage()
        .instance()
        .get(&DataKey::MaxAppeals)
        .unwrap_or_else(|| storage::read_global_config(env).max_appeals)
}

/// Returns the admin-configured maximum basket size, falling back to
/// `GlobalConfig::max_basket_size`.
pub(crate) fn read_max_basket_size(env: &Env) -> u32 {
    env.storage()
        .instance()
        .get(&DataKey::MaxBasketSize)
        .unwrap_or_else(|| storage::read_global_config(env).max_basket_size)
}

/// Default maximum duration (in seconds) a dispute may remain unresolved
/// before either party can force a refund with `claim_dispute_timeout`.
/// Default: 30 days. Admins can override with `set_dispute_timeout`.
const DEFAULT_DISPUTE_TIMEOUT: u64 = 2_592_000;

/// Smallest dispute timeout `set_dispute_timeout` accepts (1 hour). A lower
/// bound prevents a party from shortening the resolver window to the point
/// where a legitimate resolver cannot reasonably respond.
const MIN_DISPUTE_TIMEOUT: u64 = 3_600;

/// Largest dispute timeout `set_dispute_timeout` accepts (365 days).
const MAX_DISPUTE_TIMEOUT: u64 = 31_536_000;

/// How long (in seconds) a split multi-resolver vote must remain deadlocked
/// before the permissionless majority-rules fallback
/// `resolve_deadlocked_dispute` may be used. Default: 7 days.
pub const DISPUTE_DEADLOCK_WINDOW: u64 = 604_800;

/// Number of persistent-storage buckets each lifecycle counter is spread
/// across. Sharding keeps concurrent `create`/`complete`/`dispute`/`refund`
/// transitions from serializing on one instance-storage entry.
const COUNTER_SHARDS: u32 = 16;

/// Zero address string for the Stellar network.
pub const ZERO_ADDRESS_STR: &str = "GAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAWHF";

/// Construct the zero address once, avoiding repeated `String::from_str` calls.
pub(crate) fn zero_address(env: &Env) -> Address {
    Address::from_string(&soroban_sdk::String::from_str(env, ZERO_ADDRESS_STR))
}

pub(crate) fn next_escrow_id(env: &Env) -> Result<u64, ContractError> {
    let escrow_id: u64 = env
        .storage()
        .instance()
        .get(&DataKey::EscrowCounter)
        .unwrap_or(1u64);
    let next_id = escrow_id
        .checked_add(1)
        .ok_or(ContractError::EscrowCounterOverflow)?;
    env.storage()
        .instance()
        .set(&DataKey::EscrowCounter, &next_id);

    let ext = get_ttl_extension(env);
    env.storage()
        .instance()
        .extend_ttl(ext / TTL_THRESHOLD_DIVISOR, ext);

    Ok(escrow_id)
}

// Does not call `caller.require_auth()` — both callers (`resolve_dispute`,
// `vote`, in disputes.rs) authenticate `caller` at their own top, per the
// standardized require_auth-at-entry-point convention.
fn resolve_or_vote_internal(
    env: &Env,
    caller: Address,
    escrow_id: u64,
    resolution: ResolutionType,
    reason: Option<Symbol>,
    memo: soroban_sdk::Bytes,
) -> Result<(), ContractError> {
    ensure_action_not_paused(env, Symbol::new(env, "RESOLVE"))?;
    validate_resolution(&resolution)?;
    let escrow = load_escrow(env, escrow_id)?;

    if escrow.state != EscrowState::Disputed {
        return Err(terminal_state_error(
            &escrow.state,
            ContractError::InvalidState,
        ));
    }

    if !escrow
        .resolvers
        .can_resolve_now(&caller, env.ledger().timestamp())
    {
        return Err(ContractError::NotAuthorized);
    }

    // Persist the voter's rationale on the vote itself (issue #1413) so
    // pre-quorum reasons/memos survive until the resolution completes.
    let vote_memo = if memo.is_empty() {
        None
    } else {
        Some(memo.clone())
    };
    let votes = add_or_update_vote(
        env,
        escrow_id,
        &caller,
        resolution.clone(),
        reason.clone(),
        vote_memo,
    );
    let threshold = escrow.resolvers.threshold();

    emit_resolver_vote_recorded(
        env,
        escrow_id,
        caller.clone(),
        resolution.clone(),
        votes.len(),
        threshold,
    );

    // Emit the voter's rationale as a companion event only when present, so
    // indexers capture every voter's reason/memo (issue #1413).
    if let Some(vote) = votes.iter().find(|vote| vote.resolver == caller) {
        if vote.reason.is_some() || vote.memo.is_some() {
            emit_resolver_vote_rationale(
                env,
                escrow_id,
                caller.clone(),
                vote.resolution.clone(),
                vote.reason.clone(),
                vote.memo.clone(),
            );
        }
    }

    if let Some(final_resolution) = tally_votes(&votes, threshold)? {
        // When the quorum-completing vote carried no rationale, fall back to
        // the earliest matching vote's reason/memo (issue #1413).
        let (reason, memo) = quorum_rationale(env, &votes, &final_resolution, reason, memo);
        execute_resolution_transition(
            env,
            escrow_id,
            escrow,
            caller,
            final_resolution,
            votes,
            true,
            reason,
            memo,
        )?;
    } else {
        save_resolver_votes(env, escrow_id, &votes);
    }

    Ok(())
}

mod malicious_token;
mod test;
mod test_active_escrow_index;
mod test_address_registries;
mod test_admin;
mod test_admin_event_emissions;
mod test_admin_rotation;
mod test_amount_limits;
mod test_appeal;
mod test_arbitration_fee;
mod test_auth_matrix;
mod test_auth_ordering;
mod test_auto_release;
mod test_basket_escrow;
mod test_bounded_basket;
mod test_cancel_restrictions;
mod test_co_signed_release;
mod test_concurrent_vendor_escrows;
mod test_contract_config;
mod test_counter_sharding;
mod test_create_escrow_boundary;
mod test_create_escrow_with_expiration;
mod test_deadlock_fallback;
mod test_delivery;
mod test_dispute;
mod test_dispute_deadline_overflow;
mod test_dispute_flow;
mod test_dispute_reason;
mod test_dispute_timeout;
mod test_dispute_window;
mod test_edge_cases;
mod test_emergency_drain;
mod test_escrow_id;
mod test_expiration;
mod test_fallback_resolver;
mod test_fee_calculation_accuracy;
mod test_fee_config;
mod test_fee_minimum;
mod test_fee_property_invariants;
mod test_fee_snapshot;
mod test_fee_update;
mod test_finalize_dispute_appeal_boundary;
mod test_gas_profile;
mod test_get_escrows_by_buyer;
mod test_get_escrows_by_ids;
mod test_get_escrows_by_seller;
mod test_get_escrows_by_vendor;
mod test_helpers;
mod test_initialize_twice;
mod test_initialize_zero_admin;
mod test_malicious_token;
mod test_messaging;
mod test_minimum_amount_guard;
mod test_multi_asset;
mod test_multi_resolver;
mod test_multicall;
mod test_mutual_cancel;
mod test_not_found;
mod test_overflow;
mod test_pagination_and_limits;
mod test_pause;
mod test_pending_expiry;
mod test_query_improvements;
mod test_recovery_mode;
mod test_refund_override;
mod test_resolution;
mod test_resolver_registry;
mod test_resolver_rotation;
mod test_sep41;
mod test_set_fee_boundary;
mod test_set_fee_collector;
mod test_shipping_window;
mod test_split_validation;
mod test_state_flow_fixes;
mod test_state_history;
mod test_storage_collision;
mod test_storage_differential;
mod test_string_length;
mod test_token_allowlist;
mod test_ttl;
mod test_unauthorized;
mod test_upgrade_history;
mod test_upgrade_migration;
mod test_vote;
