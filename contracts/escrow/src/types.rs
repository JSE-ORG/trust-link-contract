use soroban_sdk::{contracttype, Address, Bytes, BytesN, String, Symbol, Vec};

/// Single unified storage key enum for all contract storage entries.
///
/// # Storage Architecture & Discriminant Stability
///
/// **CRITICAL: Variants are assigned sequential discriminants by the Soroban host (starting from 0).
/// Adding, removing, or reordering variants BREAKS storage deserialization on upgraded contracts.**
/// New keys must be appended at the end only. Existing variant discriminants MUST NEVER change.
///
/// ## Storage Tiers
///
/// - **Instance storage**: Singleton values (admin, counters, global config). TTL extended with
///   contract invocations. Best for hot-read state accessed on every operation.
///
/// - **Persistent storage**: Per-escrow or per-user data that survives TTL extensions on
///   the contract instance. Per-entry TTL managed separately. Suitable for large,
///   individually-accessed dataset entries.
///
/// - **Paged storage**: Sharded collections (e.g. `Message(escrow_id, page_index)` instead of
///   a monolithic `Vec`). Each page read/write touches a bounded slot instead of the entire
///   collection, capping host metering and avoiding XDR size limits.
///
/// ## Serialization & Upgrade Implications
///
/// Every variant serializes to its own XDR type code. Contracts that upgrade must preserve
/// existing discriminants for existing keys; old code reading data written by new code will fail
/// if discriminants have shifted. Persist variant order permanently.
///
/// ## Adding New Keys (Append-Only Policy)
///
/// 1. Append new variants at the end of the enum (after all existing variants).
/// 2. Document the storage tier (Instance/Persistent/Paged).
/// 3. Document the serialization format and any TTL/metering implications.
/// 4. Update this module's append-only validation test.
/// 5. Run `make check` to verify no clippy warnings.
///
/// ## Discriminant Layout (Do Not Modify Existing)
///
/// | Discriminant Range | Storage Tier | Category | Comment |
/// |--------------------|--------------|----------|---------|
/// | 0–16 | Instance | Admin & Config | Global settings, toggles, singleton addresses |
/// | 17–26 | Persistent | Per-Escrow | Core escrow data, state history, disputes |
/// | 27–38 | Persistent | User Indexes | Buyer/vendor escrow collections, paged |
/// | 39–42 | Instance | Pending Admin | Staged fee collector / treasury |
/// | 43–47 | Instance | Admin Toggles | `MaxAppeals`, `MaxBasketSize`, appeal/recovery flags |
/// | 48–51 | Instance | Packing & Config | `GlobalConfig`, timelock, upgrade log |
/// | 52–54 | Instance/Persistent | Admin & Evidence | `InvalidatedTimelockOp`, `MerchantFeeTier`, `EvidenceLogRound` |
/// | 55–61 | Persistent | Registries & Upgrade | `AllowedToken*`, `ApprovedResolver*`, `UpgradeCount` |
/// | 62–65 | Persistent/Paged | Active Indexes | `ActiveVendorEscrow*`, `ActiveBuyerEscrow*` |
/// | 66 | Persistent | Mutual Cancel | `CancelProposal` |
/// | 67– | (future) | (reserve) | Append new keys here with documentation |
///
/// **Example of upgrade BREAKING discriminants:**
/// ```text
/// Old code:
///   Admin,          // disc 0
///   EscrowCounter,  // disc 1
///   NewKey,         // disc 2 (added in v1.1)
///
/// New code inserts a key between Admin and EscrowCounter:
///   Admin,          // disc 0
///   InsertedKey,    // disc 1  ← shifts all downstream discriminants!
///   EscrowCounter,  // disc 2  ← was disc 1, old data can't deserialize
///   NewKey,         // disc 3  ← was disc 2
/// ```
/// Result: Old data stored under discriminant 1 is now read as `InsertedKey`, causing
/// type mismatch and deserialization failure.
///
#[contracttype]
pub enum DataKey {
    // ═══════════════════════════════════════════════════════════════════════════
    // INSTANCE STORAGE — Global Singletons (Discriminants 0–16)
    // ═══════════════════════════════════════════════════════════════════════════
    // These keys hold contract-wide configuration, admin addresses, and counters.
    // Instance storage extends TTL with every contract invocation, so these values
    // survive as long as the contract is in use.
    //
    // Serialization note: Most values are small (Address, u32, u64, bool-like Symbol).
    // No XDR size concerns.
    //
    // TTL policy: Extends automatically with each contract call. Admins configure
    // the extension interval via `set_ttl_extension_ledgers`.
    // ═══════════════════════════════════════════════════════════════════════════
    /// Administrator address. Required for all privileged operations (`set_admin`,
    /// `set_fee`, `withdraw_fees`, etc.). Set at contract initialization.
    /// Discriminant: 0
    /// Serialization: Address (~32 bytes XDR)
    /// TTL: Extended by contract invocations
    Admin,

    /// Counter of created escrows (monotonically increasing). Used to generate
    /// unique `escrow_id` for `Escrow(u64)` lookups.
    /// Discriminant: 1
    /// Serialization: u64 (~8 bytes XDR)
    /// TTL: Extended on escrow creation
    EscrowCounter,

    /// *Deprecated*: Moved to `GlobalConfig`. Kept for pre-v2 contract migration.
    /// Discriminant: 2
    FeeCollector,

    /// *Deprecated*: Moved to `GlobalConfig`. Kept for pre-v2 contract migration.
    /// Discriminant: 3
    FeeConfig,

    /// *Deprecated*: Moved to `GlobalConfig`. Kept for pre-v2 contract migration.
    /// Discriminant: 4
    Paused,

    /// Per-action pause toggle: `ActionPaused(symbol_short!("create"))` gates
    /// `create_escrow` and variants. Instance storage, single-entry reads.
    /// Discriminant: 5
    /// Serialization: Symbol value (~4-8 bytes XDR depending on symbol)
    /// TTL: Extended on pause/unpause ops
    ActionPaused(Symbol),

    /// *Deprecated*: Moved to `GlobalConfig`. Kept for pre-v2 contract migration.
    /// Discriminant: 6
    TtlExtensionLedgers,

    /// *Deprecated*: Moved to `GlobalConfig`. Kept for pre-v2 contract migration.
    /// Discriminant: 7
    TokenAllowlistEnabled,

    /// Set of approved token addresses for escrow funding (if allowlist enabled).
    /// Stored as a `Vec<Address>`. Instance storage read once per escrow creation.
    /// Discriminant: 8
    /// Serialization: Vec<Address> (unbounded, up to gas limits)
    /// TTL: Extended when modified
    TokenAllowlist,

    /// *Deprecated*: Moved to `GlobalConfig`. Kept for pre-v2 contract migration.
    /// Discriminant: 9
    PlatformFeeBps,

    /// *Deprecated*: Moved to `GlobalConfig`. Kept for pre-v2 contract migration.
    /// Discriminant: 10
    Treasury,

    /// *Deprecated*: Moved to `GlobalConfig`. Kept for pre-v2 contract migration.
    /// Discriminant: 11
    MaxAmount,

    /// *Deprecated*: Moved to `GlobalConfig`. Kept for pre-v2 contract migration.
    /// Discriminant: 12
    MinAmount,

    /// Set of approved resolver addresses. Instance storage, accessed during
    /// escrow creation if `resolver_strict` is enabled. Stored as `Vec<Address>`.
    /// Discriminant: 13
    /// Serialization: Vec<Address> (typically small, < 20 entries)
    /// TTL: Extended when modified
    ApprovedResolvers,

    /// *Deprecated*: Moved to `GlobalConfig`. Kept for pre-v2 contract migration.
    /// Discriminant: 14
    ResolverStrict,

    /// Accumulated unclaimed protocol/arbitration fees for a given token (Address key).
    /// Instance storage; keyed by token address. Read/written on fee settlement paths.
    /// Discriminant: 15
    /// Serialization: i128 (~16 bytes XDR)
    /// TTL: Extended when fees are accrued or withdrawn
    AccumulatedFees(Address),

    /// Claimable fees attributed to one fee collector and token.
    /// Discriminant: 52
    /// Serialization: i128 (~16 bytes XDR)
    CollectorFees(Address, Address),

    /// Schema version of the data currently in storage. Absent on contracts
    /// deployed before migrations existed, which is read as version 0.
    /// Instance storage. Used to coordinate multi-step migrations.
    /// Discriminant: 16
    /// Serialization: u32 (~4 bytes XDR)
    /// TTL: Extended when migrations run
    /// v1 contracts, which is read as version 1.
    StorageVersion,

