#![allow(deprecated)]

use soroban_sdk::{contracttype, symbol_short, Address, Bytes, BytesN, Env, String, Symbol};

use crate::ResolutionType;

/// Authoritative schema version stamped into every event payload.
///
/// Increment this constant whenever a field is added, removed, or renamed in
/// any event struct.  Consumers can use it to guard against decoding stale
/// snapshots with the wrong XDR shape.
pub const EVENT_SCHEMA_VERSION: u32 = 7;

/// Event topic/data schemas used by the escrow contract.
///
/// Each emitter publishes two short symbols identifying the event category and
/// action. The Soroban event log stores the remaining fields in the payload.

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FeeUpdated {
    pub schema_version: u32,
    pub old_fee_bps: u32,
    pub new_fee_bps: u32,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Fee"), symbol_short!("Updated"))`, data: `FeeUpdated`.
pub fn emit_fee_updated(env: &Env, old_fee_bps: u32, new_fee_bps: u32) {
    env.events().publish(
        (symbol_short!("Fee"), symbol_short!("Updated")),
        FeeUpdated {
            schema_version: EVENT_SCHEMA_VERSION,
            old_fee_bps,
            new_fee_bps,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProtocolFeeUpdated {
    pub schema_version: u32,
    pub old_fee_bps: u32,
    pub new_fee_bps: u32,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("ProtoFee"), symbol_short!("Updated"))`, data: `ProtocolFeeUpdated`.
pub fn emit_protocol_fee_updated(env: &Env, old_fee_bps: u32, new_fee_bps: u32) {
    env.events().publish(
        (symbol_short!("ProtoFee"), symbol_short!("Updated")),
        ProtocolFeeUpdated {
            schema_version: EVENT_SCHEMA_VERSION,
            old_fee_bps,
            new_fee_bps,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArbitrationFeeUpdated {
    pub schema_version: u32,
    pub old_fee_bps: u32,
    pub new_fee_bps: u32,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("ArbFee"), symbol_short!("Updated"))`, data: `ArbitrationFeeUpdated`.
pub fn emit_arbitration_fee_updated(env: &Env, old_fee_bps: u32, new_fee_bps: u32) {
    env.events().publish(
        (symbol_short!("ArbFee"), symbol_short!("Updated")),
        ArbitrationFeeUpdated {
            schema_version: EVENT_SCHEMA_VERSION,
            old_fee_bps,
            new_fee_bps,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdminRotated {
    pub schema_version: u32,
    pub old_admin: Address,
    pub new_admin: Address,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Admin"), symbol_short!("Rotated"))`, data: `AdminRotated`.
pub fn emit_admin_rotated(env: &Env, old_admin: Address, new_admin: Address) {
    env.events().publish(
        (symbol_short!("Admin"), symbol_short!("Rotated")),
        AdminRotated {
            schema_version: EVENT_SCHEMA_VERSION,
            old_admin,
            new_admin,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdminPending {
    pub schema_version: u32,
    pub old_admin: Address,
    pub pending_admin: Address,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Admin"), symbol_short!("Pending"),)`, data: `AdminPending`.
pub fn emit_admin_pending(env: &Env, old_admin: Address, pending_admin: Address) {
    env.events().publish(
        (symbol_short!("Admin"), symbol_short!("Pending")),
        AdminPending {
            schema_version: EVENT_SCHEMA_VERSION,
            old_admin,
            pending_admin,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdminAccepted {
    pub schema_version: u32,
    pub old_admin: Address,
    pub new_admin: Address,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Admin"), symbol_short!("Accepted"),)`, data: `AdminAccepted`.
pub fn emit_admin_accepted(env: &Env, old_admin: Address, new_admin: Address) {
    env.events().publish(
        (symbol_short!("Admin"), symbol_short!("Accepted")),
        AdminAccepted {
            schema_version: EVENT_SCHEMA_VERSION,
            old_admin,
            new_admin,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContractPausedEvent {
    pub schema_version: u32,
    pub admin: Address,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Contract"), symbol_short!("Paused"))`, data: `ContractPausedEvent`.
pub fn emit_contract_paused(env: &Env, admin: Address) {
    env.events().publish(
        (symbol_short!("Contract"), symbol_short!("Paused")),
        ContractPausedEvent {
            schema_version: EVENT_SCHEMA_VERSION,
            admin,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContractUnpausedEvent {
    pub schema_version: u32,
    pub admin: Address,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Contract"), symbol_short!("Unpaused"))`, data: `ContractUnpausedEvent`.
pub fn emit_contract_unpaused(env: &Env, admin: Address) {
    env.events().publish(
        (symbol_short!("Contract"), symbol_short!("Unpaused")),
        ContractUnpausedEvent {
            schema_version: EVENT_SCHEMA_VERSION,
            admin,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowCreated {
    pub schema_version: u32,
    pub escrow_id: u64,
    /// Zero-based sequence of this state transition within the escrow.
    pub transition_index: u32,
    pub seller: Address,
    pub resolver: Address,
    pub token: Address,
    pub amount: i128,
    pub fee_bps: u32,
    pub resolver_fee_bps: u32,
    pub shipping_window: u64,
    pub expires_at: Option<u64>,
    pub timestamp: u64,
    pub new_state: crate::EscrowState,
}

/// Topic: `(symbol_short!("Escrow"), symbol_short!("Created"))`, data: `EscrowCreated`.
#[allow(clippy::too_many_arguments)]
pub fn emit_escrow_created(
    env: &Env,
    escrow_id: u64,
    transition_index: u32,
    seller: Address,
    resolver: Address,
    token: Address,
    amount: i128,
    fee_bps: u32,
    resolver_fee_bps: u32,
    shipping_window: u64,
    expires_at: Option<u64>,
    new_state: crate::EscrowState,
) {
    env.events().publish(
        (symbol_short!("Escrow"), symbol_short!("Created")),
        EscrowCreated {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            transition_index,
            seller,
            resolver,
            token,
            amount,
            fee_bps,
            resolver_fee_bps,
            shipping_window,
            expires_at,
            timestamp: env.ledger().timestamp(),
            new_state,
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowFunded {
    pub schema_version: u32,
    pub escrow_id: u64,
    /// Zero-based sequence of this state transition within the escrow.
    pub transition_index: u32,
    pub buyer: Address,
    pub amount: i128,
    pub timestamp: u64,
    pub prev_state: crate::EscrowState,
    pub new_state: crate::EscrowState,
    /// Basket token addresses and amounts (optional, for basket escrows).
    /// Field added in `schema_version` 3 for issue #668.
    pub basket_tokens: Option<soroban_sdk::Vec<(Address, i128)>>,
}

/// Topic: `(symbol_short!("Escrow"), symbol_short!("Funded"))`, data: `EscrowFunded`.
pub fn emit_escrow_funded(
    env: &Env,
    escrow_id: u64,
    transition_index: u32,
    buyer: Address,
    amount: i128,
    prev_state: crate::EscrowState,
    new_state: crate::EscrowState,
    basket_tokens: Option<soroban_sdk::Vec<(Address, i128)>>,
) {
    env.events().publish(
        (symbol_short!("Escrow"), symbol_short!("Funded")),
        EscrowFunded {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            transition_index,
            buyer,
            amount,
            timestamp: env.ledger().timestamp(),
            prev_state,
            new_state,
            basket_tokens,
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowShipped {
    pub schema_version: u32,
    pub escrow_id: u64,
    /// Zero-based sequence of this state transition within the escrow.
    pub transition_index: u32,
    pub seller: Address,
    pub tracking_id: String,
    pub timestamp: u64,
    pub prev_state: crate::EscrowState,
    pub new_state: crate::EscrowState,
}

/// Topic: `(symbol_short!("Escrow"), symbol_short!("Shipped"))`, data: `EscrowShipped`.
pub fn emit_escrow_shipped(
    env: &Env,
    escrow_id: u64,
    transition_index: u32,
    seller: Address,
    tracking_id: String,
    prev_state: crate::EscrowState,
    new_state: crate::EscrowState,
) {
    env.events().publish(
        (symbol_short!("Escrow"), symbol_short!("Shipped")),
        EscrowShipped {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            transition_index,
            seller,
            tracking_id,
            timestamp: env.ledger().timestamp(),
            prev_state,
            new_state,
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeliveryRecorded {
    pub schema_version: u32,
    pub escrow_id: u64,
    pub delivered_at: u64,
}

/// Topic: `(symbol_short!("Escrow"), symbol_short!("Delivered"))`, data: `DeliveryRecorded`.
pub fn emit_delivery_recorded(env: &Env, escrow_id: u64, delivered_at: u64) {
    env.events().publish(
        (symbol_short!("Escrow"), symbol_short!("Delivered")),
        DeliveryRecorded {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            delivered_at,
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowCompleted {
    pub schema_version: u32,
    pub escrow_id: u64,
    /// Zero-based sequence of this state transition within the escrow.
    pub transition_index: u32,
    pub recipient: Address,
    /// Gross escrowed amount **before** the protocol fee. This is not the
    /// amount transferred to `recipient`: the net payout is
    /// `amount - floor(amount * fee_bps / 10_000)`.
    pub amount: i128,
    /// Protocol fee rate, in basis points, that was applied to `amount`.
    pub fee_bps: u32,
    /// Aggregate primary-token payout across all payees.
    pub net_amount: i128,
    pub protocol_fee: i128,
    /// Primary-token platform fee. Secondary fees are reported separately.
    pub platform_fee: i128,
    /// Manual, Auto, or `CoSigned`.
    pub release_type: Symbol,
    /// Number of payees that co-signed this release. `0` for completions that
    /// were not driven by `co_signed_release` (e.g. `confirm_delivery`).
    pub co_signed_payees: u32,
    pub timestamp: u64,
    pub prev_state: crate::EscrowState,
    pub new_state: crate::EscrowState,
}

/// Canonical completion event for manual, automatic, and co-signed releases.
/// Topic: `(symbol_short!("Escrow"), symbol_short!("Completed"))`, data: `EscrowCompleted`.
pub fn emit_escrow_completed(
    env: &Env,
    escrow_id: u64,
    transition_index: u32,
    recipient: Address,
    amount: i128,
    fee_bps: u32,
    co_signed_payees: u32,
    release_type: Symbol,
    prev_state: crate::EscrowState,
    new_state: crate::EscrowState,
) -> Result<(), crate::ContractError> {
    let (protocol_fee, net_amount) =
        crate::helpers::payout::calculate_protocol_fee(amount, fee_bps)?;
    env.events().publish(
        (symbol_short!("Escrow"), symbol_short!("Completed")),
        EscrowCompleted {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            transition_index,
            recipient,
            amount,
            fee_bps,
            net_amount,
            protocol_fee,
            platform_fee: 0,
            release_type,
            co_signed_payees,
            timestamp: env.ledger().timestamp(),
            prev_state,
            new_state,
        },
    );
    Ok(())
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DisputeRaised {
    pub schema_version: u32,
    pub escrow_id: u64,
    /// Zero-based sequence of this state transition within the escrow.
    pub transition_index: u32,
    pub buyer: Address,
    pub reason: Symbol,
    pub description: Bytes,
    pub evidence_hash: BytesN<32>,
    pub timestamp: u64,
    pub prev_state: crate::EscrowState,
    pub new_state: crate::EscrowState,
}

/// Topic: `(symbol_short!("Dispute"), symbol_short!("Raised"))`, data: `DisputeRaised`.
#[allow(clippy::too_many_arguments)]
pub fn emit_dispute_raised(
    env: &Env,
    escrow_id: u64,
    transition_index: u32,
    buyer: Address,
    reason: Symbol,
    description: Bytes,
    evidence_hash: BytesN<32>,
    prev_state: crate::EscrowState,
    new_state: crate::EscrowState,
) {
    env.events().publish(
        (symbol_short!("Dispute"), symbol_short!("Raised")),
        DisputeRaised {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            transition_index,
            buyer,
            reason,
            description,
            evidence_hash,
            timestamp: env.ledger().timestamp(),
            prev_state,
            new_state,
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DisputeResolved {
    pub schema_version: u32,
    pub escrow_id: u64,
    /// Zero-based sequence of this state transition within the escrow.
    pub transition_index: u32,
    pub resolver: Address,
    pub resolution: ResolutionType,
    pub recipient: Address,
    /// Gross amount still held for the escrow after the arbitration and
    /// resolver fees were paid, but **before** the platform and protocol fees.
    /// This is not the amount transferred to `recipient`. The net payout is
    /// `amount - platform_fee - protocol_fee`, where `protocol_fee` is
    /// `floor((amount + arbitration_fee + resolver_fee) * fee_bps / 10_000)`
    /// and `fee_bps` is the escrow's snapshotted protocol fee rate.
    pub amount: i128,
    pub arbitration_fee: i128,
    pub resolver_fee: i128,
    pub platform_fee: i128,
    pub timestamp: u64,
    pub prev_state: crate::EscrowState,
    pub new_state: crate::EscrowState,
}

/// Topic: `(symbol_short!("Dispute"), symbol_short!("Resolved"))`, data: `DisputeResolved`.
#[allow(clippy::too_many_arguments)]
pub fn emit_dispute_resolved(
    env: &Env,
    escrow_id: u64,
    transition_index: u32,
    resolver: Address,
    resolution: ResolutionType,
    recipient: Address,
    amount: i128,
    arbitration_fee: i128,
    resolver_fee: i128,
    platform_fee: i128,
    prev_state: crate::EscrowState,
    new_state: crate::EscrowState,
) {
    env.events().publish(
        (symbol_short!("Dispute"), symbol_short!("Resolved")),
        DisputeResolved {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            transition_index,
            resolver,
            resolution,
            recipient,
            amount,
            arbitration_fee,
            resolver_fee,
            platform_fee,
            timestamp: env.ledger().timestamp(),
            prev_state,
            new_state,
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolverVoteRecorded {
    pub schema_version: u32,
    pub escrow_id: u64,
    pub resolver: Address,
    pub resolution: ResolutionType,
    pub vote_count: u32,
    pub threshold: u32,
    pub voted_at: u64,
}

/// Topic: `(symbol_short!("Resolver"), symbol_short!("Voted"))`, data: `ResolverVoteRecorded`.
pub fn emit_resolver_vote_recorded(
    env: &Env,
    escrow_id: u64,
    resolver: Address,
    resolution: ResolutionType,
    vote_count: u32,
    threshold: u32,
) {
    env.events().publish(
        (symbol_short!("Resolver"), symbol_short!("Voted")),
        ResolverVoteRecorded {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            resolver,
            resolution,
            vote_count,
            threshold,
            voted_at: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolverVoteRationale {
    pub schema_version: u32,
    pub escrow_id: u64,
    pub resolver: Address,
    pub resolution: ResolutionType,
    /// Standardized reason symbol the voter supplied, if any.
    pub reason: Option<Symbol>,
    /// Free-form memo the voter supplied, if any.
    pub memo: Option<Bytes>,
}

/// Topic: `(symbol_short!("Resolver"), symbol_short!("Rationale"))`, data: `ResolverVoteRationale`.
///
/// Companion to `ResolverVoteRecorded`, emitted only when the voter supplied
/// a reason or memo (issue #1413) so indexers capture every voter's
/// rationale without changing the existing `Resolver:Voted` payload shape.
pub fn emit_resolver_vote_rationale(
    env: &Env,
    escrow_id: u64,
    resolver: Address,
    resolution: ResolutionType,
    reason: Option<Symbol>,
    memo: Option<Bytes>,
) {
    env.events().publish(
        (symbol_short!("Resolver"), symbol_short!("Rationale")),
        ResolverVoteRationale {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            resolver,
            resolution,
            reason,
            memo,
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AutoReleased {
    pub schema_version: u32,
    pub escrow_id: u64,
    /// Zero-based sequence of this state transition within the escrow.
    pub transition_index: u32,
    pub seller: Address,
    pub amount: i128,
    pub fee_bps: u32,
    pub timestamp: u64,
    pub prev_state: crate::EscrowState,
    pub new_state: crate::EscrowState,
}

/// Topic: `(symbol_short!("Escrow"), symbol_short!("Released"))`, data: `AutoReleased`.
pub fn emit_auto_released(
    env: &Env,
    escrow_id: u64,
    transition_index: u32,
    seller: Address,
    amount: i128,
    fee_bps: u32,
    prev_state: crate::EscrowState,
    new_state: crate::EscrowState,
) {
    env.events().publish(
        (symbol_short!("Escrow"), symbol_short!("Released")),
        AutoReleased {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            transition_index,
            seller,
            amount,
            fee_bps,
            timestamp: env.ledger().timestamp(),
            prev_state,
            new_state,
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowCanceled {
    pub schema_version: u32,
    pub escrow_id: u64,
    /// Zero-based sequence of this state transition within the escrow.
    pub transition_index: u32,
    pub seller: Address,
    /// Address that actually initiated the cancellation (buyer or a payee/seller).
    /// `seller` always reflects the escrow's seller; `cancelled_by` reflects the caller.
    pub cancelled_by: Address,
    pub timestamp: u64,
    pub prev_state: crate::EscrowState,
    pub new_state: crate::EscrowState,
}

/// Topic: `(symbol_short!("Escrow"), symbol_short!("Canceled"))`, data: `EscrowCanceled`.
///
/// `seller` is the escrow's seller (first payee). `cancelled_by` is the caller that
/// triggered the cancellation, which may be the buyer rather than the seller.
pub fn emit_escrow_canceled(
    env: &Env,
    escrow_id: u64,
    transition_index: u32,
    seller: Address,
    cancelled_by: Address,
    prev_state: crate::EscrowState,
    new_state: crate::EscrowState,
) {
    env.events().publish(
        (symbol_short!("Escrow"), symbol_short!("Canceled")),
        EscrowCanceled {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            transition_index,
            seller,
            cancelled_by,
            timestamp: env.ledger().timestamp(),
            prev_state,
            new_state,
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowExpired {
    pub schema_version: u32,
    pub escrow_id: u64,
    /// Zero-based sequence of this state transition within the escrow.
    pub transition_index: u32,
    pub buyer: Address,
    pub amount: i128,
    pub timestamp: u64,
    pub prev_state: crate::EscrowState,
    pub new_state: crate::EscrowState,
}

/// Topic: `(symbol_short!("Escrow"), symbol_short!("Expired"))`, data: `EscrowExpired`.
///
/// Emitted by `reclaim_expired` once the escrow has transitioned to
/// `EscrowState::Expired`. For a Funded escrow the buyer's principal (and any
/// basket tokens) have been transferred back by then, and `amount` is the
/// principal. For a Pending escrow nothing was deposited, so no tokens move and
/// `amount` is 0.
pub fn emit_escrow_expired(
    env: &Env,
    escrow_id: u64,
    transition_index: u32,
    buyer: Address,
    amount: i128,
    prev_state: crate::EscrowState,
    new_state: crate::EscrowState,
) {
    env.events().publish(
        (symbol_short!("Escrow"), symbol_short!("Expired")),
        EscrowExpired {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            transition_index,
            buyer,
            amount,
            timestamp: env.ledger().timestamp(),
            prev_state,
            new_state,
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowAutoCanceled {
    pub schema_version: u32,
    pub escrow_id: u64,
    /// Zero-based sequence of this state transition within the escrow.
    pub transition_index: u32,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Escrow"), symbol_short!("AutoCncl"))`, data: `EscrowAutoCanceled`.
///
/// Emitted by `auto_cancel_pending`. Unlike `emit_escrow_canceled`, there is
/// no `cancelled_by` actor — this is a permissionless keeper action, not
/// attributable to a specific counterparty.
pub fn emit_escrow_auto_canceled(env: &Env, escrow_id: u64, transition_index: u32) {
    env.events().publish(
        (symbol_short!("Escrow"), symbol_short!("AutoCncl")),
        EscrowAutoCanceled {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            transition_index,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContractInitialized {
    pub schema_version: u32,
    pub admin: Address,
    pub fee_collector: Address,
    pub arbitration_fee_bps: u32,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Contract"), symbol_short!("Init"))`, data: `ContractInitialized`.
pub fn emit_contract_initialized(
    env: &Env,
    admin: Address,
    fee_collector: Address,
    arbitration_fee_bps: u32,
) {
    env.events().publish(
        (symbol_short!("Contract"), symbol_short!("Init")),
        ContractInitialized {
            schema_version: EVENT_SCHEMA_VERSION,
            admin,
            fee_collector,
            arbitration_fee_bps,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolverRotated {
    pub schema_version: u32,
    pub escrow_id: u64,
    pub old_resolver: Address,
    pub new_resolver: Address,
    pub rotated_at: u64,
}

/// Topic: `(symbol_short!("Resolver"), symbol_short!("Rotated"))`, data: `ResolverRotated`.
pub fn emit_resolver_rotated(
    env: &Env,
    escrow_id: u64,
    old_resolver: Address,
    new_resolver: Address,
) {
    env.events().publish(
        (symbol_short!("Resolver"), symbol_short!("Rotated")),
        ResolverRotated {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            old_resolver,
            new_resolver,
            rotated_at: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DisputeEvidenceSubmitted {
    pub schema_version: u32,
    pub escrow_id: u64,
    pub submitter: Address,
    pub evidence_hash: BytesN<32>,
    pub description: Bytes,
    /// Number of entries in the escrow's evidence log after this submission.
    pub entry_count: u32,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Dispute"), symbol_short!("Evidence"))`, data: `DisputeEvidenceSubmitted`.
pub fn emit_dispute_evidence_submitted(
    env: &Env,
    escrow_id: u64,
    submitter: Address,
    evidence_hash: BytesN<32>,
    description: Bytes,
    entry_count: u32,
) {
    env.events().publish(
        (symbol_short!("Dispute"), symbol_short!("Evidence")),
        DisputeEvidenceSubmitted {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            submitter,
            evidence_hash,
            description,
            entry_count,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolverSanctioned {
    pub schema_version: u32,
    pub escrow_id: u64,
    pub old_resolver: Address,
    pub replacement_resolver: Address,
    pub sanctioned_by: Address,
    pub sanctioned_at: u64,
}

/// Topic: `(symbol_short!("Resolver"), symbol_short!("Sanction"))`, data: `ResolverSanctioned`.
pub fn emit_resolver_sanctioned(
    env: &Env,
    escrow_id: u64,
    old_resolver: Address,
    replacement_resolver: Address,
    sanctioned_by: Address,
) {
    env.events().publish(
        (symbol_short!("Resolver"), symbol_short!("Sanction")),
        ResolverSanctioned {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            old_resolver,
            replacement_resolver,
            sanctioned_by,
            sanctioned_at: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TokenAllowlistUpdated {
    pub schema_version: u32,
    pub token: Address,
    pub added: bool,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Token"), symbol_short!("Allowlist"))`, data: `TokenAllowlistUpdated`.
pub fn emit_token_allowlist_updated(env: &Env, token: Address, added: bool) {
    env.events().publish(
        (symbol_short!("Token"), symbol_short!("Allowlist")),
        TokenAllowlistUpdated {
            schema_version: EVENT_SCHEMA_VERSION,
            token,
            added,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AllowlistToggled {
    pub schema_version: u32,
    pub enabled: bool,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Allowlist"), symbol_short!("Toggled"))`, data: `AllowlistToggled`.
pub fn emit_allowlist_toggled(env: &Env, enabled: bool) {
    env.events().publish(
        (symbol_short!("Allowlist"), symbol_short!("Toggled")),
        AllowlistToggled {
            schema_version: EVENT_SCHEMA_VERSION,
            enabled,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DisputePendingFinalization {
    pub schema_version: u32,
    pub escrow_id: u64,
    /// Zero-based sequence of this state transition within the escrow.
    pub transition_index: u32,
    pub resolver: Address,
    pub resolution: crate::ResolutionType,
    pub amount: i128,
    pub appeal_deadline: u64,
    pub pending_at: u64,
    /// Standardized reason supplied by the resolver (`None` when the
    /// resolution was made without one, e.g. via `resolve_dispute`).
    pub resolution_reason: Option<Symbol>,
}

/// Topic: `(symbol_short!("Dispute"), symbol_short!("Pending"))`, data: `DisputePendingFinalization`.
pub fn emit_dispute_pending_finalization(
    env: &Env,
    escrow_id: u64,
    transition_index: u32,
    resolver: Address,
    resolution: crate::ResolutionType,
    amount: i128,
    appeal_deadline: u64,
    resolution_reason: Option<Symbol>,
) {
    env.events().publish(
        (symbol_short!("Dispute"), symbol_short!("Pending")),
        DisputePendingFinalization {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            transition_index,
            resolver,
            resolution,
            amount,
            appeal_deadline,
            pending_at: env.ledger().timestamp(),
            resolution_reason,
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DisputeAppealed {
    pub schema_version: u32,
    pub escrow_id: u64,
    /// Zero-based sequence of this state transition within the escrow.
    pub transition_index: u32,
    pub appellant: Address,
    pub timestamp: u64,
    /// Exact appeal fee deducted from the appellant for this round (0 when the
    /// appeal fee is disabled). Appended after the original fields.
    pub appeal_fee_charged: i128,
    /// 1-based appeal round (1 = first appeal).
    pub appeal_round: u32,
    /// Exact fee basis the appeal fee was calculated on: the original funded
    /// principal (`escrow.amount` + provisional arbitration + resolver fees).
    pub fee_basis: i128,
}

/// Topic: `(symbol_short!("Dispute"), symbol_short!("Appealed"))`, data: `DisputeAppealed`.
pub fn emit_dispute_appealed(
    env: &Env,
    escrow_id: u64,
    transition_index: u32,
    appellant: Address,
    appeal_fee_charged: i128,
    appeal_round: u32,
    fee_basis: i128,
) {
    env.events().publish(
        (symbol_short!("Dispute"), symbol_short!("Appealed")),
        DisputeAppealed {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            transition_index,
            appellant,
            timestamp: env.ledger().timestamp(),
            appeal_fee_charged,
            appeal_round,
            fee_basis,
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlatformFeeUpdated {
    pub schema_version: u32,
    pub old_fee_bps: u32,
    pub new_fee_bps: u32,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("PlatFee"), symbol_short!("Updated"))`, data: `PlatformFeeUpdated`.
pub fn emit_platform_fee_updated(env: &Env, old_fee_bps: u32, new_fee_bps: u32) {
    env.events().publish(
        (symbol_short!("PlatFee"), symbol_short!("Updated")),
        PlatformFeeUpdated {
            schema_version: EVENT_SCHEMA_VERSION,
            old_fee_bps,
            new_fee_bps,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreasuryUpdated {
    pub schema_version: u32,
    pub old_treasury: Address,
    pub new_treasury: Address,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Treasury"), symbol_short!("Updated"))`, data: `TreasuryUpdated`.
pub fn emit_treasury_updated(env: &Env, old_treasury: Address, new_treasury: Address) {
    env.events().publish(
        (symbol_short!("Treasury"), symbol_short!("Updated")),
        TreasuryUpdated {
            schema_version: EVENT_SCHEMA_VERSION,
            old_treasury,
            new_treasury,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlatformFeeCollected {
    pub schema_version: u32,
    pub escrow_id: u64,
    pub token: Address,
    pub treasury: Address,
    pub fee_amount: i128,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Treasury"), symbol_short!("Fee"))`, data: `PlatformFeeCollected`.
///
/// Published for every non-zero platform fee disbursed to the treasury so
/// accounting dashboards can stream fee accruals without parsing payout events.
pub fn emit_platform_fee_collected(
    env: &Env,
    escrow_id: u64,
    token: Address,
    treasury: Address,
    fee_amount: i128,
) {
    env.events().publish(
        (symbol_short!("Treasury"), symbol_short!("Fee")),
        PlatformFeeCollected {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            token,
            treasury,
            fee_amount,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BasketEscrowCreated {
    pub schema_version: u32,
    pub escrow_id: u64,
    /// Zero-based sequence of this state transition within the escrow.
    pub transition_index: u32,
    pub seller: Address,
    pub token_count: u32,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Basket"), symbol_short!("Created"))`, data: `BasketEscrowCreated`.
pub fn emit_basket_escrow_created(
    env: &Env,
    escrow_id: u64,
    transition_index: u32,
    seller: Address,
    token_count: u32,
) {
    env.events().publish(
        (symbol_short!("Basket"), symbol_short!("Created")),
        BasketEscrowCreated {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            transition_index,
            seller,
            token_count,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BasketTokenPayout {
    pub schema_version: u32,
    pub escrow_id: u64,
    pub token: Address,
    pub recipient: Address,
    pub net_amount: i128,
    pub fee: i128,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Basket"), symbol_short!("Payout"))`, data: `BasketTokenPayout`.
pub fn emit_basket_token_payout(
    env: &Env,
    escrow_id: u64,
    token: Address,
    recipient: Address,
    net_amount: i128,
    fee: i128,
) {
    env.events().publish(
        (symbol_short!("Basket"), symbol_short!("Payout")),
        BasketTokenPayout {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            token,
            recipient,
            net_amount,
            fee,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BasketTokensSettled {
    pub schema_version: u32,
    pub escrow_id: u64,
    pub token: Address,
    pub recipient: Address,
    pub amount: i128,
    pub timestamp: u64,
}

/// Publishes the actual amount transferred to a secondary-token payout or refund recipient.
pub fn emit_basket_token_settled(
    env: &Env,
    escrow_id: u64,
    token: Address,
    recipient: Address,
    amount: i128,
) {
    if amount > 0 {
        env.events().publish(
            (symbol_short!("Basket"), symbol_short!("Settled")),
            BasketTokensSettled {
                schema_version: EVENT_SCHEMA_VERSION,
                escrow_id,
                token,
                recipient,
                amount,
                timestamp: env.ledger().timestamp(),
            },
        );
    }
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MessagePosted {
    pub schema_version: u32,
    pub escrow_id: u64,
    pub sender: Address,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Message"), symbol_short!("Posted"))`, data: `MessagePosted`.
pub fn emit_message_posted(env: &Env, escrow_id: u64, sender: Address) {
    env.events().publish(
        (symbol_short!("Message"), symbol_short!("Posted")),
        MessagePosted {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            sender,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefundRequestedEvent {
    pub schema_version: u32,
    pub escrow_id: u64,
    /// Zero-based sequence of this state transition within the escrow.
    pub transition_index: u32,
    pub buyer: Address,
    pub timestamp: u64,
    pub prev_state: crate::EscrowState,
    pub new_state: crate::EscrowState,
    /// Basket token addresses and amounts (optional, for basket escrows).
    /// Field added in `schema_version` 3 for issue #669.
    pub basket_tokens: Option<soroban_sdk::Vec<(Address, i128)>>,
}

/// Topic: `(symbol_short!("Refund"), symbol_short!("Requested"))`, data: `RefundRequestedEvent`.
pub fn emit_refund_requested(
    env: &Env,
    escrow_id: u64,
    transition_index: u32,
    buyer: Address,
    prev_state: crate::EscrowState,
    new_state: crate::EscrowState,
    basket_tokens: Option<soroban_sdk::Vec<(Address, i128)>>,
) {
    env.events().publish(
        (symbol_short!("Refund"), symbol_short!("Requested")),
        RefundRequestedEvent {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            transition_index,
            buyer,
            timestamp: env.ledger().timestamp(),
            prev_state,
            new_state,
            basket_tokens,
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefundApprovedEvent {
    pub schema_version: u32,
    pub escrow_id: u64,
    /// Zero-based sequence of this state transition within the escrow.
    pub transition_index: u32,
    pub seller: Address,
    pub timestamp: u64,
    pub prev_state: crate::EscrowState,
    pub new_state: crate::EscrowState,
}

/// Topic: `(symbol_short!("Refund"), symbol_short!("Approved"))`, data: `RefundApprovedEvent`.
pub fn emit_refund_approved(
    env: &Env,
    escrow_id: u64,
    transition_index: u32,
    seller: Address,
    prev_state: crate::EscrowState,
    new_state: crate::EscrowState,
) {
    env.events().publish(
        (symbol_short!("Refund"), symbol_short!("Approved")),
        RefundApprovedEvent {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            transition_index,
            seller,
            timestamp: env.ledger().timestamp(),
            prev_state,
            new_state,
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContractUpgradedEvent {
    pub schema_version: u32,
    pub admin: Address,
    pub new_wasm_hash: soroban_sdk::BytesN<32>,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Contract"), symbol_short!("Upgraded"))`, data: `ContractUpgradedEvent`.
pub fn emit_contract_upgraded(env: &Env, admin: Address, new_wasm_hash: soroban_sdk::BytesN<32>) {
    env.events().publish(
        (symbol_short!("Contract"), symbol_short!("Upgraded")),
        ContractUpgradedEvent {
            schema_version: EVENT_SCHEMA_VERSION,
            admin,
            new_wasm_hash,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StorageMigratedEvent {
    pub schema_version: u32,
    pub admin: Address,
    pub from_version: u32,
    pub to_version: u32,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Storage"), symbol_short!("Migrated"))`, data: `StorageMigratedEvent`.
pub fn emit_storage_migrated(env: &Env, admin: Address, from_version: u32, to_version: u32) {
    env.events().publish(
        (symbol_short!("Storage"), symbol_short!("Migrated")),
        StorageMigratedEvent {
            schema_version: EVENT_SCHEMA_VERSION,
            admin,
            from_version,
            to_version,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TtlExtensionUpdated {
    pub schema_version: u32,
    pub old_ledgers: u32,
    pub new_ledgers: u32,
    pub caller: Address,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("TtlExt"), symbol_short!("Updated"))`, data: `TtlExtensionUpdated`.
pub fn emit_ttl_extension_updated(env: &Env, old_ledgers: u32, new_ledgers: u32, caller: Address) {
    env.events().publish(
        (symbol_short!("TtlExt"), symbol_short!("Updated")),
        TtlExtensionUpdated {
            schema_version: EVENT_SCHEMA_VERSION,
            old_ledgers,
            new_ledgers,
            caller,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AmountLimitsUpdated {
    pub schema_version: u32,
    pub old_min_amount: i128,
    pub new_min_amount: i128,
    pub old_max_amount: i128,
    pub new_max_amount: i128,
    pub caller: Address,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("AmtLimit"), symbol_short!("Updated"))`, data: `AmountLimitsUpdated`.
#[allow(clippy::too_many_arguments)]
pub fn emit_amount_limits_updated(
    env: &Env,
    old_min_amount: i128,
    new_min_amount: i128,
    old_max_amount: i128,
    new_max_amount: i128,
    caller: Address,
) {
    env.events().publish(
        (symbol_short!("AmtLimit"), symbol_short!("Updated")),
        AmountLimitsUpdated {
            schema_version: EVENT_SCHEMA_VERSION,
            old_min_amount,
            new_min_amount,
            old_max_amount,
            new_max_amount,
            caller,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActionPausedEvent {
    pub schema_version: u32,
    pub action: Symbol,
    pub caller: Address,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Action"), symbol_short!("Paused"))`, data: `ActionPausedEvent`.
pub fn emit_action_paused(env: &Env, action: Symbol, caller: Address) {
    env.events().publish(
        (symbol_short!("Action"), symbol_short!("Paused")),
        ActionPausedEvent {
            schema_version: EVENT_SCHEMA_VERSION,
            action,
            caller,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActionUnpausedEvent {
    pub schema_version: u32,
    pub action: Symbol,
    pub caller: Address,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Action"), symbol_short!("Unpaused"))`, data: `ActionUnpausedEvent`.
pub fn emit_action_unpaused(env: &Env, action: Symbol, caller: Address) {
    env.events().publish(
        (symbol_short!("Action"), symbol_short!("Unpaused")),
        ActionUnpausedEvent {
            schema_version: EVENT_SCHEMA_VERSION,
            action,
            caller,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolverApproved {
    pub schema_version: u32,
    pub resolver: Address,
    pub caller: Address,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Resolver"), symbol_short!("Approved"))`, data: `ResolverApproved`.
pub fn emit_resolver_approved(env: &Env, resolver: Address, caller: Address) {
    env.events().publish(
        (symbol_short!("Resolver"), symbol_short!("Approved")),
        ResolverApproved {
            schema_version: EVENT_SCHEMA_VERSION,
            resolver,
            caller,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolverRemoved {
    pub schema_version: u32,
    pub resolver: Address,
    pub caller: Address,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Resolver"), symbol_short!("Removed"))`, data: `ResolverRemoved`.
pub fn emit_resolver_removed(env: &Env, resolver: Address, caller: Address) {
    env.events().publish(
        (symbol_short!("Resolver"), symbol_short!("Removed")),
        ResolverRemoved {
            schema_version: EVENT_SCHEMA_VERSION,
            resolver,
            caller,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolverStrictUpdated {
    pub schema_version: u32,
    pub old_strict: bool,
    pub new_strict: bool,
    pub caller: Address,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("ResStrct"), symbol_short!("Updated"))`, data: `ResolverStrictUpdated`.
pub fn emit_resolver_strict_updated(
    env: &Env,
    old_strict: bool,
    new_strict: bool,
    caller: Address,
) {
    env.events().publish(
        (symbol_short!("ResStrct"), symbol_short!("Updated")),
        ResolverStrictUpdated {
            schema_version: EVENT_SCHEMA_VERSION,
            old_strict,
            new_strict,
            caller,
            timestamp: env.ledger().timestamp(),
        },
    );
}

// ── Fee Collector Updated ─────────────────────────────────────────────────────

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FeeCollectorUpdated {
    pub schema_version: u32,
    pub old_collector: Address,
    pub new_collector: Address,
    pub timestamp: u64,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FeeCollectorPending {
    pub schema_version: u32,
    pub old_collector: Address,
    pub pending_collector: Address,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("FeeColl"), symbol_short!("Pending"))`, data: `FeeCollectorPending`.
pub fn emit_fee_collector_pending(env: &Env, old_collector: Address, pending_collector: Address) {
    env.events().publish(
        (symbol_short!("FeeColl"), symbol_short!("Pending")),
        FeeCollectorPending {
            schema_version: EVENT_SCHEMA_VERSION,
            old_collector,
            pending_collector,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FeeCollectorAccepted {
    pub schema_version: u32,
    pub old_collector: Address,
    pub new_collector: Address,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("FeeColl"), symbol_short!("Accepted"))`, data: `FeeCollectorAccepted`.
pub fn emit_fee_collector_accepted(env: &Env, old_collector: Address, new_collector: Address) {
    env.events().publish(
        (symbol_short!("FeeColl"), symbol_short!("Accepted")),
        FeeCollectorAccepted {
            schema_version: EVENT_SCHEMA_VERSION,
            old_collector,
            new_collector,
            timestamp: env.ledger().timestamp(),
        },
    );
}

/// Topic: `(symbol_short!("FeeColl"), symbol_short!("Updated"))`, data: `FeeCollectorUpdated`.
pub fn emit_fee_collector_updated(env: &Env, old_collector: Address, new_collector: Address) {
    env.events().publish(
        (symbol_short!("FeeColl"), symbol_short!("Updated")),
        FeeCollectorUpdated {
            schema_version: EVENT_SCHEMA_VERSION,
            old_collector,
            new_collector,
            timestamp: env.ledger().timestamp(),
        },
    );
}

// ── Treasury Pending / Accepted ─────────────────────────────────────────────

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreasuryPending {
    pub schema_version: u32,
    pub old_treasury: Address,
    pub pending_treasury: Address,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Treasury"), symbol_short!("Pending"))`, data: `TreasuryPending`.
pub fn emit_treasury_pending(env: &Env, old_treasury: Address, pending_treasury: Address) {
    env.events().publish(
        (symbol_short!("Treasury"), symbol_short!("Pending")),
        TreasuryPending {
            schema_version: EVENT_SCHEMA_VERSION,
            old_treasury,
            pending_treasury,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreasuryAccepted {
    pub schema_version: u32,
    pub old_treasury: Address,
    pub new_treasury: Address,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Treasury"), symbol_short!("Accepted"))`, data: `TreasuryAccepted`.
pub fn emit_treasury_accepted(env: &Env, old_treasury: Address, new_treasury: Address) {
    env.events().publish(
        (symbol_short!("Treasury"), symbol_short!("Accepted")),
        TreasuryAccepted {
            schema_version: EVENT_SCHEMA_VERSION,
            old_treasury,
            new_treasury,
            timestamp: env.ledger().timestamp(),
        },
    );
}

// ── Emergency Drain ───────────────────────────────────────────────────────────

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EmergencyDrain {
    pub schema_version: u32,
    pub escrow_id: u64,
    /// Zero-based sequence of this state transition within the escrow.
    pub transition_index: u32,
    pub token: Address,
    pub amount: i128,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Emergency"), symbol_short!("Drain"))`, data: `EmergencyDrain`.
pub fn emit_emergency_drain(
    env: &Env,
    escrow_id: u64,
    transition_index: u32,
    token: Address,
    amount: i128,
) {
    env.events().publish(
        (symbol_short!("Emergency"), symbol_short!("Drain")),
        EmergencyDrain {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            transition_index,
            token,
            amount,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EmergencyDrainBlocked {
    pub schema_version: u32,
    pub escrow_id: u64,
    pub timestamp: u64,
}

/// Diagnostic: a non-primary payee's floored share rounded to zero stroops.
/// Published during settlement when [`crate::internal::distribute_to_payees`]
/// skips the token transfer; the unallocated dust stays with the primary payee.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PayeeShareSkipped {
    pub schema_version: u32,
    pub escrow_id: u64,
    pub payee: Address,
    pub bps: u32,
    pub net_pool: i128,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Payee"), symbol_short!("Skip"))`, data: `PayeeShareSkipped`.
pub fn emit_payee_share_skipped(
    env: &Env,
    escrow_id: u64,
    payee: Address,
    bps: u32,
    net_pool: i128,
) {
    env.events().publish(
        (symbol_short!("Payee"), symbol_short!("Skip"), payee.clone()),
        PayeeShareSkipped {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            payee,
            bps,
            net_pool,
            timestamp: env.ledger().timestamp(),
        },
    );
}

/// Diagnostic. Topic: `(symbol_short!("Emergency"), symbol_short!("Blocked"))`, data: `EmergencyDrainBlocked`.
pub fn emit_emergency_drain_blocked(env: &Env, escrow_id: u64) {
    env.events().publish(
        (symbol_short!("Emergency"), symbol_short!("Blocked")),
        EmergencyDrainBlocked {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeliveryProposed {
    pub schema_version: u32,
    pub escrow_id: u64,
    pub proposed_at: u64,
    pub unlock_at: u64,
}

/// Topic: `(symbol_short!("Delivery"), symbol_short!("Proposed"))`, data: `DeliveryProposed`.
pub fn emit_delivery_proposed(env: &Env, escrow_id: u64, proposed_at: u64, unlock_at: u64) {
    env.events().publish(
        (symbol_short!("Delivery"), symbol_short!("Proposed")),
        DeliveryProposed {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            proposed_at,
            unlock_at,
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeliveryProposalCancelled {
    pub schema_version: u32,
    pub escrow_id: u64,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Delivery"), symbol_short!("Cancelled"))`, data: `DeliveryProposalCancelled`.
pub fn emit_delivery_proposal_cancelled(env: &Env, escrow_id: u64) {
    env.events().publish(
        (symbol_short!("Delivery"), symbol_short!("Cancelled")),
        DeliveryProposalCancelled {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingExpiryClear {
    pub schema_version: u32,
    pub escrow_id: u64,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("PendExp"), symbol_short!("Cleared"))`, data: `PendingExpiryClear`.
pub fn emit_pending_expiry_cleared(env: &Env, escrow_id: u64) {
    env.events().publish(
        (symbol_short!("PendExp"), symbol_short!("Cleared")),
        PendingExpiryClear {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TimelockQueued {
    pub schema_version: u32,
    pub operation: u32,
    pub proposer: Address,
    pub queued_at: u64,
    pub ready_at: u64,
}

/// Topic: `(symbol_short!("Timelock"), symbol_short!("Queued"))`, data: `TimelockQueued`.
pub fn emit_timelock_queued(
    env: &Env,
    operation: u32,
    proposer: Address,
    queued_at: u64,
    ready_at: u64,
) {
    env.events().publish(
        (symbol_short!("Timelock"), symbol_short!("Queued")),
        TimelockQueued {
            schema_version: EVENT_SCHEMA_VERSION,
            operation,
            proposer,
            queued_at,
            ready_at,
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TimelockExecuted {
    pub schema_version: u32,
    pub operation: u32,
    pub proposer: Address,
    pub executor: Address,
    pub params: soroban_sdk::Vec<soroban_sdk::Val>,
    pub executed_at: u64,
}

/// Topic: `(symbol_short!("Timelock"), symbol_short!("Executed"))`, data: `TimelockExecuted`.
pub fn emit_timelock_executed(
    env: &Env,
    operation: u32,
    proposer: Address,
    executor: Address,
    params: soroban_sdk::Vec<soroban_sdk::Val>,
) {
    env.events().publish(
        (symbol_short!("Timelock"), symbol_short!("Executed")),
        TimelockExecuted {
            schema_version: EVENT_SCHEMA_VERSION,
            operation,
            proposer,
            executor,
            params,
            executed_at: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TimelockCancelled {
    pub schema_version: u32,
    pub operation: u32,
    pub proposer: Address,
    pub canceller: Address,
    pub cancelled_at: u64,
}

/// Topic: `(symbol_short!("Timelock"), symbol_short!("Cancelled"))`, data: `TimelockCancelled`.
pub fn emit_timelock_cancelled(env: &Env, operation: u32, proposer: Address, canceller: Address) {
    env.events().publish(
        (symbol_short!("Timelock"), symbol_short!("Cancelled")),
        TimelockCancelled {
            schema_version: EVENT_SCHEMA_VERSION,
            operation,
            proposer,
            canceller,
            cancelled_at: env.ledger().timestamp(),
        },
    );
}

/// Companion to `TimelockCancelled` for automatic admin-rotation cancellations.
/// Kept separate so the existing cancellation event payload remains compatible.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TimelockCancellationReason {
    pub schema_version: u32,
    pub operation: u32,
    pub proposer: Address,
    pub reason: Symbol,
    pub cancelled_at: u64,
}

/// Topic: `(Timelock, CancelWhy)`. The reason is `AdmChange` on rotation.
pub fn emit_timelock_admin_mismatch(env: &Env, operation: u32, proposer: Address) {
    env.events().publish(
        (symbol_short!("Timelock"), symbol_short!("CancelWhy")),
        TimelockCancellationReason {
            schema_version: EVENT_SCHEMA_VERSION,
            operation,
            proposer,
            reason: symbol_short!("AdmChange"),
            cancelled_at: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaxAppealsUpdated {
    pub schema_version: u32,
    pub old_max: u32,
    pub new_max: u32,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("MaxAppeal"), symbol_short!("Updated"))`, data: `MaxAppealsUpdated`.
pub fn emit_max_appeals_updated(env: &Env, old_max: u32, new_max: u32) {
    env.events().publish(
        (symbol_short!("MaxAppeal"), symbol_short!("Updated")),
        MaxAppealsUpdated {
            schema_version: EVENT_SCHEMA_VERSION,
            old_max,
            new_max,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaxBasketSizeUpdated {
    pub schema_version: u32,
    pub old_max: u32,
    pub new_max: u32,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("MaxBasket"), symbol_short!("Updated"))`, data: `MaxBasketSizeUpdated`.
pub fn emit_max_basket_size_updated(env: &Env, old_max: u32, new_max: u32) {
    env.events().publish(
        (symbol_short!("MaxBasket"), symbol_short!("Updated")),
        MaxBasketSizeUpdated {
            schema_version: EVENT_SCHEMA_VERSION,
            old_max,
            new_max,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecoveryWithdraw {
    pub schema_version: u32,
    pub escrow_id: u64,
    /// Zero-based sequence of this state transition within the escrow.
    pub transition_index: u32,
    pub buyer: Address,
    pub amount: i128,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Recovery"), symbol_short!("Withdraw"))`, data: `RecoveryWithdraw`.
pub fn emit_recovery_withdraw(
    env: &Env,
    escrow_id: u64,
    transition_index: u32,
    buyer: Address,
    amount: i128,
) {
    env.events().publish(
        (symbol_short!("Recovery"), symbol_short!("Withdraw")),
        RecoveryWithdraw {
            schema_version: EVENT_SCHEMA_VERSION,
            escrow_id,
            transition_index,
            buyer,
            amount,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TimelockDelayUpdated {
    pub schema_version: u32,
    pub old_delay: u64,
    pub new_delay: u64,
    pub caller: Address,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Admin"), symbol_short!("DelayUpd"))`, data: `TimelockDelayUpdated`.
pub fn emit_timelock_delay_updated(env: &Env, old_delay: u64, new_delay: u64, caller: Address) {
    env.events().publish(
        (symbol_short!("Admin"), symbol_short!("DelayUpd")),
        TimelockDelayUpdated {
            schema_version: EVENT_SCHEMA_VERSION,
            old_delay,
            new_delay,
            caller,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AppealFeeUpdated {
    pub schema_version: u32,
    pub old_fee_bps: u32,
    pub new_fee_bps: u32,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("AppealFee"), symbol_short!("Updated"))`, data: `AppealFeeUpdated`.
pub fn emit_appeal_fee_updated(env: &Env, old_fee_bps: u32, new_fee_bps: u32) {
    env.events().publish(
        (symbol_short!("AppealFee"), symbol_short!("Updated")),
        AppealFeeUpdated {
            schema_version: EVENT_SCHEMA_VERSION,
            old_fee_bps,
            new_fee_bps,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecoveryModeUpdated {
    pub schema_version: u32,
    pub enabled: bool,
    pub caller: Address,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Recovery"), symbol_short!("ModeUpd"))`, data: `RecoveryModeUpdated`.
pub fn emit_recovery_mode_updated(env: &Env, enabled: bool, caller: Address) {
    env.events().publish(
        (symbol_short!("Recovery"), symbol_short!("ModeUpd")),
        RecoveryModeUpdated {
            schema_version: EVENT_SCHEMA_VERSION,
            enabled,
            caller,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AccumulatedFeesClaimed {
    pub schema_version: u32,
    pub collector: Address,
    pub token: Address,
    pub amount: i128,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Fees"), symbol_short!("Claimed"))`, data: `AccumulatedFeesClaimed`.
pub fn emit_accumulated_fees_claimed(env: &Env, collector: Address, token: Address, amount: i128) {
    env.events().publish(
        (symbol_short!("Fees"), symbol_short!("Claimed")),
        AccumulatedFeesClaimed {
            schema_version: EVENT_SCHEMA_VERSION,
            collector,
            token,
            amount,
            timestamp: env.ledger().timestamp(),
        },
    );
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IndexPruned {
    pub schema_version: u32,
    pub user: Address,
    pub pruned_count: u32,
    pub remaining_count: u32,
    pub timestamp: u64,
}

/// Topic: `(symbol_short!("Index"), symbol_short!("Pruned"))`, data: `IndexPruned`.
///
/// Emitted by `prune_terminal_escrows` when at least one terminal escrow ID is
/// removed from a user's active index pages (issue #1493).
pub fn emit_index_pruned(env: &Env, user: Address, pruned_count: u32, remaining_count: u32) {
    env.events().publish(
        (symbol_short!("Index"), symbol_short!("Pruned")),
        IndexPruned {
            schema_version: EVENT_SCHEMA_VERSION,
            user,
            pruned_count,
            remaining_count,
            timestamp: env.ledger().timestamp(),
        },
    );
}
