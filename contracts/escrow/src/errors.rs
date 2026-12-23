use soroban_sdk::contracterror;

/// Stable contract error codes for the escrow lifecycle.
///
/// The numeric values are part of the public ABI and must not be renumbered.
#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum ContractError {
    /// Returned when an amount is zero, negative, or otherwise invalid for the requested operation.
    InvalidAmount = 1,
    /// Returned when the contract does not hold enough tokens for the requested transfer or withdrawal.
    InsufficientBalance = 2,
    /// Returned when the requested escrow id does not exist in storage.
    EscrowNotFound = 3,
    /// Returned when the escrow is in a state that does not permit the requested action.
    InvalidState = 4,
    /// Returned when the caller is not authorized to perform the requested privileged action.
    NotAuthorized = 5,
    /// Returned when `initialize` is called after the contract has already been initialized.
    AlreadyInitialized = 6,
    /// Returned when a fee basis-point value exceeds the configured hard cap.
    FeeExceedsMax = 7,
    /// Returned when an action requires an assigned buyer but the escrow has none yet.
    EscrowHasNoBuyer = 8,
    /// Returned when auto-release is attempted before the configured shipping window has elapsed.
    ShippingWindowNotElapsed = 9,
    /// Returned by `raise_dispute` and `submit_dispute_evidence` when
    /// `evidence_hash` is the all-zero digest (`[0u8; 32]`). A dispute must
    /// carry a non-zero evidence commitment (for example a SHA-256 digest).
    /// Wrong-length digests are still rejected by the host before the call
    /// runs, because the parameter is `BytesN<32>`.
    InvalidEvidenceHash = 10,
    /// Returned when a dispute record is missing for the requested escrow.
    DisputeNotFound = 11,
    /// Returned when internal checked arithmetic fails while computing a payout or fee.
    ArithmeticError = 12,
    /// Returned when delivery is attempted before the dispute window opens.
    DeliveryBeforeDisputeWindow = 13,
    /// Returned when a contract action is blocked because the contract is paused.
    ContractPaused = 14,
    /// Returned when checked arithmetic overflows in helper payout calculations.
    ArithmeticOverflow = 15,
    /// Returned when a state transition is not part of the approved lifecycle matrix.
    InvalidStateTransition = 16,
    /// Returned when a supplied string or payload exceeds the supported length.
    InputTooLong = 17,
    /// Returned when an address argument is invalid for its role.
    InvalidAddress = 18,
    /// Returned when an update is a no-op because the new value equals the current one.
    SameAddress = 19,
    /// Returned when an escrow amount exceeds the maximum allowed limit.
    AmountExceedsMaximum = 20,
    /// Returned when a tracking ID is empty, whitespace-only, or contains control characters.
    InvalidTrackingId = 21,
    /// Returned when auto-release is attempted before delivery has been recorded.
    DeliveryNotRecorded = 22,
    /// Returned when two roles that must be distinct are assigned the same address.
    ConflictingRoles = 23,
    /// Returned when a buyer attempts to confirm delivery while the dispute window is still open.
    DisputeWindowStillOpen = 24,
    /// Returned when a resolver is not in the approved registry and strict mode is enabled.
    UnauthorizedResolver = 25,
    /// Returned when `emergency_drain` is called but the contract is not paused.
    ContractNotPaused = 26,
    /// Returned when a token is not in the allowlist and the allowlist is enabled.
    TokenNotAllowed = 27,
    /// Returned when an escrow's pending expiration window has passed.
    EscrowExpired = 28,
    /// Returned when an escrow amount is below the configured minimum.
    AmountBelowMinimum = 29,
    /// Returned when an action requires the escrow to be in `PendingFinalization` state.
    NotPendingFinalization = 30,
    /// Returned when finalization is attempted while the appeal window is still active.
    AppealWindowActive = 31,
    /// Returned when the platform fee exceeds its allowed maximum.
    PlatformFeeExceedsMax = 32,
    /// Returned when `shipping_window` is zero or exceeds the maximum allowed value.
    InvalidShippingWindow = 33,
    /// Returned when `record_delivery` is called on an escrow that already has delivery recorded.
    DeliveryAlreadyRecorded = 34,
    /// Returned when a read accessor is called before the contract has been initialized.
    NotInitialized = 35,
    /// Returned when an internal collection index is out of bounds, indicating a
    /// storage or argument invariant was violated.
    IndexOutOfBounds = 36,
    /// Returned when a supplied expiration timestamp is not strictly in the future.
    InvalidExpiration = 37,
    /// Returned when `record_delivery` is called before a delivery proposal is initiated.
    DeliveryNotProposed = 38,
    /// Returned when `record_delivery` is called before the required timelock delay has elapsed.
    TimelockNotElapsed = 39,
    /// Returned when `reclaim_expired` is called after `expires_at` but before
    /// `expires_at + grace_period` has elapsed.
    GracePeriodNotElapsed = 40,
    /// Returned when the maximum number of dispute appeals has been reached.
    MaxAppealsReached = 41,
    /// Returned when `create_basket_escrow` is called with mismatched or empty
    /// `tokens`/`amounts`, a basket exceeding `MAX_BASKET_SIZE`, or a duplicate
    /// token address (including the primary token repeated as a secondary
    /// entry).
    BasketTokenMismatch = 42,
    /// Returned when a `multicall` call argument is missing or fails to decode into the expected type.
    InvalidMulticallArg = 43,
    /// Returned when a `Payee` list's basis points do not sum to exactly `BASIS_POINTS` (`10_000`).
    PayeeBpsMismatch = 44,
    /// Returned when the maximum number of messages for an escrow has been reached.
    TooManyMessages = 45,
    /// Returned when a requested TTL extension is below `MIN_TTL_EXTENSION`.
    InvalidTtlExtension = 46,
    /// Returned when multi-resolver threshold is invalid (zero, exceeds resolver count, or resolver list is empty).
    InvalidResolverThreshold = 47,
    /// Returned when a fallback resolver's `dispute_deadline` is earlier than
    /// `MIN_FALLBACK_DEADLINE_OFFSET` (1 day) or later than
    /// `MAX_FALLBACK_DEADLINE_OFFSET` (39 days) past the current ledger
    /// timestamp.
    InvalidFallbackDeadline = 48,
    /// Returned when `claim_dispute_timeout` is called before the dispute has
    /// remained unresolved for the configured maximum dispute duration.
    DisputeTimeoutNotElapsed = 49,
    /// Returned when `resolve_deadlocked_dispute` is called before the
    /// multi-resolver deadlock window has elapsed, or when the votes do not
    /// actually represent a deadlock (threshold met or no votes cast).
    DisputeNotDeadlocked = 50,
    /// Returned when `set_dispute_timeout` is given a value outside the
    /// supported `MIN_DISPUTE_TIMEOUT..=MAX_DISPUTE_TIMEOUT` range.
    InvalidDisputeTimeout = 51,
    /// Returned when `resolve_deadlocked_dispute` is attempted while no
    /// resolver has cast a vote; the resolver-inaction case is handled by
    /// `claim_dispute_timeout` instead.
    NoResolverVotes = 52,
    /// Returned when the escrow ID counter overflows its maximum `u64` value.
    EscrowCounterOverflow = 53,
    /// Returned when checked arithmetic overflows specifically during fee calculation (e.g. basis-point math on fees).
    FeeCalculationOverflow = 54,
    /// Returned when checked arithmetic overflows specifically during principal amount calculation (e.g. net payout math).
    AmountCalculationOverflow = 55,
    /// Returned when a payee list index is out of bounds, indicating a payee storage or argument invariant was violated.
    PayeeIndexOutOfBounds = 56,
    /// Returned when a basket token list index is out of bounds, indicating a basket-token storage or argument invariant was violated.
    BasketIndexOutOfBounds = 57,
    /// Returned when the global protocol fee exceeds its configured hard cap.
    ProtocolFeeExceedsMax = 58,
    /// Returned when the arbitration fee exceeds its configured hard cap.
    ArbitrationFeeExceedsMax = 59,
    /// Returned when a `multicall` batch exceeds `MAX_MULTICALL_BATCH_SIZE`.
    MulticallBatchTooLarge = 60,
    /// Returned when a buyer-only operation is attempted by a caller that is
    /// not the escrow's buyer. Kept distinct from the generic
    /// [`ContractError::NotAuthorized`] so clients can tell a wrong-role call
    /// apart from a wrong-escrow/unknown-caller call.
    NotAuthorizedBuyer = 61,
    /// Returned when a seller-only operation (e.g. `mark_shipped`) is attempted
    /// by a caller that is not the escrow's primary payee.
    NotAuthorizedSeller = 62,
    /// Returned when an action is attempted on an escrow that has already
    /// reached the terminal `Completed` state.
    EscrowAlreadyCompleted = 63,
    /// Returned when an action is attempted on an escrow that has already
    /// reached the terminal `Refunded` state.
    EscrowAlreadyRefunded = 64,
    /// Returned when `set_appeal_fee` (or its timelocked execute step) is given
    /// a fee above `MAX_APPEAL_FEE_BPS`.
    AppealFeeExceedsMax = 65,
    /// Returned when `set_appeal_fee` (or its timelocked execute step) is given
    /// a non-zero fee below `MIN_APPEAL_FEE_BPS`. Zero disables the appeal fee.
    AppealFeeBelowMinimum = 66,
    /// Returned when `recovery_withdraw` is called while recovery mode is not
    /// enabled via `enable_recovery_mode`.
    NotInRecoveryMode = 67,
    /// Returned when `raise_dispute` is given a `reason` symbol outside the
    /// predefined `DISPUTE_REASONS` set.
    InvalidDisputeReason = 68,
    /// Returned when an arbitrary u32 operation ID does not map to a valid `TimelockOperation`.
    InvalidOperation = 69,
    /// Returned when setting a timelock delay outside the allowed bounds.
    InvalidTimelockDelay = 70,
    /// Returned when the executed parameters do not match the queued proposal hash.
    InvalidProposalHash = 71,
    /// Returned when a `batch_create_escrow` call contains duplicate notes values.
    DuplicateNotes = 72,
    /// Returned when `create_escrow_with_expiration` is called with a `grace_period` that exceeds `MAX_GRACE_PERIOD`.
    GracePeriodTooLong = 73,
    /// Returned when `resolved_at` is earlier than `disputed_at`, violating the timestamp ordering invariant.
    TimestampInvariantViolated = 74,
    /// Returned when `accept_fee_collector` is called but no pending fee collector is set.
    NoPendingFeeCollector = 75,
    /// Returned when `set_max_appeals` is given a value outside the supported range.
    InvalidMaxAppeals = 76,
    /// Returned when `set_max_basket_size` is given a value outside the supported range.
    InvalidMaxBasketSize = 77,
    /// Returned when `execute_upgrade` is called with an all-zero or otherwise trivially invalid WASM hash.
    InvalidWasmHash = 78,
    /// Returned when `accept_treasury` is called but no pending treasury is set.
    NoPendingTreasury = 79,
    /// Returned when the same address appears more than once in a resolver
    /// configuration: a duplicate entry in a multi-resolver set, or a fallback
    /// set whose `primary` equals its `backup`. Distinct from
    /// [`ContractError::ConflictingRoles`] so telemetry can tell a duplicate
    /// resolver apart from a resolver colliding with the seller or buyer.
    DuplicateResolver = 80,
    /// Returned by `submit_dispute_evidence` when the escrow's evidence log
    /// already holds `MAX_EVIDENCE_ENTRIES` entries.
    EvidenceLimitReached = 81,
    /// Returned when `unpause_contract` is called directly while
    /// `GLOBAL_CONFIG_FLAG_TIMELOCKED_UNPAUSE_ONLY` is set. The caller must
    /// use `queue_unpause_contract` → `execute_unpause_contract` instead.
    DirectUnpauseBlocked = 82,
    /// Returned when a `ResolutionType::Split(bps)` resolution carries a
    /// payee share greater than `BASIS_POINTS` (`10_000`).
    InvalidSplitBps = 83,
    /// Returned by `submit_dispute_evidence` when the escrow's evidence log
    /// already holds `MAX_EVIDENCE_ENTRIES` entries.
    EvidenceLimitReached = 83,
    /// Returned when execution is attempted after a timelock proposal's
    /// post-ready grace period has elapsed.
    TimelockProposalExpired = 84,
    EvidenceLimitReached = 81,
    /// Returned when a value exists under `DataKey::Escrow` or
    /// `DataKey::Dispute` but cannot be deserialized into its expected
    /// storage shape — i.e. the payload is present but corrupt or written by
    /// an incompatible layout. Distinct from `EscrowNotFound`/`DisputeNotFound`,
    /// which are reserved for keys that do not exist at all, so monitoring
    /// and indexers do not mistake schema corruption for a missing record
    /// (issue #1410).
    StorageDecodeError = 84,
    /// Returned by `appeal_dispute` when the appeal window
    /// (`resolved_at + APPEAL_WINDOW`) has already elapsed (issue #1415).
    /// Distinct from `DisputeWindowStillOpen`, which covers dispute-window
    /// timing on `raise_dispute`/`confirm_delivery`.
    AppealWindowClosed = 85,
}