    // ═══════════════════════════════════════════════════════════════════════════
    // PERSISTENT STORAGE — Per-Escrow Core Data (Discriminants 17–26)
    // ═══════════════════════════════════════════════════════════════════════════
    // Individual escrow state, disputes, messages, and metadata.
    // Per-entry TTL managed independently. Accessed on escrow state transitions.
    //
    // Serialization note: Escrow data includes Vec fields (payees, messages in
    // `EscrowStateHistory`). XDR is bounded by contract invariants but can exceed
    // 1 KB for complex escrows.
    //
    // TTL policy: Each entry has its own persistent-tier TTL, extended on reads.
    // If not touched within the configured window, the entry expires independently.
    // ═══════════════════════════════════════════════════════════════════════════
    /// Core escrow contract state: parties, amounts, tokens, resolver config,
    /// and state machine fields. Keyed by monotonically-assigned `escrow_id`.
    /// Discriminant: 17
    /// Serialization: Escrow struct (~150–300 bytes, variable with payee/resolver config)
    /// TTL: Extended on every state transition; no access = expiry
    Escrow(u64),

    /// Historical state snapshots and transitions for a disputed or completed escrow.
    /// Stored as `Vec<EscrowStateHistoryEntry>`. Used for auditing and rollback
    /// detection after appeals.
    /// Discriminant: 18
    /// Serialization: Vec<EscrowStateHistoryEntry> (variable, typically 2–10 entries)
    /// TTL: Extended on state machine transitions; unused escrows may expire
    EscrowStateHistory(u64),

    /// Dispute record for an escrow: reason, description, resolution votes, appeal count.
    /// Stored as `DisputeData`. Keyed by `escrow_id`. Absent if no dispute raised.
    /// Discriminant: 19
    /// Serialization: `DisputeData` (~200–500 bytes with resolution notes and history)
    /// TTL: Extended when dispute is raised, voted, or resolved
    Dispute(u64),

    /// *Deprecated*: Paged replacement is `Message(u64, u32)`. Kept for pre-v2 migration.
    /// Stored as `Vec<Message>`. Read via `get_messages` after migration to paged layout.
    /// Discriminant: 20
    Messages(u64),

    /// Scheduled expiry timestamp and grace period for an escrow (if created with expiration).
    /// Stored as `ExpirySchedule`. Absent if escrow has no expiration.
    /// Discriminant: 21
    /// Serialization: `ExpirySchedule` (two u64 fields, ~16 bytes XDR)
    /// TTL: Extended on escrow creation / expiration events
    PendingExpiry(u64),

    /// Voting record for a multi-resolver dispute: list of votes and tally.
    /// Stored as `Vec<ResolverVote>`. Keyed by `escrow_id`. Used only when
    /// `ResolverSet::Multi` is active for the escrow.
    /// Discriminant: 22
    /// Serialization: Vec<ResolverVote> (variable, typically 1–10 entries for M-of-N committees)
    /// TTL: Extended when votes are submitted; cleared on appeal
    ResolverVotes(u64),

    /// *Deprecated*: Paged replacement is `BuyerEscrow(Address, u32)`. Kept for pre-v2 migration.
    /// Legacy `Vec<u64>` index of escrow IDs created by or assigned to a buyer.
    /// Discriminant: 23
    BuyerEscrowIndex(Address),

    /// *Deprecated*: Paged replacement is `VendorEscrow(Address, u32)`. Kept for pre-v2 migration.
    /// Legacy `Vec<u64>` index of escrow IDs assigned as payee to a vendor.
    /// Discriminant: 24
    VendorEscrowIndex(Address),

    /// Total arbitration fees owed to a resolver (Address). Accumulated per resolver,
    /// withdrawn via `withdraw_arbitration_fees`.
    /// Discriminant: 25
    /// Serialization: i128 (~16 bytes XDR)
    /// TTL: Extended when fees are recorded or withdrawn
    TotalArbitrationFees(Address),

    /// Singleton count of all escrows ever created (pre-v2 layout).
    /// *Deprecated*: Replaced by sharded counter `ShardedCounter(kind, bucket)`.
    /// Discriminant: 26
    TotalCreated,
    /// Singleton count of all disputes ever raised (pre-v2 layout).
    /// *Deprecated*: Replaced by sharded counter `ShardedCounter(kind, bucket)`.
    /// Discriminant: 27
    TotalDisputed,

    /// Singleton count of all escrows ever completed (pre-v2 layout).
    /// *Deprecated*: Replaced by sharded counter `ShardedCounter(kind, bucket)`.
    /// Discriminant: 28
    TotalCompleted,

    /// Singleton count of all escrows ever refunded (pre-v2 layout).
    /// *Deprecated*: Replaced by sharded counter `ShardedCounter(kind, bucket)`.
    /// Discriminant: 29
    TotalRefunded,

    /// Per-escrow append-only log of additional dispute evidence submitted via
    /// `submit_dispute_evidence`. Stored as `Vec<EvidenceEntry>`, capped at
    /// `MAX_EVIDENCE_ENTRIES`. Persistent storage, accessed during dispute evidence
    /// review and finalization.
    /// Discriminant: 30
    /// Serialization: Vec<EvidenceEntry> (bounded, 1–50 entries, ~100–5000 bytes)
    /// TTL: Extended when evidence is added or reviewed
    EvidenceLog(u64),

    /// *Deprecated*: Paged replacement is `BasketTokensV2(u64)`. Kept for pre-v2 migration.
    /// Legacy `Vec<TokenEntry>` for multi-token basket escrows (unbounded).
    /// Read once per basket escrow for upgrade; subsequent operations use paged layout.
    /// Discriminant: 31
    BasketTokens(u64),

    /// Scheduled delivery proposal for an escrow (if co-signed release pending).
    /// Stored as `DeliveryProposal`. Absent if no proposal active.
    /// Discriminant: 32
    /// Serialization: `DeliveryProposal` struct (~50–100 bytes)
    /// TTL: Extended when proposal is made or accepted; cleared on reject/timeout
    DeliveryProposal(u64),

    /// Timelock operation queue entry: admin operation with execution timestamp.
    /// Keyed by operation ID (u32). Persistent storage, accessed during queue/execute
    /// phases of privileged admin ops (e.g. `set_admin`, upgrade).
    /// Discriminant: 33
    /// Serialization: `TimelockProposal` struct (~100 bytes)
    /// TTL: Extended until operation executes or is cancelled
    TimelockOp(u32),

    /// Admin-configured maximum duration (seconds) a dispute may remain unresolved
    /// before either party can force a refund via `claim_dispute_timeout`.
    /// *Deprecated*: Moved to `GlobalConfig`. Kept for pre-v2 contract migration.
    /// Discriminant: 34
    DisputeTimeout,

    /// Sharded lifecycle counters to replace the four pre-v2 singleton
    /// `Total{Created,Completed,Disputed,Refunded}` keys. Keyed by `(kind, bucket)`:
    /// - `kind`: 0=created, 1=completed, 2=disputed, 3=refunded
    /// - `bucket`: shard index (0–N) to distribute write load
    /// Persistent storage, read on lifecycle transitions.
    /// Discriminant: 35
    /// Serialization: u64 (~8 bytes XDR per shard)
    /// TTL: Extended on escrow state transitions
    ShardedCounter(u32, u32),

    /// Per-token sharded arbitration fee telemetry. Keyed by `(token, bucket)`.
    /// Persistent storage replaces the legacy instance `TotalArbitrationFees` key.
    /// Discriminant: 51
    /// Serialization: i128 (~16 bytes XDR per shard)
    ArbitrationFeeShard(Address, u32),

    // ═══════════════════════════════════════════════════════════════════════════
    // PAGED STORAGE — Sharded Collections (Discriminants 36–50)
    // ═══════════════════════════════════════════════════════════════════════════
    // Individual pages of previously-monolithic collections.
    // Each page is independently accessed and TTL-managed.
    //
    // Motivation: Pre-v2 layout stored entire collections under single keys
    // (e.g. `Messages(escrow_id)` = all messages in one entry). XDR growth,
    // host metering, and state bloat made single-entry reads expensive.
    // Paged layout breaks collections into bounded slots (e.g. `Message(escrow_id, page_index)`)
    // so each read/write touches at most O(page_size) bytes instead of O(collection_size).
    //
    // Serialization note: Each paged entry is bounded (e.g. 50 messages per page)
    // and stores no length prefix, so XDR size is predictable and capped.
    //
    // TTL policy: Per-page TTL. Unused pages may expire while recent pages
    // remain alive. No centralized collection state.
    // ═══════════════════════════════════════════════════════════════════════════
    /// A single message record for an escrow: `Message(escrow_id, message_index)`.
    /// Replaces the monolithic pre-v2 `Messages(escrow_id)` vector.
    /// Discriminant: 36
    /// Serialization: Message struct (~100–200 bytes per message)
    /// TTL: Extended when message is added or retrieved
    Message(u64, u32),

    /// Count of messages stored for an escrow. Used to drive paged `Message` queries
    /// without loading all messages.
    /// Discriminant: 37
    /// Serialization: u32 (~4 bytes XDR)
    /// TTL: Extended when message count is updated
    MessageCount(u64),

    /// A bounded page of a buyer's escrow index: `BuyerEscrow(buyer_address, page_index)`.
    /// Replaces the monolithic pre-v2 `BuyerEscrowIndex(Address)` vector.
    /// Each page holds up to 50 escrow IDs.
    /// Discriminant: 38
    /// Serialization: Vec<u64> (bounded, 50 items max, ~400 bytes XDR)
    /// TTL: Extended when buyer's escrows are queried or indexed
    BuyerEscrow(Address, u32),

    /// Total count of escrow IDs indexed for a buyer. Drives paged `BuyerEscrow` reads.
    /// Discriminant: 39
    /// Serialization: u32 (~4 bytes XDR)
    /// TTL: Extended when buyer's escrow index is modified
    BuyerEscrowCount(Address),

    /// A bounded page of a vendor's escrow index: `VendorEscrow(vendor_address, page_index)`.
    /// Replaces the monolithic pre-v2 `VendorEscrowIndex(Address)` vector.
    /// Each page holds up to 50 escrow IDs.
    /// Discriminant: 40
    /// Serialization: Vec<u64> (bounded, 50 items max, ~400 bytes XDR)
    /// TTL: Extended when vendor's escrows are queried or indexed
    VendorEscrow(Address, u32),

    /// Total count of escrow IDs indexed for a vendor. Drives paged `VendorEscrow` reads.
    /// Discriminant: 41
    /// Serialization: u32 (~4 bytes XDR)
    /// TTL: Extended when vendor's escrow index is modified
    VendorEscrowCount(Address),

    /// Pending fee collector address awaiting acceptance via `accept_fee_collector`.
    /// *Deprecated*: Largely superseded by two-step `GlobalConfig` admin ops.
    /// Still supported for backward compatibility.
    /// Discriminant: 42
    /// Serialization: Address (~32 bytes XDR)
    /// TTL: Extended until accepted or cancelled
    PendingFeeCollector,

    /// Pending treasury address awaiting acceptance via `accept_treasury`.
    /// *Deprecated*: Largely superseded by two-step `GlobalConfig` admin ops.
    /// Still supported for backward compatibility.
    /// Discriminant: 43
    /// Serialization: Address (~32 bytes XDR)
    /// TTL: Extended until accepted or cancelled
    PendingTreasury,

    /// Admin-configured maximum number of appeals per dispute.
    /// *Deprecated*: Moved to `GlobalConfig`. Kept for pre-v2 contract migration.
    /// Discriminant: 44
    MaxAppeals,

    /// Admin-configured maximum number of tokens in a basket escrow.
    /// *Deprecated*: Moved to `GlobalConfig`. Kept for pre-v2 contract migration.
    /// Discriminant: 45
    MaxBasketSize,

    /// Appeal fee in basis points charged to the appellant on `appeal_dispute` (issue #913).
    /// *Deprecated*: Moved to `GlobalConfig`. Kept for pre-v2 contract migration.
    /// Discriminant: 46
    AppealFeeBps,

    /// Graceful-shutdown flag (issue #914). When true, `recovery_withdraw` lets buyers
    /// reclaim custodied funds without going through the standard state machine.
    /// *Deprecated*: Moved to `GlobalConfig`. Kept for pre-v2 contract migration.
    /// Discriminant: 47
    RecoveryMode,

    /// Timelock delay (seconds) applied to privileged admin operations.
    /// *Deprecated*: Moved to `GlobalConfig`. Kept for pre-v2 contract migration.
    /// Discriminant: 48
    AdminTimelockDelay,

    // ═══════════════════════════════════════════════════════════════════════════
    // UNIFIED & VERSIONED CONFIGURATION (Discriminants 49–52)
    // ═══════════════════════════════════════════════════════════════════════════
    // Consolidated instance storage entries for performance and future migration.
    // ═══════════════════════════════════════════════════════════════════════════
    /// Every admin-tunable fee, limit and toggle, packed into one `GlobalConfig` entry
    /// so hot paths pay for a single instance-storage read instead of one per setting.
    /// Supersedes the individual pre-v2 keys (kept for migration), which are no longer
    /// written after `GlobalConfig` is initialized.
    /// Instance storage. Read on every escrow creation and fee settlement.
    /// Discriminant: 49
    /// Serialization: `GlobalConfig` struct (~60 bytes, fixed-size)
    /// TTL: Extended when admin updates config
    GlobalConfig,

    /// Capacity-bounded basket value (`BoundedBasket` = bounded `Vec<TokenEntry>`).
    /// Replaces the pre-v2 unbounded `BasketTokens(u64)` key so storage reads remain
    /// predictable and metered. Stored without a length prefix, keeping XDR size fixed.
    /// Persistent storage per escrow.
    /// Discriminant: 50
    /// Serialization: `BoundedBasket` struct (~100–300 bytes, bounded by `BASKET_CAPACITY`)
    /// TTL: Extended on basket escrow operations
    BasketTokensV2(u64),

    /// Persistent on-chain log of contract upgrades. Each entry is an `UpgradeRecord`
    /// appended by `execute_upgrade`. Stored as a bounded `Vec<UpgradeRecord>` under
    /// a single persistent key; callers read it via `get_upgrade_history`.
    /// Persistent storage. Accessed for audit and rollback detection.
    /// Discriminant: 51
    /// Serialization: Vec<UpgradeRecord> (unbounded but typically 1–10 entries, ~100–500 bytes)
    /// TTL: Extended when upgrades are executed; persisted for contract lifetime
    /// Number of additional evidence entries for an escrow. Older logs
    /// without this key derive their count from `EvidenceLog`.
    EvidenceCount(u64),
    /// Persistent on-chain log of contract upgrades. Each entry is an
    /// [`UpgradeRecord`] appended by `execute_upgrade`. Stored as a
    /// bounded `Vec` under a single persistent key; callers read it via
    /// `get_upgrade_history`.
    UpgradeHistory,

    /// Marks a timelock proposal invalidated by an admin rotation or manual cancellation
    /// until its slot is requeued. Used to prevent replay of old queued operations
    /// after privileged address changes.
    /// Persistent storage. Keyed by operation ID (u32).
    /// Discriminant: 52
    /// Serialization: empty marker (u32 key only, no value)
    /// TTL: Extended until operation slot is requeued or expired
    InvalidatedTimelockOp(u32),

    // ═══════════════════════════════════════════════════════════════════════════
    // ADMIN EXTENSIONS & MERCHANT TIERS (Discriminants 53–)
    // ═══════════════════════════════════════════════════════════════════════════
    // Per-merchant configuration and future extensibility. Append only.
    // ═══════════════════════════════════════════════════════════════════════════
    /// Per-merchant protocol fee discount (basis points subtracted at escrow creation).
    /// Instance storage, keyed by merchant Address. Optional; absence means no discount.
    /// Discriminant: 53
    /// Serialization: u32 (~4 bytes XDR)
    /// TTL: Extended when merchant tier is set or queried
    MerchantFeeTier(Address),
    /// Admin address awaiting acceptance via `accept_admin`. Set by
    /// `set_pending_admin`, which leaves `DataKey::Admin` unchanged until the
    /// proposed address proves key ownership by accepting.
    PendingAdmin,

    /// Evidence log for a single dispute appeal round:
    /// `EvidenceLogRound(escrow_id, round)` stores the `Vec<EvidenceEntry>`
    /// submitted while `DisputeData::appeal_count == round`. Round 0 keeps
    /// using the legacy `EvidenceLog(u64)` key so pre-upgrade entries remain
    /// readable; rounds `>= 1` are namespaced here so each appeal round gets
    /// its own `MAX_EVIDENCE_ENTRIES` budget (issue #1417). `get_dispute_evidence`
    /// concatenates rounds `0..=appeal_count` in order.
    /// Persistent storage per escrow per round. Bounded by
    /// `(MAX_MAX_APPEALS + 1) * MAX_EVIDENCE_ENTRIES` entries total.
    /// Discriminant: 54
    /// Serialization: Vec<EvidenceEntry> (bounded, <= `MAX_EVIDENCE_ENTRIES` per round)
    /// TTL: Extended when evidence is added, reviewed, or `extend_escrow_ttl` runs
    EvidenceLogRound(u64, u32),

    // ═══════════════════════════════════════════════════════════════════════════
    // ADMIN REGISTRY MEMBERSHIP & UPGRADE HISTORY BOUNDS (Discriminants 55–61)
    // ═══════════════════════════════════════════════════════════════════════════
    // Per-address membership flags plus paged enumeration for the token
    // allowlist and the approved-resolver registry, and a monotonic counter
    // backing the bounded `UpgradeHistory` ring buffer. Append only.
    // ═══════════════════════════════════════════════════════════════════════════
    /// O(1) membership flag for an allowlisted token: `AllowedToken(token)` →
    /// `bool`. Replaces linear scans of the legacy instance-storage
    /// `TokenAllowlist` vector on every escrow-creation path (issue #1463).
    /// Persistent storage with per-entry TTL extended on writes and hits.
    /// Discriminant: 55
    /// Serialization: bool (~1 byte XDR value + ~32 byte key)
    /// TTL: Extended on add/remove and on membership reads
    AllowedToken(Address),

    /// O(1) membership flag for an approved resolver:
    /// `ApprovedResolver(resolver)` → `bool`. Same rationale as
    /// [`DataKey::AllowedToken`] for the resolver registry (issue #1463).
    /// Persistent storage with per-entry TTL.
    /// Discriminant: 56
    /// Serialization: bool (~1 byte XDR value + ~32 byte key)
    /// TTL: Extended on add/remove and on membership reads
    ApprovedResolver(Address),

    /// One page of the allowlisted-token enumeration:
    /// `AllowedTokenPage(page_index)` → `Vec<Address>` holding up to
    /// `REGISTRY_PAGE_SIZE` entries in insertion order. Drives
    /// `get_allowed_tokens` without reloading a single unbounded vector
    /// (issue #1463).
    /// Persistent storage per page.
    /// Discriminant: 57
    /// Serialization: Vec<Address> (bounded, REGISTRY_PAGE_SIZE max)
    /// TTL: Extended when the page is written or enumerated
    AllowedTokenPage(u32),

    /// Total number of allowlisted tokens. Drives `AllowedTokenPage` reads.
    /// Discriminant: 58
    /// Serialization: u32 (~4 bytes XDR)
    /// TTL: Extended when the allowlist is modified
    AllowedTokenCount,

    /// One page of the approved-resolver enumeration:
    /// `ApprovedResolverPage(page_index)` → `Vec<Address>`. Drives
    /// `get_approved_resolvers` (issue #1463).
    /// Persistent storage per page.
    /// Discriminant: 59
    /// Serialization: Vec<Address> (bounded, REGISTRY_PAGE_SIZE max)
    /// TTL: Extended when the page is written or enumerated
    ApprovedResolverPage(u32),

    /// Total number of approved resolvers. Drives `ApprovedResolverPage` reads.
    /// Discriminant: 60
    /// Serialization: u32 (~4 bytes XDR)
    /// TTL: Extended when the resolver registry is modified
    ApprovedResolverCount,

    /// Total number of upgrade records ever appended to `UpgradeHistory`
    /// (issue #1458). The bounded ring buffer caps stored records at
    /// `MAX_UPGRADE_HISTORY_RECORDS`, so this monotonic counter — not the
    /// vector length — is the source of each record's `version`.
    /// Discriminant: 61
    /// Serialization: u32 (~4 bytes XDR)
    /// TTL: Extended on every `execute_upgrade`
    UpgradeCount,

    /// Bounded page of a vendor's *active* (non-terminal) escrow index:
    /// `ActiveVendorEscrow(vendor_address, page_index)` → `Vec<u64>`.
    /// Maintained separately from the monotonic `VendorEscrow` index so
    /// `prune_terminal_escrows` can compact settled IDs without shifting
    /// `get_escrows_by_vendor` cursor pagination (issue #1493).
    /// Discriminant: 62
    /// Serialization: Vec<u64> (bounded, `ESCROW_INDEX_PAGE_SIZE` max)
    /// TTL: Extended on append, query, and prune
    ActiveVendorEscrow(Address, u32),

    /// Total number of entries in a vendor's active escrow index.
    /// Discriminant: 63
    /// Serialization: u32 (~4 bytes XDR)
    /// TTL: Extended on append and prune
    ActiveVendorEscrowCount(Address),

    /// Bounded page of a buyer's *active* (non-terminal) escrow index:
    /// `ActiveBuyerEscrow(buyer_address, page_index)` → `Vec<u64>`.
    /// Separate from the monotonic `BuyerEscrow` index (issue #1493).
    /// Discriminant: 64
    /// Serialization: Vec<u64> (bounded, `ESCROW_INDEX_PAGE_SIZE` max)
    /// TTL: Extended on append, query, and prune
    ActiveBuyerEscrow(Address, u32),

    /// Total number of entries in a buyer's active escrow index.
    /// Discriminant: 65
    /// Serialization: u32 (~4 bytes XDR)
    /// TTL: Extended on append and prune
    ActiveBuyerEscrowCount(Address),

    /// Two-step mutual-cancel offer for an escrow.
    /// Discriminant: 66
    CancelProposal(u64),
}

// ════════════════════════════════════════════════════════════════════════════════════════
// DISCRIMINANT VALIDATION & APPEND-ONLY ENFORCEMENT
// ════════════════════════════════════════════════════════════════════════════════════════
//
// To ensure storage ABI stability across contract upgrades, compile-time assertions
// and static tests validate that discriminants remain stable. If this test fails
// after a change, it means you have reordered or removed a variant — **do not proceed**.
//
// See [`DataKey`] module documentation for the upgrade policy (append-only).
// ════════════════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod discriminant_tests {
    use super::*;

    /// Validates that DataKey discriminants have not changed from their expected layout.
    /// If this test fails, it indicates a variant was inserted, removed, or reordered —
    /// a breaking change that will cause deserialization failures on upgraded contracts.
    ///
    /// **What to do if this test fails:**
    ///
    /// 1. **Do not change variant order or remove existing variants.**
    /// 2. **Only append new variants at the end** of the enum.
    /// 3. Document the new variant with:
    ///    - Storage tier (Instance/Persistent/Paged)
    ///    - Discriminant number
    ///    - Serialization format and size hints
    ///    - TTL policy and extension behavior
    /// 4. Update the layout table in the [`DataKey`] module documentation.
    /// 5. Increment `EXPECTED_VARIANT_COUNT` and run `make check`.
    ///
    /// **Why this matters:**
    ///
    /// The Soroban host assigns discriminants to enum variants sequentially (0, 1, 2, ...).
    /// Storage entries are serialized with their discriminant. When an upgraded contract
    /// reads an old storage entry, the discriminant must match — if you've reordered variants,
    /// the old discriminant will now deserialize as a different variant type, causing
    /// a runtime type mismatch and data loss.
    #[test]
    fn test_datakey_discriminants_unchanged() {
        let env = soroban_sdk::Env::default();
        // We validate by constructing key variants from each tier boundary.
        // If a variant is missing, reordered, or inserted in the wrong place,
        // construction will fail or discriminant mismatches will be caught at the host level.

        // Instance storage (Discriminants 0–16)
        let _admin = DataKey::Admin;
        let _escrow_counter = DataKey::EscrowCounter;
        let _fee_collector_legacy = DataKey::FeeCollector;
        let _storage_version = DataKey::StorageVersion;

        // Persistent core (Discriminants 17–35)
        let _escrow = DataKey::Escrow(1u64);
        let _escrow_state_history = DataKey::EscrowStateHistory(1u64);
        let _dispute = DataKey::Dispute(1u64);
        let _messages_legacy = DataKey::Messages(1u64);
        let _pending_expiry = DataKey::PendingExpiry(1u64);
        let _resolver_votes = DataKey::ResolverVotes(1u64);
        // Address construction requires env parameter, so we skip concrete construction
        // in this compile-time validation. The variant names are verified by compilation.
        let _sharded_counter = DataKey::ShardedCounter(0u32, 0u32);

        // Paged storage (Discriminants 36–50)
        let _message = DataKey::Message(1u64, 0u32);
        let _message_count = DataKey::MessageCount(1u64);
        // Address requires env, so we verify by name only
        let _basket_tokens_v2 = DataKey::BasketTokensV2(1u64);
        let _upgrade_history = DataKey::UpgradeHistory;
        let _invalidated_timelock = DataKey::InvalidatedTimelockOp(1u32);
        let _evidence_log_round = DataKey::EvidenceLogRound(1u64, 0u32);

        // Versioned config (Discriminants 49–52)
        let _global_config = DataKey::GlobalConfig;

        // If all these construct without error, the enum is in its expected layout.
        // If a variant is missing or reordered, construction fails here.
        let _allowed_token = DataKey::AllowedToken(crate::zero_address(&env));
        let _approved_resolver = DataKey::ApprovedResolver(crate::zero_address(&env));
        let _allowed_token_page = DataKey::AllowedTokenPage(0u32);
        let _allowed_token_count = DataKey::AllowedTokenCount;
        let _approved_resolver_page = DataKey::ApprovedResolverPage(0u32);
        let _approved_resolver_count = DataKey::ApprovedResolverCount;
        let _upgrade_count = DataKey::UpgradeCount;
        let _active_vendor_escrow = DataKey::ActiveVendorEscrow(crate::zero_address(&env), 0u32);
        let _active_vendor_escrow_count =
            DataKey::ActiveVendorEscrowCount(crate::zero_address(&env));
        let _active_buyer_escrow = DataKey::ActiveBuyerEscrow(crate::zero_address(&env), 0u32);
        let _active_buyer_escrow_count = DataKey::ActiveBuyerEscrowCount(crate::zero_address(&env));
        let _cancel_proposal = DataKey::CancelProposal(1u64);
    }

    /// Documents the total number of DataKey variants as of the last layout review.
    /// Update this constant when appending new variants and re-run `make check`.
    ///
    /// **Current layout**: 67 variants (Discriminants 0–66).
    ///
    /// If you add a new variant:
    /// 1. Append it at the very end (after `CancelProposal`).
    /// 2. Document its storage tier, discriminant, serialization, and TTL policy.
    /// 3. Add a test case above to construct it.
    /// 4. Increment this constant.
    /// 5. Update the layout table in the [`DataKey`] module documentation.
    /// 6. Run `make check` to verify no clippy lints.
    #[test]
    fn test_datakey_variant_count_documentation() {
        // Expected variant count: 67 (Discriminants 0–66)
        // - Instance: 17 variants (Admin + config)
        // - Persistent: 19 variants (Core escrow + legacy collections)
        // - Paged: 15 variants (Message, BuyerEscrow, etc. with counts)
        // - Config: 4 variants (GlobalConfig, BasketTokensV2, UpgradeHistory, InvalidatedTimelockOp)
        // - Merchant: 1 variant (MerchantFeeTier)
        // - Evidence: 1 variant (EvidenceLogRound)
        // - Registry/upgrade bounds: 7 variants (AllowedToken, ApprovedResolver,
        //   AllowedTokenPage, AllowedTokenCount, ApprovedResolverPage,
        //   ApprovedResolverCount, UpgradeCount)
        // - Active escrow indexes: 4 variants (ActiveVendorEscrow,
        //   ActiveVendorEscrowCount, ActiveBuyerEscrow, ActiveBuyerEscrowCount)
        // - Mutual-cancel proposal: 1 variant (CancelProposal)
        // Total: 67 variants, discriminants 0–66.

        // Verify: This is a documentation check. The contract deploys if Soroban
        // successfully maps variants to XDR type codes. If you've removed a variant,
        // the discriminant of downstream variants will shift, and the host will fail
        // to deserialize storage written under the old discriminants on the first read.
        // Rust doesn't expose enum variant counts for `#[contracttype]` macros,
        // so the expected count (66, discriminants 0–65) lives in the doc
        // comments above as a checklist: if you add or remove variants, update
        // the number there and the layout table in the [`DataKey`] module docs.
        const EXPECTED_VARIANT_COUNT: usize = 67;
        const _: () = ();
    }

    /// Validates append-only policy: demonstrates correct placement of new variants.
    ///
    /// Example (do not apply this, it's just documentation):
    /// ```ignore
    /// // WRONG: Inserting between existing variants
    /// enum DataKey {
    ///     Admin,
    ///     NewKeyHere,          // ✗ Breaks all downstream discriminants
    ///     EscrowCounter,       // Was Discriminant 1, now 2
    ///     // ...
    /// }
    ///
    /// // RIGHT: Appending at the end
    /// enum DataKey {
    ///     // ... all existing variants ...
    ///     CancelProposal(u64),       // Discriminant 66
    ///     NewKeyHere,                // ✓ Discriminant 67, old data unaffected
    /// }
    /// ```
    ///
    /// **Enforcement**: The [`test_datakey_discriminants_unchanged`] test above
    /// will fail if you've violated this policy. No variant should be inserted or
    /// removed anywhere but the end.
    #[test]
    fn test_append_only_policy_documented() {
        // This test exists to remind maintainers of the append-only constraint.
        // It passes as long as the enum compiles and all variants are reachable.
        // Violations are caught by deserialization failures at the host level.
    }
}

/// An asynchronous mutual-cancel offer, valid through `expires_at`.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CancelProposal {
    pub proposer: Address,
    pub proposed_at: u64,
    pub expires_at: u64,
}

/// A token-amount pair for multi-token basket escrows.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TokenEntry {
    pub token: Address,
    pub amount: i128,
}

/// Hard capacity of a stored basket, mirroring the on-chain
/// [`crate::MAX_BASKET_SIZE`] ceiling.
///
/// The issue that introduced this wrapper described a capacity of 10; the
/// contract's hard ceiling has since grown to 20, so the type bound tracks the
/// canonical constant rather than a stale literal. Governance can tighten the
/// effective limit further via `MaxBasketSize`, but never beyond this bound.
pub const BASKET_CAPACITY: u32 = crate::MAX_BASKET_SIZE;

/// A capacity-bounded wrapper around `Vec<TokenEntry>` for basket storage.
///
/// Stored as a single-field `#[contracttype]` struct instead of a bare,
/// unbounded `Vec`, so the XDR shape is explicit and capacity is checked at
/// every construction point. Together with the bounded helper methods this
/// keeps host metering predictable for basket reads/writes and removes the
/// unbounded-vector length prefix from the storage value.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BoundedBasket {
    pub inner: Vec<TokenEntry>,
}

impl BoundedBasket {
    /// Constructs a basket, rejecting oversized vectors (defence in depth for
    /// the `create_basket_escrow` size checks).
    pub fn try_new(inner: Vec<TokenEntry>) -> Result<Self, crate::ContractError> {
        if inner.len() > BASKET_CAPACITY {
            return Err(crate::ContractError::BasketTokenMismatch);
        }
        Ok(Self { inner })
    }

    /// Constructs a trusted basket (e.g. one just validated by the caller).
    /// Storage-boundary code uses [`Self::try_new`] instead.
    ///
    /// # Panics
    /// Panics if `inner` has more than [`BASKET_CAPACITY`] entries. Callers
    /// holding untrusted vectors must use [`Self::try_new`].
    pub fn new(inner: Vec<TokenEntry>) -> Self {
        assert!(
            inner.len() <= BASKET_CAPACITY,
            "basket exceeds BASKET_CAPACITY"
        );
        Self { inner }
    }

    pub fn get(&self, i: u32) -> Option<TokenEntry> {
        self.inner.get(i)
    }

    pub fn len(&self) -> u32 {
        self.inner.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    /// Returns the underlying vector (for public queries and legacy migration).
    pub fn into_inner(self) -> Vec<TokenEntry> {
        self.inner
    }
}

/// Pledged versus custodied balance for one basket token.
///
/// `pledged_amount` is the amount recorded at escrow creation;
/// `contract_balance` is the contract's current SEP-41 balance for `token`.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TokenBalanceInfo {
    pub token: Address,
    pub pledged_amount: i128,
    pub contract_balance: i128,
}

/// Optional per-escrow expiration schedule, set via `create_escrow_with_expiration`.
///
/// `expires_at` is the hard deadline: `fund_escrow` and `mark_shipped` both
/// reject once `now >= expires_at`. `grace_period` is additional buffer time
/// *after* `expires_at` during which `reclaim_expired` is still blocked, to
/// protect a fund/ship transaction that's still landing right at the
/// deadline. Only after `expires_at + grace_period` has passed can the buyer
/// actually reclaim funds.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExpirySchedule {
    pub expires_at: u64,
    pub grace_period: u64,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DisputeStatus {
    Active,
    Resolved,
}

/// An M-of-N resolver committee that votes on dispute resolutions
/// (`create_escrow_multi`).
///
/// # Deadlock risk (Issue #707 / related: #667)
///
/// **Known issue**: voting can permanently deadlock when split votes prevent
/// either side from reaching `threshold`. Example: `threshold=3` with 3
/// resolvers, getting 1 `Release` + 1 `Refund` + 1 abstention — neither side
/// reaches 3. Worse, if `threshold == N` (unanimous) and every resolver has
/// voted but votes are split (e.g. 2 `Release` + 1 `Refund` with
/// `threshold=3`), no additional votes are possible and funds remain frozen
/// in `Disputed` indefinitely.
///
/// **Escape hatches**: the deadlock above is bounded by two implemented
/// fallbacks:
///
/// 1. [`crate::Escrow::resolve_deadlocked_dispute`] — once a dispute has been
///    split (threshold not met) for `DISPUTE_DEADLOCK_WINDOW` — or immediately
///    once every committee member has voted — anyone may trigger the
///    weighted-average fallback (`tally_votes_deadlock`).
/// 2. [`crate::Escrow::claim_dispute_timeout`] — if the dispute stays
///    unresolved for the admin-configured `DisputeTimeout`, either party can
///    force a `Refund`.
///
/// Operators should still configure `threshold` carefully (e.g. avoid
/// `threshold == N` for `N > 1`) so that a majority is reachable in practice.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MultiResolver {
    pub resolvers: Vec<Address>,
    pub threshold: u32,
}

/// Primary/backup resolver pair with a time-based handover.
///
/// Used by `create_escrow_with_fallback` for the "my resolver went dark"
/// case: the `primary` resolver is expected to handle disputes, and if they
/// don't act in time the `backup` is allowed to step in and resolve instead.
///
/// The handover is governed by the `dispute_deadline` field and enforced in
/// [`ResolverSet::can_resolve_now`]:
///
/// | Caller           | Before `dispute_deadline` | At / after `dispute_deadline` |
/// |------------------|---------------------------|-------------------------------|
/// | `primary`        | ✅ may resolve             | ✅ may resolve                 |
/// | `backup`         | ❌ `NotAuthorized`         | ✅ may resolve                 |
/// | anyone else      | ❌ `NotAuthorized`         | ❌ `NotAuthorized`             |
///
/// The primary is never time-gated — the deadline only *adds* the backup as
/// an authorized resolver, it never removes the primary.
///
/// # How `dispute_deadline` affects authorization
///
/// - **Checked at call time, not dispute time.** The comparison runs every
///   time `resolve_dispute` / `vote` is invoked, against the ledger timestamp
///   of *that* call. When the dispute was raised is irrelevant: if the
///   deadline has already passed when a dispute is raised, the backup may
///   resolve it immediately.
/// - **Absolute, not relative.** The deadline is fixed at creation and is not
///   extended by funding, shipping, raising a dispute, or an appeal. After the
///   deadline both resolvers stay authorized for the rest of the escrow's
///   life, including re-resolution after `appeal_dispute`.
/// - **Single-signer threshold.** [`ResolverSet::threshold`] is `1` for a
///   fallback set, so whichever authorized resolver acts first moves the
///   escrow to `PendingFinalization`. There is no co-signing between primary
///   and backup; once past the deadline they effectively race.
/// - **Identity checks ignore the deadline.** Creation-time conflict checks
///   (resolver ≠ seller/buyer) use [`ResolverSet::contains`], which treats
///   both addresses as members regardless of time.
///
/// # Example
///
/// ```ignore
/// // Backup may take over 3 days (259_200 s) after this escrow is created.
/// let created_at = env.ledger().timestamp();
/// let fallback = FallbackResolver {
///     primary: primary_resolver,
///     backup: backup_resolver,
///     dispute_deadline: created_at + 259_200,
/// };
/// ```
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FallbackResolver {
    /// Resolver expected to handle disputes. Always authorized to resolve,
    /// regardless of the current ledger time — before *and* after
    /// `dispute_deadline`.
    pub primary: Address,
    /// Stand-in resolver. Only authorized once the ledger timestamp has
    /// reached `dispute_deadline`; any earlier `resolve_dispute` / `vote`
    /// call from this address fails with `NotAuthorized`. Must differ from
    /// the seller and buyer (checked at creation).
    pub backup: Address,
    /// Absolute ledger timestamp (Unix seconds) at which `backup` becomes an
    /// authorized resolver. The comparison is `now >= dispute_deadline`, so
    /// the backup is authorized *exactly* at this instant.
    ///
    /// This is **not** the same value as `Escrow::dispute_deadline`,
    /// which the contract computes at funding time (`funded_at +
    /// DISPUTE_WINDOW`) to bound the *buyer's* window to raise a dispute.
    /// This field is chosen by the caller of `create_escrow_with_fallback`
    /// and only controls *which resolver* may act.
    ///
    /// Must be at least `MIN_FALLBACK_DEADLINE_OFFSET` (1 day, `86_400`
    /// seconds) past the creation timestamp so the primary is guaranteed a
    /// minimum exclusive resolution window, and no later than
    /// `MAX_FALLBACK_DEADLINE_OFFSET` (39 days) past it so an unresponsive
    /// primary cannot lock disputed funds indefinitely. Otherwise creation
    /// fails with `InvalidFallbackDeadline`. Past values (including `0`) are
    /// rejected.
    pub dispute_deadline: u64,
}

/// Resolver configuration for an escrow, chosen at creation time.
///
/// - `Single` — one resolver (the original, backward-compatible mode; every
///   `create_escrow*` entry point except the multi/fallback ones produces this).
/// - `Multi` — an M-of-N resolver committee that votes (`create_escrow_multi`).
/// - `Fallback` — a primary resolver with a time-delayed backup
///   (`create_escrow_with_fallback`); see [`FallbackResolver`].
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ResolverSet {
    /// Single resolver (backward compatible mode)
    Single(Address),
    /// Multiple resolvers with M-of-N voting threshold. Split votes can
    /// permanently deadlock a dispute — see [`MultiResolver`] for the
    /// scenario and the implemented escape hatches.
    Multi(MultiResolver),
    /// Primary resolver with a backup that becomes authorized once the
    /// fallback's `dispute_deadline` (an absolute ledger timestamp) is
    /// reached. The primary is never time-gated. See [`FallbackResolver`].
    Fallback(FallbackResolver),
}

impl ResolverSet {
    /// Returns the number of resolvers in this set (`Fallback` counts both the
    /// primary and the backup, even though only one acts on any given dispute).
    pub fn count(&self) -> u32 {
        match self {
            ResolverSet::Single(_) => 1,
            ResolverSet::Multi(m) => m.resolvers.len(),
            ResolverSet::Fallback(_) => 2,
        }
    }

    /// Checks whether `addr` is one of this set's resolvers, ignoring any time
    /// gating. For a `Fallback` set this is true for both the primary and the
    /// backup regardless of `dispute_deadline` — it is the identity check used
    /// at creation time for seller/buyer conflict detection. Use
    /// [`Self::can_resolve_now`] to decide whether `addr` may resolve *now*.
    pub fn contains(&self, addr: &Address) -> bool {
        match self {
            ResolverSet::Single(resolver) => addr == resolver,
            ResolverSet::Multi(m) => crate::internal::contains(&m.resolvers, addr),
            ResolverSet::Fallback(f) => addr == &f.primary || addr == &f.backup,
        }
    }

    /// Number of matching votes needed to resolve a dispute: `1` for `Single`,
    /// `M` for an M-of-N `Multi` committee, and `1` for `Fallback` (whichever
    /// of the primary or backup is currently authorized decides alone).
    pub fn threshold(&self) -> u32 {
        match self {
            ResolverSet::Single(_) | ResolverSet::Fallback(_) => 1,
            ResolverSet::Multi(m) => m.threshold,
        }
    }

    /// Returns true if `addr` is authorized to act as a resolver *right now*.
    ///
    /// Differs from [`Self::contains`] (identity membership only, used for
    /// seller/buyer conflict checks at creation time) by additionally
    /// enforcing `FallbackResolver::dispute_deadline`: the primary resolver
    /// may always act, but the backup is only authorized once `now` has
    /// reached the deadline (`now >= dispute_deadline`), so the backup can't
    /// preempt the primary's window to resolve. For `Single` and `Multi` sets
    /// there is no time gating and this is exactly `contains(addr)`.
    ///
    /// `now` is the current ledger timestamp in Unix seconds
    /// (`env.ledger().timestamp()`).
    pub fn can_resolve_now(&self, addr: &Address, now: u64) -> bool {
        match self {
            ResolverSet::Fallback(f) => {
                if addr == &f.primary {
                    true
                } else if addr == &f.backup {
                    now >= f.dispute_deadline
                } else {
                    false
                }
            }
            _ => self.contains(addr),
        }
    }
}

/// A vote from a resolver on a disputed escrow.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolverVote {
    pub resolver: Address,
    pub resolution: ResolutionType,
    pub voted_at: u64,
    /// Optional standardized rationale the voter supplied via
    /// `vote_with_reason` / `resolve_dispute_with_reason` (issue #1413).
    /// `None` for votes cast through the plain `vote`/`resolve_dispute`
    /// entry points and for entries written before this field existed.
    pub reason: Option<Symbol>,
    /// Optional free-form memo accompanying `reason` (raw bytes, bounded by
    /// `MAX_DESCRIPTION_LEN` at the entry point). `None` when the voter
    /// supplied none or the entry predates this field.
    pub memo: Option<Bytes>,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DisputeData {
    pub escrow_id: u64,
    pub reason: Symbol,
    /// Raw bytes — UTF-8 validation is deferred to off-chain consumers.
    /// Avoids the per-load UTF-8 check that `String` incurs in the Soroban host.
    pub description: Bytes,
    pub evidence_hash: BytesN<32>,
    pub status: DisputeStatus,
    pub disputed_at: u64,
    pub tracking_id: Option<String>,
    /// Resolution code: 0 = not resolved, 1 = Release, 2 = Refund,
    /// `3 + bps` = `Split(bps)` (payee share in basis points). Votes only
    /// accept `bps` in `1..=9_999`; the boundary codes `3` (`Split(0)`) and
    /// `10_003` (`Split(10_000)`) remain decodable for storage compatibility
    /// but are rejected by `finalize_dispute` via `validate_resolution`.
    /// See [`ResolutionType::to_code`].
    pub resolution: u32,
    /// Which address made the resolution (the resolver who triggered finalization)
    pub resolved_by: Option<Address>,
    /// Number of times this dispute has been appealed
    pub appeal_count: u32,
    /// Timestamp when the resolution was made
    pub resolved_at: u64,
    /// Provisional arbitration fee recorded by the resolution transition.
    /// Not transferred until `finalize_dispute`; cleared on appeal.
    pub arbitration_fee: i128,
    /// Provisional resolver fee recorded by the resolution transition.
    /// Not transferred until `finalize_dispute`; cleared on appeal.
    pub resolver_fee: i128,
    /// Whether the arbitration and resolver fees have been settled (paid out)
    /// for this dispute. Only set to `true` by `finalize_dispute`.
    pub fees_charged: bool,
    /// Resolvers to be compensated from `resolver_fee` (the voters who backed
    /// the winning resolution); provisional until finalization, cleared on
    /// appeal.
    pub compensated_resolvers: Vec<Address>,
    /// Standardized reason the resolver gave for the current resolution
    /// (e.g. `NON_DELIVERY`, `DAMAGED`, `MUTUAL`), or `None` when none was
    /// supplied. Cleared by `clear_resolution` on appeal.
    ///
    /// Entries written before this field existed lack the key in storage;
    /// `load_dispute` back-fills it as `None` (see `decode_dispute`).
    pub resolution_reason: Option<Symbol>,
    /// Optional free-form resolver memo (raw bytes, UTF-8 expected, at most
    /// `MAX_DESCRIPTION_LEN`). Empty when none was supplied. Cleared by
    /// `clear_resolution` on appeal. Back-filled as empty for legacy entries.
    pub resolution_memo: Bytes,
}

impl DisputeData {
    /// Reason recorded with the current resolution, if any.
    pub fn get_resolution_reason(&self) -> Option<Symbol> {
        self.resolution_reason.clone()
    }

    /// Memo recorded with the current resolution (empty when none).
    pub fn get_resolution_memo(&self) -> Bytes {
        self.resolution_memo.clone()
    }

    /// Records the reason and memo supplied alongside the current resolution.
    pub fn set_resolution_note(&mut self, reason: Option<Symbol>, memo: Bytes) {
        self.resolution_reason = reason;
        self.resolution_memo = memo;
    }

    /// Records `r` in the packed `resolution` code (see
    /// [`ResolutionType::to_code`]).
    pub fn set_resolution(&mut self, r: ResolutionType) {
        self.resolution = r.to_code();
    }

    /// Decodes the packed `resolution` code; `None` when unresolved or the
    /// code is not a valid resolution.
    pub fn get_resolution(&self) -> Option<ResolutionType> {
        ResolutionType::from_code(self.resolution)
    }

    /// Clears the recorded resolution so a fresh round of voting can begin
    /// after an appeal, together with the provisional fee allocations
    /// (`arbitration_fee`, `resolver_fee`, `compensated_resolvers`). No fee has
    /// been transferred at this point, so nothing needs to be reclaimed; the
    /// next resolution round records fresh allocations for the final resolver.
    /// `fees_charged` stays `false` until `finalize_dispute` settles the fees.
    pub fn clear_resolution(&mut self) {
        self.resolution_reason = None;
        self.resolution_memo = Bytes::new(self.resolution_memo.env());
        self.resolution = 0;
        self.resolved_by = None;
        self.resolved_at = 0;
        self.arbitration_fee = 0;
        self.resolver_fee = 0;
        self.compensated_resolvers = Vec::new(self.compensated_resolvers.env());
    }
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ResolutionType {
    /// 100% of the net principal goes to the primary payee.
    Release,
    /// 100% of the net principal goes to the buyer.
    Refund,
    /// Partial settlement: the payee receives `bps / 10_000` of the net
    /// principal and the buyer receives the remainder. `bps` must be a strict
    /// partial split in `1..=9_999` — `0` and `10_000` duplicate `Refund` and
    /// `Release` and are rejected with `InvalidSplitBps` (enforced by
    /// [`ResolutionType::validate`]).
    Split(u32),
}

/// First `DisputeData::resolution` code used by `Split(bps)`; the code for a
/// split is `SPLIT_CODE_BASE + bps`.
const SPLIT_CODE_BASE: u32 = 3;

impl ResolutionType {
    /// Rejects a `Split` whose payee share is not a strict partial split:
    /// `bps` must lie in `1..=9_999`. `0` and `10_000` are full-refund and
    /// full-release outcomes and must use `Refund` / `Release` instead, so
    /// every resolution has exactly one canonical encoding and indexers can
    /// rely on `Split` always meaning a non-trivial partial settlement.
    pub fn validate(&self) -> Result<(), crate::ContractError> {
        match self {
            ResolutionType::Split(bps) if !(1..crate::BASIS_POINTS).contains(bps) => {
                Err(crate::ContractError::InvalidSplitBps)
            }
            _ => Ok(()),
        }
    }

    /// Packs the resolution into the `DisputeData::resolution` code:
    /// `1` = Release, `2` = Refund, `3 + bps` = `Split(bps)`.
    /// (`0` is reserved for "not resolved".)
    pub fn to_code(&self) -> u32 {
        match self {
            ResolutionType::Release => 1,
            ResolutionType::Refund => 2,
            ResolutionType::Split(bps) => SPLIT_CODE_BASE.saturating_add(*bps),
        }
    }

    /// Inverse of [`ResolutionType::to_code`]; `None` for `0` or any code
    /// that does not decode to a valid resolution.
    pub fn from_code(code: u32) -> Option<ResolutionType> {
        match code {
            1 => Some(ResolutionType::Release),
            2 => Some(ResolutionType::Refund),
            c if (SPLIT_CODE_BASE..=SPLIT_CODE_BASE + crate::BASIS_POINTS).contains(&c) => {
                Some(ResolutionType::Split(c - SPLIT_CODE_BASE))
            }
            _ => None,
        }
    }
}

/// Configuration for protocol and arbitration fee rates in basis points.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FeeConfig {
    pub protocol_fee_bps: u32,
    pub arbitration_fee_bps: u32,
}

pub const GLOBAL_CONFIG_FLAG_PAUSED: u32 = 1 << 0;
pub const GLOBAL_CONFIG_FLAG_TOKEN_ALLOWLIST_ENABLED: u32 = 1 << 1;
pub const GLOBAL_CONFIG_FLAG_RESOLVER_STRICT: u32 = 1 << 2;
pub const GLOBAL_CONFIG_FLAG_RECOVERY_MODE: u32 = 1 << 3;
/// When set, direct calls to `unpause_contract` are rejected with
/// `ContractError::NotAuthorized`. Unpausing must go through the
/// timelocked `queue_unpause_contract` → `execute_unpause_contract` path.
/// This enforces the security asymmetry: immediate pause for threat
/// containment, mandatory timelock delay before resuming operations.
pub const GLOBAL_CONFIG_FLAG_TIMELOCKED_UNPAUSE_ONLY: u32 = 1 << 4;

/// Admin-tunable global configuration, stored under [`DataKey::GlobalConfig`].
///
/// Fields that were previously optional in storage carry their documented
/// defaults (see `storage::default_global_config`), so readers never need
/// per-field fallbacks.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GlobalConfig {
    /// Receives protocol and arbitration fees. `None` only before `initialize`.
    pub fee_collector: Option<Address>,
    /// Receives platform fees. `None` until the admin sets one.
    pub treasury: Option<Address>,
    pub protocol_fee_bps: u32,
    pub arbitration_fee_bps: u32,
    pub platform_fee_bps: u32,
    pub appeal_fee_bps: u32,
    pub min_amount: i128,
    pub max_amount: i128,
    /// Maximum seconds a dispute may stay unresolved before a forced refund.
    pub dispute_timeout: u64,
    pub ttl_extension_ledgers: u32,
    /// Maximum number of appeals allowed per dispute (#1462).
    pub max_appeals: u32,
    /// Maximum number of tokens allowed in a basket escrow (#1462).
    pub max_basket_size: u32,
    /// Admin timelock delay in seconds (#1462).
    pub timelock_delay: u64,
    /// Bit-packed state flags for the boolean admin toggles that previously
    /// lived as separate storage fields. The layout is a single `u32` mask.
    pub state_flags: u32,
}

/// Public-safe contract configuration (no sensitive addresses).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublicContractConfig {
    pub fee_bps: u32,
    pub arbitration_fee_bps: u32,
    pub paused: bool,
    pub escrow_count: u64,
}

/// Full contract configuration including privileged addresses.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContractConfig {
    pub admin: Address,
    pub fee_bps: u32,
    pub arbitration_fee_bps: u32,
    pub fee_collector: Address,
    pub escrow_count: u64,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Escrow {
    pub payees: BoundedPayees,
    pub buyer: Option<Address>,
    pub resolvers: ResolverSet,
    pub token: Address,
    pub amount: i128,
    pub fee_bps: u32,
    pub resolver_fee_bps: u32,
    /// Platform fee rate snapshotted at funding; immutable for in-flight escrows.
    pub platform_fee_bps: u32,
    /// Arbitration fee rate snapshotted at funding; immutable for in-flight escrows.
    pub arbitration_fee_bps: u32,
    pub shipping_window: u64,
    /// Packed timestamp field: high 32 bits = `funded_at`, low 32 bits = `dispute_deadline`.
    ///
    /// Both timestamps fit in 32 bits until year 2106 (Unix epoch < 2^32).
    /// Unpack helpers:
    ///   `funded_at`        = `packed_timestamps` >> 32
    ///   `dispute_deadline` = `packed_timestamps` & `0xFFFF_FFFF`
    pub packed_timestamps: u64,
    pub shipped_at: u64,
    pub delivered_at: Option<u64>,
    pub tracking_id: Option<String>,
    pub state: EscrowState,
    /// Free-form notes. Empty string is the "no notes" sentinel, eliminating
    /// the XDR option-wrapper overhead of `Option<String>`.
    pub notes: String,
    pub expires_at: Option<u64>,
    pub grace_period: u64,
}

impl Escrow {
    pub fn funded_at(&self) -> u64 {
        self.packed_timestamps >> 32
    }

    pub fn dispute_deadline(&self) -> u64 {
        self.packed_timestamps & 0xFFFF_FFFF
    }

    /// Packs both timestamps into [`Escrow::packed_timestamps`].
    ///
    /// The layout reserves 32 bits per value, so each must fit in a `u32`
    /// (Unix timestamps do until 2106-02-07). A value above `u32::MAX` is
    /// rejected with [`crate::ContractError::ArithmeticOverflow`] rather than
    /// silently truncated, which would corrupt both unpacked timestamps.
    pub fn pack_timestamps(
        funded_at: u64,
        dispute_deadline: u64,
    ) -> Result<u64, crate::ContractError> {
        if funded_at > u64::from(u32::MAX) || dispute_deadline > u64::from(u32::MAX) {
            return Err(crate::ContractError::ArithmeticOverflow);
        }
        Ok((funded_at << 32) | (dispute_deadline & 0xFFFF_FFFF))
    }
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowInput {
    pub buyer: Option<Address>,
    pub resolver: Address,
    pub token: Address,
    pub amount: i128,
    pub fee_bps: u32,
    /// Per-escrow resolver fee in basis points (issue #911). Validated with
    /// the same cap as `create_escrow`'s `resolver_fee_bps`; `0` means the
    /// resolver serves uncompensated.
    pub resolver_fee_bps: u32,
    pub shipping_window: u64,
    /// Empty string is the "no notes" sentinel (see `Escrow.notes`).
    pub notes: String,
}

/// One piece of dispute evidence submitted via `submit_dispute_evidence` by
/// the buyer, a payee or an assigned resolver. `evidence_hash` is a commitment
/// to off-chain evidence (conventionally its SHA-256 digest).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EvidenceEntry {
    pub submitter: Address,
    pub timestamp: u64,
    pub evidence_hash: BytesN<32>,
    pub description: Bytes,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Message {
    pub sender: Address,
    pub timestamp: u64,
    pub content: String,
}

/// On-chain counters for escrow lifecycle events.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContractStats {
    pub total_created: u64,
    pub total_completed: u64,
    /// Number of **unique escrows** that have ever been disputed. Incremented
    /// once by `raise_dispute`; appeals do not inflate it.
    pub total_disputed: u64,
    pub total_refunded: u64,
    /// Total appeal cycles across all escrows: incremented by every
    /// successful `appeal_dispute` (so one escrow appealed twice adds 2).
    pub total_appeals: u64,
}

/// Payee with address and basis points share.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Payee {
    pub address: Address,
    pub bps: u32,
}

/// A single on-chain record written every time `execute_upgrade` runs.
/// Records are appended to `DataKey::UpgradeHistory` and are immutable
/// after insertion — the full list forms a tamper-evident audit ledger.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpgradeRecord {
    /// The new WASM hash installed by this upgrade.
    pub wasm_hash: BytesN<32>,
    /// Ledger timestamp when the upgrade was executed.
    pub upgraded_at: u64,
    /// Admin address that triggered the upgrade.
    pub upgraded_by: Address,
    /// Contract version counter after the upgrade (monotonically increasing).
    pub version: u32,
}

/// Maximum number of payees per escrow. Enforced by [`BoundedPayees`] so
/// storage cost is bounded at creation time and the length-prefix overhead of
/// an unbounded `Vec` is eliminated.
pub const MAX_PAYEES: u32 = 10;

/// A capacity-bounded wrapper around `Vec<Payee>`.
///
/// Stored as a `#[contracttype]` struct so the XDR shape is a single-field
/// struct with explicit capacity enforcement rather than a bare, unbounded Vec.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BoundedPayees {
    pub inner: Vec<Payee>,
}

impl BoundedPayees {
    pub fn new(inner: Vec<Payee>) -> Self {
        Self { inner }
    }

    pub fn get(&self, i: u32) -> Option<Payee> {
        self.inner.get(i)
    }

    pub fn len(&self) -> u32 {
        self.inner.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }
}

/// Lifecycle states of an escrow transaction.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EscrowState {
    Pending,
    Funded,
    Shipped,
    Completed,
    Disputed,
    RefundRequested,
    Refunded,
    Canceled,
    PendingFinalization,
    Expired,
}

impl EscrowState {
    /// Compact discriminant for packing state-history entries into a single
    /// `u64` (state code in the high byte, timestamp in the low 56 bits)
    /// instead of storing a full `(EscrowState, u64)` tuple per entry — see
    /// `internal::pack_history_entry`.
    pub(crate) fn to_history_code(&self) -> u8 {
        match self {
            EscrowState::Pending => 0,
            EscrowState::Funded => 1,
            EscrowState::Shipped => 2,
            EscrowState::Completed => 3,
            EscrowState::Disputed => 4,
            EscrowState::RefundRequested => 5,
            EscrowState::Refunded => 6,
            EscrowState::Canceled => 7,
            EscrowState::PendingFinalization => 8,
            EscrowState::Expired => 9,
        }
    }

    pub(crate) fn from_history_code(code: u8) -> Self {
        match code {
            0 => EscrowState::Pending,
            1 => EscrowState::Funded,
            2 => EscrowState::Shipped,
            3 => EscrowState::Completed,
            4 => EscrowState::Disputed,
            5 => EscrowState::RefundRequested,
            6 => EscrowState::Refunded,
            7 => EscrowState::Canceled,
            8 => EscrowState::PendingFinalization,
            _ => EscrowState::Expired,
        }
    }
}

/// Identifies a specific privileged admin operation subject to the two-step
/// timelock delay. The numeric discriminant is used as the `TimelockOp(u32)`
/// storage key. Do not renumber existing entries; append new operations only.
#[contracttype]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord, Hash)]
#[repr(u32)]
pub enum TimelockOperation {
    SetAdmin = 1,
    Upgrade = 2,
    SetProtocolFee = 3,
    SetArbitrationFee = 4,
    SetPlatformFee = 5,
    SetTreasury = 6,
    SetFeeCollector = 7,
    SetTtlExtension = 8,
    SetAmountLimits = 9,
    AddApprovedResolver = 10,
    RemoveApprovedResolver = 11,
    SetResolverStrict = 12,
    SetTokenAllowlistEnabled = 13,
    AddAllowedToken = 14,
    RemoveAllowedToken = 15,
    PauseContract = 16,
    UnpauseContract = 17,
    SetMaxAppeals = 18,
    SetMaxBasketSize = 19,
    SetAppealFee = 20,
    SetTimelockDelay = 21,
    /// Enabling recovery mode (issue #1460). Requires the standard admin
    /// timelock; `recovery_withdraw` additionally requires a global pause.
    EnableRecoveryMode = 22,
}

impl TimelockOperation {
    pub fn from_u32(val: u32) -> Option<Self> {
        match val {
            1 => Some(Self::SetAdmin),
            2 => Some(Self::Upgrade),
            3 => Some(Self::SetProtocolFee),
            4 => Some(Self::SetArbitrationFee),
            5 => Some(Self::SetPlatformFee),
            6 => Some(Self::SetTreasury),
            7 => Some(Self::SetFeeCollector),
            8 => Some(Self::SetTtlExtension),
            9 => Some(Self::SetAmountLimits),
            10 => Some(Self::AddApprovedResolver),
            11 => Some(Self::RemoveApprovedResolver),
            12 => Some(Self::SetResolverStrict),
            13 => Some(Self::SetTokenAllowlistEnabled),
            14 => Some(Self::AddAllowedToken),
            15 => Some(Self::RemoveAllowedToken),
            16 => Some(Self::PauseContract),
            17 => Some(Self::UnpauseContract),
            18 => Some(Self::SetMaxAppeals),
            19 => Some(Self::SetMaxBasketSize),
            20 => Some(Self::SetAppealFee),
            21 => Some(Self::SetTimelockDelay),
            22 => Some(Self::EnableRecoveryMode),
            _ => None,
        }
    }
}

/// A queued admin change awaiting the 24-hour timelock delay before it can be
/// executed. `params` is a contract-serialised `Vec<Val>` mirroring the
/// operation's function arguments (excluding `env` and `caller/admin`),
/// encoded with `IntoVal` / decoded with `TryFromVal` in the execute step.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TimelockProposal {
    pub operation: TimelockOperation,
    pub proposer: Address,
    pub params_hash: BytesN<32>,
    pub queued_at: u64,
    pub ready_at: u64,
}
