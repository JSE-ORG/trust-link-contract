use soroban_sdk::{Address, BytesN, Env, Vec};

use crate::types::{EvidenceEntry, Message, UpgradeRecord};
use crate::{
    ContractError, DataKey, EscrowData, FeeConfig, GlobalConfig, TimelockProposal,
    DEFAULT_APPEAL_FEE_BPS, DEFAULT_DISPUTE_TIMEOUT, DEFAULT_TTL_EXTENSION, MAX_ESCROW_AMOUNT,
    MIN_ESCROW_AMOUNT, TTL_THRESHOLD_DIVISOR,
};

// ============================================================================
// TTL CONSTANTS — documented here as the canonical reference.
//
// DEFAULT_TTL_EXTENSION (120_960 ledgers ≈ 13.7 days at 10 s/ledger) is the
// fallback used when no admin-configured value exists in instance storage.
// The threshold for triggering an extension is always set to
// `ext / TTL_THRESHOLD_DIVISOR` so that the key is kept alive as long as it
// continues to be accessed before crossing the configured threshold.
//
// Both instance and persistent entries use the same value so that all storage
// tiers expire on the same schedule.  Admins can override the value via
// `set_ttl_extension`.
// ============================================================================

/// Get the configured TTL extension from the contract, or use the default.
pub fn get_ttl_extension(env: &Env) -> u32 {
    read_global_config(env).ttl_extension_ledgers
}

// ── Global admin configuration ──────────────────────────────────────────────

/// Configuration a contract has before any admin setting is written. Each
/// value matches what the matching pre-v2 key fell back to when absent.
///
/// `min_amount`/`max_amount` here are the *defaults* taken from
/// [`MIN_ESCROW_AMOUNT`]/[`MAX_ESCROW_AMOUNT`]. Once written, the stored
/// `GlobalConfig` is the canonical source of the amount bounds — the constants
/// are not consulted during validation.
pub fn default_global_config() -> GlobalConfig {
    GlobalConfig {
        fee_collector: None,
        treasury: None,
        protocol_fee_bps: 0,
        arbitration_fee_bps: 0,
        platform_fee_bps: 0,
        appeal_fee_bps: DEFAULT_APPEAL_FEE_BPS,
        min_amount: MIN_ESCROW_AMOUNT,
        max_amount: MAX_ESCROW_AMOUNT,
        dispute_timeout: DEFAULT_DISPUTE_TIMEOUT,
        ttl_extension_ledgers: DEFAULT_TTL_EXTENSION,
        max_appeals: crate::MAX_APPEALS,
        max_basket_size: crate::MAX_BASKET_SIZE,
        timelock_delay: crate::admin::ADMIN_TIMELOCK_DELAY_SECONDS,
        state_flags: 0,
    }
}

/// Returns whether the contract has been initialized, checking both the
/// consolidated `GlobalConfig` entry and the legacy `Admin` key for
/// pre-migration deployments (issue #1494).
pub fn is_initialized(env: &Env) -> bool {
    let instance = env.storage().instance();
    instance.has(&DataKey::GlobalConfig) || instance.has(&DataKey::Admin)
}

/// Reads the global configuration in one storage access.
///
/// Falls back to assembling it from the pre-v2 per-setting keys for
/// contracts that were upgraded but have not yet run `migrate`; the first
/// write after that persists the combined entry.
pub fn read_global_config(env: &Env) -> GlobalConfig {
    env.storage()
        .instance()
        .get(&DataKey::GlobalConfig)
        .unwrap_or_else(|| read_legacy_global_config(env))
}

pub fn write_global_config(env: &Env, config: &GlobalConfig) {
    env.storage().instance().set(&DataKey::GlobalConfig, config);
}

/// Read-modify-write of the global configuration.
pub fn update_global_config(env: &Env, f: impl FnOnce(&mut GlobalConfig)) {
    let mut config = read_global_config(env);
    f(&mut config);
    write_global_config(env, &config);
}

/// Registered merchant discount in basis points (0 when unset).
pub fn merchant_fee_discount_bps(env: &Env, merchant: &Address) -> u32 {
    env.storage()
        .instance()
        .get(&crate::DataKey::MerchantFeeTier(merchant.clone()))
        .unwrap_or(0)
}

pub fn write_merchant_fee_tier(env: &Env, merchant: &Address, discount_bps: u32) {
    let key = crate::DataKey::MerchantFeeTier(merchant.clone());
    if discount_bps == 0 {
        env.storage().instance().remove(&key);
    } else {
        env.storage().instance().set(&key, &discount_bps);
    }
}

/// Fee collector required for settlement paths that accrue or move protocol fees.
pub fn require_fee_collector(env: &Env) -> Result<Address, ContractError> {
    read_global_config(env)
        .fee_collector
        .ok_or(ContractError::NotInitialized)
}

/// Treasury is optional; platform fees are skipped when unset.
pub fn get_treasury_address(env: &Env) -> Option<Address> {
    read_global_config(env).treasury
}

// ── Accumulated protocol fees (pull pattern) ────────────────────────────────

/// Returns the accumulated unclaimed protocol fees for `token`.
pub fn read_accumulated_fees(env: &Env, token: &Address) -> i128 {
    let legacy: i128 = env
        .storage()
        .instance()
        .get(&DataKey::AccumulatedFees(token.clone()))
        .unwrap_or(0);
    let active = read_global_config(env).fee_collector;
    if let Some(collector) = active {
        let attributed: i128 = env
            .storage()
            .persistent()
            .get(&DataKey::CollectorFees(collector, token.clone()))
            .unwrap_or(0);
        return legacy.checked_add(attributed).unwrap_or(legacy);
    }
    legacy
}

pub fn read_collector_fees(env: &Env, collector: &Address, token: &Address) -> i128 {
    let amount: i128 = env
        .storage()
        .persistent()
        .get(&DataKey::CollectorFees(collector.clone(), token.clone()))
        .unwrap_or(0);
    if amount > 0 {
        return amount;
    }

    let legacy: i128 = env
        .storage()
        .instance()
        .get(&DataKey::AccumulatedFees(token.clone()))
        .unwrap_or(0);
    if legacy > 0 {
        if let Some(active) = read_global_config(env).fee_collector {
            if active == *collector {
                return legacy;
            }
        }
    }
    0
}

/// Credits `amount` to `DataKey::AccumulatedFees(token)` for later pull
/// withdrawal by the configured fee collector.
pub fn add_accumulated_fee(env: &Env, token: &Address, amount: i128) -> Result<(), ContractError> {
    if amount <= 0 {
        return Ok(());
    }
    let collector = require_fee_collector(env)?;
    let key = DataKey::CollectorFees(collector, token.clone());
    let current: i128 = env.storage().persistent().get(&key).unwrap_or(0);
    let updated = current
        .checked_add(amount)
        .ok_or(ContractError::FeeCalculationOverflow)?;
    env.storage().persistent().set(&key, &updated);
    extend_ttl_for_key(env, &key);
    Ok(())
}

/// Atomically reads and zeroes out `DataKey::AccumulatedFees(token)`.
pub fn take_accumulated_fees(env: &Env, collector: &Address, token: &Address) -> i128 {
    let key = DataKey::CollectorFees(collector.clone(), token.clone());
    let mut amount: i128 = env.storage().persistent().get(&key).unwrap_or(0);
    if amount > 0 {
        env.storage().persistent().set(&key, &0i128);
        return amount;
    }

    let legacy_key = DataKey::AccumulatedFees(token.clone());
    amount = env.storage().instance().get(&legacy_key).unwrap_or(0);
    if amount > 0 {
        if let Some(active) = read_global_config(env).fee_collector {
            if active == *collector {
                env.storage().instance().set(&legacy_key, &0i128);
            } else {
                amount = 0;
            }
        } else {
            amount = 0;
        }
    }
    amount
}

pub fn add_arbitration_fee(
    env: &Env,
    token: &Address,
    amount: i128,
    escrow_id: u64,
) -> Result<(), ContractError> {
    if amount <= 0 {
        return Ok(());
    }
    let bucket = u32::try_from(escrow_id % u64::from(crate::COUNTER_SHARDS)).unwrap_or(0);
    let key = DataKey::ArbitrationFeeShard(token.clone(), bucket);
    let current: i128 = env.storage().persistent().get(&key).unwrap_or(0);
    let updated = current
        .checked_add(amount)
        .ok_or(ContractError::FeeCalculationOverflow)?;
    env.storage().persistent().set(&key, &updated);
    extend_ttl_for_key(env, &key);
    Ok(())
}

pub fn read_arbitration_fees(env: &Env, token: &Address) -> i128 {
    let mut total = 0i128;
    for bucket in 0..crate::COUNTER_SHARDS {
        let key = DataKey::ArbitrationFeeShard(token.clone(), bucket);
        let amount: i128 = env.storage().persistent().get(&key).unwrap_or(0);
        total = total.checked_add(amount).unwrap_or(i128::MAX);
    }
    total
}

/// Pre-v2 keys whose values now live in [`GlobalConfig`].
fn legacy_global_config_keys() -> [DataKey; 16] {
    [
        DataKey::FeeCollector,
        DataKey::Treasury,
        DataKey::FeeConfig,
        DataKey::PlatformFeeBps,
        DataKey::AppealFeeBps,
        DataKey::MinAmount,
        DataKey::MaxAmount,
        DataKey::DisputeTimeout,
        DataKey::TtlExtensionLedgers,
        DataKey::Paused,
        DataKey::TokenAllowlistEnabled,
        DataKey::ResolverStrict,
        DataKey::RecoveryMode,
        DataKey::MaxAppeals,
        DataKey::MaxBasketSize,
        DataKey::AdminTimelockDelay,
    ]
}

fn read_legacy_global_config(env: &Env) -> GlobalConfig {
    let storage = env.storage().instance();
    let defaults = default_global_config();
    let fees: Option<FeeConfig> = storage.get(&DataKey::FeeConfig);
    let paused = storage
        .get(&DataKey::Paused)
        .unwrap_or(defaults.state_flags & crate::types::GLOBAL_CONFIG_FLAG_PAUSED != 0);
    let token_allowlist_enabled = storage.get(&DataKey::TokenAllowlistEnabled).unwrap_or(
        defaults.state_flags & crate::types::GLOBAL_CONFIG_FLAG_TOKEN_ALLOWLIST_ENABLED != 0,
    );
    let resolver_strict = storage
        .get(&DataKey::ResolverStrict)
        .unwrap_or(defaults.state_flags & crate::types::GLOBAL_CONFIG_FLAG_RESOLVER_STRICT != 0);
    let recovery_mode = storage
        .get(&DataKey::RecoveryMode)
        .unwrap_or(defaults.state_flags & crate::types::GLOBAL_CONFIG_FLAG_RECOVERY_MODE != 0);

    let mut state_flags = 0u32;
    if paused {
        state_flags |= crate::types::GLOBAL_CONFIG_FLAG_PAUSED;
    }
    if token_allowlist_enabled {
        state_flags |= crate::types::GLOBAL_CONFIG_FLAG_TOKEN_ALLOWLIST_ENABLED;
    }
    if resolver_strict {
        state_flags |= crate::types::GLOBAL_CONFIG_FLAG_RESOLVER_STRICT;
    }
    if recovery_mode {
        state_flags |= crate::types::GLOBAL_CONFIG_FLAG_RECOVERY_MODE;
    }

    GlobalConfig {
        fee_collector: storage.get(&DataKey::FeeCollector),
        treasury: storage.get(&DataKey::Treasury),
        protocol_fee_bps: fees.as_ref().map_or(0, |f| f.protocol_fee_bps),
        arbitration_fee_bps: fees.map_or(0, |f| f.arbitration_fee_bps),
        platform_fee_bps: storage
            .get(&DataKey::PlatformFeeBps)
            .unwrap_or(defaults.platform_fee_bps),
        appeal_fee_bps: storage
            .get(&DataKey::AppealFeeBps)
            .unwrap_or(defaults.appeal_fee_bps),
        min_amount: storage
            .get(&DataKey::MinAmount)
            .unwrap_or(defaults.min_amount),
        max_amount: storage
            .get(&DataKey::MaxAmount)
            .unwrap_or(defaults.max_amount),
        dispute_timeout: storage
            .get(&DataKey::DisputeTimeout)
            .unwrap_or(defaults.dispute_timeout),
        ttl_extension_ledgers: storage
            .get(&DataKey::TtlExtensionLedgers)
            .unwrap_or(defaults.ttl_extension_ledgers),
        max_appeals: storage
            .get(&DataKey::MaxAppeals)
            .unwrap_or(defaults.max_appeals),
        max_basket_size: storage
            .get(&DataKey::MaxBasketSize)
            .unwrap_or(defaults.max_basket_size),
        timelock_delay: storage
            .get(&DataKey::AdminTimelockDelay)
            .unwrap_or(defaults.timelock_delay),
        state_flags,
    }
}

/// v1 -> v2 migration step: folds the per-setting keys into a single
/// [`DataKey::GlobalConfig`] entry and deletes them. If `GlobalConfig`
/// already exists (a setter ran after the upgrade), it is authoritative and
/// the stale legacy keys are just removed.
pub fn migrate_legacy_global_config(env: &Env) {
    let config = read_global_config(env);
    write_global_config(env, &config);
    let storage = env.storage().instance();
    for key in legacy_global_config_keys() {
        storage.remove(&key);
    }
}

/// Extend the instance-storage TTL.
///
/// Called on every public entry point so the singleton configuration keys
/// (Admin, `FeeConfig`, `EscrowCounter`, etc.) never expire between interactions.
pub fn extend_instance_ttl(env: &Env) {
    let ext = get_ttl_extension(env);
    env.storage()
        .instance()
        .extend_ttl(ext / TTL_THRESHOLD_DIVISOR, ext);
}

/// Helper to extend TTL on a persistent storage key.
fn extend_ttl_for_key(env: &Env, key: &DataKey) {
    let ext = get_ttl_extension(env);
    env.storage()
        .persistent()
        .extend_ttl(key, ext / TTL_THRESHOLD_DIVISOR, ext);
}

// ── Messages, stored one-per-key for true pagination ────────────────────────

/// Number of messages stored for `escrow_id`.
///
/// Falls back to the pre-paging `Messages(escrow_id)` vector's length for
/// contracts written before paging existed.
pub fn read_message_count(env: &Env, escrow_id: u64) -> u32 {
    let key = DataKey::MessageCount(escrow_id);
    let count: u32 = env.storage().persistent().get(&key).unwrap_or(0);
    if count == 0 {
        let legacy_key = DataKey::Messages(escrow_id);
        if let Some(legacy) = env
            .storage()
            .persistent()
            .get::<DataKey, Vec<Message>>(&legacy_key)
        {
            return legacy.len();
        }
    }
    count
}

/// Reads the single message stored at `Message(escrow_id, index)`, if any.
/// This is the targeted read that makes `get_messages` pagination cheap: only
/// the requested page's slots are deserialised, never the full thread.
pub fn read_message_at(env: &Env, escrow_id: u64, index: u32) -> Option<Message> {
    let key = DataKey::Message(escrow_id, index);
    if let Some(message) = env.storage().persistent().get::<DataKey, Message>(&key) {
        extend_ttl_for_key(env, &key);
        return Some(message);
    }
    // Backward compatibility with the monolithic layout.
    let legacy_key = DataKey::Messages(escrow_id);
    env.storage()
        .persistent()
        .get::<DataKey, Vec<Message>>(&legacy_key)
        .and_then(|legacy| legacy.get(index))
}

/// Appends `message` as the next indexed entry for `escrow_id`, rejecting once
/// `cap` messages already exist. Only the new key and the count are written.
pub fn append_message(
    env: &Env,
    escrow_id: u64,
    message: &Message,
    cap: u32,
) -> Result<(), ContractError> {
    migrate_legacy_messages(env, escrow_id);
    let count_key = DataKey::MessageCount(escrow_id);
    let count: u32 = env.storage().persistent().get(&count_key).unwrap_or(0);
    if count >= cap {
        return Err(ContractError::TooManyMessages);
    }
    let key = DataKey::Message(escrow_id, count);
    env.storage().persistent().set(&key, message);
    extend_ttl_for_key(env, &key);
    env.storage().persistent().set(&count_key, &(count + 1));
    extend_ttl_for_key(env, &count_key);
    Ok(())
}

// ── Dispute evidence log ────────────────────────────────────────────────────
//
// Evidence is namespaced per appeal round (issue #1417): round 0 lives under
// the legacy `DataKey::EvidenceLog(escrow_id)` key so entries written before
// the upgrade remain readable, and each later round `r >= 1` lives under
// `DataKey::EvidenceLogRound(escrow_id, r)`. `MAX_EVIDENCE_ENTRIES` therefore
// applies *per round*, so appealing a dispute always reopens the full evidence
// budget for the new round while the total stays bounded by
// `(appeal_count + 1) * MAX_EVIDENCE_ENTRIES`.

/// Storage key holding the evidence log for `round`. Round 0 uses the
/// pre-existing `EvidenceLog` key; rounds `>= 1` use `EvidenceLogRound`.
fn evidence_key(escrow_id: u64, round: u32) -> DataKey {
    if round == 0 {
        DataKey::EvidenceLog(escrow_id)
    } else {
        DataKey::EvidenceLogRound(escrow_id, round)
    }
}

/// Reads the evidence log for `escrow_id` round 0 (empty if nothing was
/// submitted). Use [`read_evidence_round`] / the dispute queries for the
/// multi-round view.
pub fn read_evidence_log(env: &Env, escrow_id: u64) -> Vec<EvidenceEntry> {
    env.storage()
        .persistent()
        .get(&DataKey::EvidenceLog(escrow_id))
        .unwrap_or(Vec::new(env))
}

/// Reads the evidence entries submitted during appeal `round` of the dispute
/// on `escrow_id` (empty when the round has no entries or does not exist).
pub fn read_evidence_round(env: &Env, escrow_id: u64, round: u32) -> Vec<EvidenceEntry> {
    env.storage()
        .persistent()
        .get(&evidence_key(escrow_id, round))
        .unwrap_or(Vec::new(env))
}

/// Appends `entry` to the evidence log of appeal `round` for `escrow_id`,
/// rejecting with `EvidenceLimitReached` once that round already holds `cap`
/// entries. Returns the new number of entries *in that round*.
///
/// `DataKey::EvidenceCount(escrow_id)` is maintained as the *total* entry
/// count across all rounds: it is only missing for logs written before the
/// count key existed, in which case no round `>= 1` log can exist either (every
/// namespaced append writes the count), so the round-0 length is the correct
/// total.
pub fn append_evidence_round(
    env: &Env,
    escrow_id: u64,
    round: u32,
    entry: &EvidenceEntry,
    cap: u32,
) -> Result<u32, ContractError> {
    let key = evidence_key(escrow_id, round);
    let mut log = read_evidence_round(env, escrow_id, round);
    if log.len() >= cap {
        return Err(ContractError::EvidenceLimitReached);
    }

    // Read the running total BEFORE writing the log: for round 0 the fallback
    // is the round-0 vector length, which must still reflect the pre-append
    // state or every append would count itself twice.
    let count_key = DataKey::EvidenceCount(escrow_id);
    let prior_total: u32 = env
        .storage()
        .persistent()
        .get(&count_key)
        .unwrap_or_else(|| read_evidence_log(env, escrow_id).len());

    log.push_back(entry.clone());
    env.storage().persistent().set(&key, &log);
    extend_ttl_for_key(env, &key);
    let round_count = log.len();

    env.storage()
        .persistent()
        .set(&count_key, &(prior_total + 1));
    extend_ttl_for_key(env, &count_key);
    Ok(round_count)
}

/// Returns the total number of evidence entries across all appeal rounds.
/// Older logs without the count key derive their count from the round-0 log
/// (the only round that could exist before namespaced rounds were introduced).
pub fn read_evidence_count(env: &Env, escrow_id: u64) -> u32 {
    env.storage()
        .persistent()
        .get(&DataKey::EvidenceCount(escrow_id))
        .unwrap_or_else(|| read_evidence_log(env, escrow_id).len())
}

/// One-time relocation of `escrow_id`'s messages from the pre-paging vector
/// into per-index keys, so an upgraded contract keeps its thread and can keep
/// appending.
fn migrate_legacy_messages(env: &Env, escrow_id: u64) {
    let count_key = DataKey::MessageCount(escrow_id);
    if env.storage().persistent().has(&count_key) {
        return;
    }
    let legacy_key = DataKey::Messages(escrow_id);
    if !env.storage().persistent().has(&legacy_key) {
        return;
    }
    let legacy: Vec<Message> = env
        .storage()
        .persistent()
        .get(&legacy_key)
        .unwrap_or(Vec::new(env));
    let mut index: u32 = 0;
    for message in legacy.iter() {
        let key = DataKey::Message(escrow_id, index);
        env.storage().persistent().set(&key, &message);
        extend_ttl_for_key(env, &key);
        index += 1;
    }
    env.storage().persistent().set(&count_key, &index);
    extend_ttl_for_key(env, &count_key);
    env.storage().persistent().remove(&legacy_key);
}

/// Typed keys for all contract storage entries.
///
/// Storage-tier rationale:
/// - Instance keys store singleton/global configuration and counters.
/// - Persistent keys store per-escrow data and user indexes that must survive
///   contract instance TTL changes.
///
/// Storage helpers use the unified `DataKey` enum defined in `types.rs`.
pub fn write_admin_address(env: &Env, admin: &Address) {
    env.storage().instance().set(&DataKey::Admin, admin);
}

pub fn read_admin_address(env: &Env) -> Option<Address> {
    env.storage().instance().get(&DataKey::Admin)
}

pub fn write_fee_config(env: &Env, fee_config: &FeeConfig) {
    update_global_config(env, |c| {
        c.protocol_fee_bps = fee_config.protocol_fee_bps;
        c.arbitration_fee_bps = fee_config.arbitration_fee_bps;
    });
}

pub fn read_fee_config(env: &Env) -> FeeConfig {
    let config = read_global_config(env);
    FeeConfig {
        protocol_fee_bps: config.protocol_fee_bps,
        arbitration_fee_bps: config.arbitration_fee_bps,
    }
}

pub fn write_escrow_counter(env: &Env, counter: u64) {
    env.storage()
        .instance()
        .set(&DataKey::EscrowCounter, &counter);
}

pub fn read_escrow_counter(env: &Env) -> u64 {
    env.storage()
        .instance()
        .get(&DataKey::EscrowCounter)
        .unwrap_or(0)
}

pub fn write_escrow_data(env: &Env, escrow_id: u64, escrow: &EscrowData) {
    let key = DataKey::Escrow(escrow_id);
    env.storage().persistent().set(&key, escrow);
    extend_ttl_for_key(env, &key);
}

pub fn read_escrow_data(env: &Env, escrow_id: u64) -> Option<EscrowData> {
    let key = DataKey::Escrow(escrow_id); // Ensure this matches DataKey enum
    let result = env.storage().persistent().get(&key);
    if result.is_some() {
        extend_ttl_for_key(env, &key);
    }
    result
}

fn page_count(total: u32) -> u32 {
    total.div_ceil(crate::ESCROW_INDEX_PAGE_SIZE)
}

fn read_index_count(env: &Env, key: &DataKey) -> u32 {
    env.storage().persistent().get(key).unwrap_or(0)
}

// ── Vendor (seller) escrow index, sharded into fixed-size pages ──────────────

/// Appends `escrow_id` to `vendor`'s paged escrow index, touching only the
/// current tail page instead of rewriting the whole index.
pub fn append_vendor_escrow_index(env: &Env, vendor: &Address, escrow_id: u64) {
    migrate_legacy_vendor_index(env, vendor);
    append_paged_id(
        env,
        |page| DataKey::VendorEscrow(vendor.clone(), page),
        &DataKey::VendorEscrowCount(vendor.clone()),
        escrow_id,
    );
    append_active_vendor_escrow_index(env, vendor, escrow_id);
}

/// Appends `escrow_id` to `vendor`'s active (non-terminal) escrow index.
pub fn append_active_vendor_escrow_index(env: &Env, vendor: &Address, escrow_id: u64) {
    append_paged_id(
        env,
        |page| DataKey::ActiveVendorEscrow(vendor.clone(), page),
        &DataKey::ActiveVendorEscrowCount(vendor.clone()),
        escrow_id,
    );
}

/// Total number of escrow ids indexed in `vendor`'s active index.
pub fn read_active_vendor_escrow_count(env: &Env, vendor: &Address) -> u32 {
    read_index_count(env, &DataKey::ActiveVendorEscrowCount(vendor.clone()))
}

/// Reads every escrow id in `vendor`'s active index in ascending order.
pub fn read_active_vendor_escrow_index(env: &Env, vendor: &Address) -> Vec<u64> {
    read_paged_ids(
        env,
        |page| DataKey::ActiveVendorEscrow(vendor.clone(), page),
        read_active_vendor_escrow_count(env, vendor),
    )
}

/// Reads at most `limit` ids of `vendor`'s active index starting at `start`.
pub fn read_active_vendor_escrow_index_page(
    env: &Env,
    vendor: &Address,
    start: u64,
    limit: u64,
) -> Vec<u64> {
    read_paged_id_window(
        env,
        |page| DataKey::ActiveVendorEscrow(vendor.clone(), page),
        read_active_vendor_escrow_count(env, vendor),
        start,
        limit,
    )
}

/// Overwrites `vendor`'s active index with `escrow_ids`, re-sharding into pages.
pub fn write_active_vendor_escrow_index(env: &Env, vendor: &Address, escrow_ids: &Vec<u64>) {
    clear_pages(
        env,
        |page| DataKey::ActiveVendorEscrow(vendor.clone(), page),
        read_active_vendor_escrow_count(env, vendor),
    );
    write_pages(
        env,
        |page| DataKey::ActiveVendorEscrow(vendor.clone(), page),
        &DataKey::ActiveVendorEscrowCount(vendor.clone()),
        escrow_ids,
    );
}

/// Total number of escrow ids indexed for `vendor`.
pub fn read_vendor_escrow_count(env: &Env, vendor: &Address) -> u32 {
    read_index_count(env, &DataKey::VendorEscrowCount(vendor.clone()))
}

/// Reads every escrow id indexed for `vendor`, reassembling the pages in order.
pub fn read_vendor_escrow_index(env: &Env, vendor: &Address) -> Vec<u64> {
    let count = read_vendor_escrow_count(env, vendor);
    if count == 0 {
        return read_legacy_vendor_index(env, vendor);
    }
    let mut result = Vec::new(env);
    let mut page_idx = 0;
    while page_idx < page_count(count) {
        let key = DataKey::VendorEscrow(vendor.clone(), page_idx);
        if let Some(page) = env.storage().persistent().get::<DataKey, Vec<u64>>(&key) {
            for id in page.iter() {
                result.push_back(id);
            }
            extend_ttl_for_key(env, &key);
        }
        page_idx += 1;
    }
    result
}

/// Reads at most `limit` ids of `vendor`'s index starting at offset `start`
/// (ascending, oldest first). Only the pages overlapping the window are loaded,
/// so cost is proportional to the page size rather than the whole index.
pub fn read_vendor_escrow_index_page(
    env: &Env,
    vendor: &Address,
    start: u64,
    limit: u64,
) -> Vec<u64> {
    let count = read_vendor_escrow_count(env, vendor);
    let mut result = Vec::new(env);
    if count == 0 {
        // Pre-sharding deployments still hold a single flat vector.
        let legacy = read_legacy_vendor_index(env, vendor);
        let total = u64::from(legacy.len());
        let end = start.saturating_add(limit).min(total);
        let mut i = start;
        while i < end {
            let Ok(index) = u32::try_from(i) else { break };
            if let Some(id) = legacy.get(index) {
                result.push_back(id);
            }
            i += 1;
        }
        return result;
    }
    let total = u64::from(count);
    if start >= total || limit == 0 {
        return result;
    }
    let end = start.saturating_add(limit).min(total);
    let page_size = u64::from(crate::ESCROW_INDEX_PAGE_SIZE);
    let mut i = start;
    while i < end {
        let Ok(page_idx) = u32::try_from(i / page_size) else {
            break;
        };
        let key = DataKey::VendorEscrow(vendor.clone(), page_idx);
        let page_end = ((i / page_size) + 1) * page_size;
        if let Some(page) = env.storage().persistent().get::<DataKey, Vec<u64>>(&key) {
            extend_ttl_for_key(env, &key);
            let mut j = i;
            while j < end.min(page_end) {
                // `j % page_size` is below the u32 page size.
                let Ok(offset) = u32::try_from(j % page_size) else {
                    break;
                };
                if let Some(id) = page.get(offset) {
                    result.push_back(id);
                }
                j += 1;
            }
        }
        i = end.min(page_end);
    }
    result
}

/// Overwrites `vendor`'s index with `escrow_ids`, re-sharding it into pages.
pub fn write_vendor_escrow_index(env: &Env, vendor: &Address, escrow_ids: &Vec<u64>) {
    clear_pages(
        env,
        |page| DataKey::VendorEscrow(vendor.clone(), page),
        read_vendor_escrow_count(env, vendor),
    );
    write_pages(
        env,
        |page| DataKey::VendorEscrow(vendor.clone(), page),
        &DataKey::VendorEscrowCount(vendor.clone()),
        escrow_ids,
    );
}

fn read_legacy_vendor_index(env: &Env, vendor: &Address) -> Vec<u64> {
    let key = DataKey::VendorEscrowIndex(vendor.clone());
    let result: Vec<u64> = env
        .storage()
        .persistent()
        .get(&key)
        .unwrap_or(Vec::new(env));
    if env.storage().persistent().has(&key) {
        extend_ttl_for_key(env, &key);
    }
    result
}

/// Moves a pre-paging `VendorEscrowIndex(addr)` vector into the paged layout on
/// first write, so upgraded contracts keep their existing index.
fn migrate_legacy_vendor_index(env: &Env, vendor: &Address) {
    if read_vendor_escrow_count(env, vendor) != 0 {
        return;
    }
    let legacy_key = DataKey::VendorEscrowIndex(vendor.clone());
    if !env.storage().persistent().has(&legacy_key) {
        return;
    }
    let legacy: Vec<u64> = env
        .storage()
        .persistent()
        .get(&legacy_key)
        .unwrap_or(Vec::new(env));
    write_vendor_escrow_index(env, vendor, &legacy);
    env.storage().persistent().remove(&legacy_key);
}

// ── Buyer escrow index, sharded into fixed-size pages ───────────────────────

/// Appends `escrow_id` to `buyer`'s paged escrow index.
pub fn append_buyer_escrow_index(env: &Env, buyer: &Address, escrow_id: u64) {
    migrate_legacy_buyer_index(env, buyer);
    append_paged_id(
        env,
        |page| DataKey::BuyerEscrow(buyer.clone(), page),
        &DataKey::BuyerEscrowCount(buyer.clone()),
        escrow_id,
    );
    append_active_buyer_escrow_index(env, buyer, escrow_id);
}

/// Appends `escrow_id` to `buyer`'s active (non-terminal) escrow index.
pub fn append_active_buyer_escrow_index(env: &Env, buyer: &Address, escrow_id: u64) {
    append_paged_id(
        env,
        |page| DataKey::ActiveBuyerEscrow(buyer.clone(), page),
        &DataKey::ActiveBuyerEscrowCount(buyer.clone()),
        escrow_id,
    );
}

/// Total number of escrow ids indexed in `buyer`'s active index.
pub fn read_active_buyer_escrow_count(env: &Env, buyer: &Address) -> u32 {
    read_index_count(env, &DataKey::ActiveBuyerEscrowCount(buyer.clone()))
}

/// Reads every escrow id in `buyer`'s active index in ascending order.
pub fn read_active_buyer_escrow_index(env: &Env, buyer: &Address) -> Vec<u64> {
    read_paged_ids(
        env,
        |page| DataKey::ActiveBuyerEscrow(buyer.clone(), page),
        read_active_buyer_escrow_count(env, buyer),
    )
}

/// Overwrites `buyer`'s active index with `escrow_ids`, re-sharding into pages.
pub fn write_active_buyer_escrow_index(env: &Env, buyer: &Address, escrow_ids: &Vec<u64>) {
    clear_pages(
        env,
        |page| DataKey::ActiveBuyerEscrow(buyer.clone(), page),
        read_active_buyer_escrow_count(env, buyer),
    );
    write_pages(
        env,
        |page| DataKey::ActiveBuyerEscrow(buyer.clone(), page),
        &DataKey::ActiveBuyerEscrowCount(buyer.clone()),
        escrow_ids,
    );
}

/// Total number of escrow ids indexed for `buyer`.
pub fn read_buyer_escrow_count(env: &Env, buyer: &Address) -> u32 {
    read_index_count(env, &DataKey::BuyerEscrowCount(buyer.clone()))
}

/// Reads every escrow id indexed for `buyer`, reassembling the pages in order.
pub fn read_buyer_escrow_index(env: &Env, buyer: &Address) -> Vec<u64> {
    let count = read_buyer_escrow_count(env, buyer);
    if count == 0 {
        return read_legacy_buyer_index(env, buyer);
    }
    let mut result = Vec::new(env);
    let mut page_idx = 0;
    while page_idx < page_count(count) {
        let key = DataKey::BuyerEscrow(buyer.clone(), page_idx);
        if let Some(page) = env.storage().persistent().get::<DataKey, Vec<u64>>(&key) {
            for id in page.iter() {
                result.push_back(id);
            }
            extend_ttl_for_key(env, &key);
        }
        page_idx += 1;
    }
    result
}

/// Overwrites `buyer`'s index with `escrow_ids`, re-sharding it into pages.
pub fn write_buyer_escrow_index(env: &Env, buyer: &Address, escrow_ids: &Vec<u64>) {
    clear_pages(
        env,
        |page| DataKey::BuyerEscrow(buyer.clone(), page),
        read_buyer_escrow_count(env, buyer),
    );
    write_pages(
        env,
        |page| DataKey::BuyerEscrow(buyer.clone(), page),
        &DataKey::BuyerEscrowCount(buyer.clone()),
        escrow_ids,
    );
}

fn read_legacy_buyer_index(env: &Env, buyer: &Address) -> Vec<u64> {
    let key = DataKey::BuyerEscrowIndex(buyer.clone());
    let result: Vec<u64> = env
        .storage()
        .persistent()
        .get(&key)
        .unwrap_or(Vec::new(env));
    if env.storage().persistent().has(&key) {
        extend_ttl_for_key(env, &key);
    }
    result
}

/// Moves a pre-paging `BuyerEscrowIndex(addr)` vector into the paged layout on
/// first write.
fn migrate_legacy_buyer_index(env: &Env, buyer: &Address) {
    if read_buyer_escrow_count(env, buyer) != 0 {
        return;
    }
    let legacy_key = DataKey::BuyerEscrowIndex(buyer.clone());
    if !env.storage().persistent().has(&legacy_key) {
        return;
    }
    let legacy: Vec<u64> = env
        .storage()
        .persistent()
        .get(&legacy_key)
        .unwrap_or(Vec::new(env));
    write_buyer_escrow_index(env, buyer, &legacy);
    env.storage().persistent().remove(&legacy_key);
}

/// Removes every page belonging to an index whose previous entry count was
/// `count`, so a rewrite can't leave stale tail pages behind.
fn clear_pages(env: &Env, page_key: impl Fn(u32) -> DataKey, count: u32) {
    if count == 0 {
        return;
    }
    let mut page_idx = 0;
    while page_idx < page_count(count) {
        env.storage().persistent().remove(&page_key(page_idx));
        page_idx += 1;
    }
}

fn append_paged_id(
    env: &Env,
    page_key: impl Fn(u32) -> DataKey,
    count_key: &DataKey,
    escrow_id: u64,
) {
    let count = read_index_count(env, count_key);
    let key = page_key(count / crate::ESCROW_INDEX_PAGE_SIZE);
    let mut page: Vec<u64> = env
        .storage()
        .persistent()
        .get(&key)
        .unwrap_or(Vec::new(env));
    page.push_back(escrow_id);
    env.storage().persistent().set(&key, &page);
    extend_ttl_for_key(env, &key);

    env.storage().persistent().set(count_key, &(count + 1));
    extend_ttl_for_key(env, count_key);
}

fn read_paged_ids(env: &Env, page_key: impl Fn(u32) -> DataKey, count: u32) -> Vec<u64> {
    let mut result = Vec::new(env);
    let mut page_idx = 0;
    while page_idx < page_count(count) {
        let key = page_key(page_idx);
        if let Some(page) = env.storage().persistent().get::<DataKey, Vec<u64>>(&key) {
            for id in page.iter() {
                result.push_back(id);
            }
            extend_ttl_for_key(env, &key);
        }
        page_idx += 1;
    }
    result
}

fn read_paged_id_window(
    env: &Env,
    page_key: impl Fn(u32) -> DataKey,
    count: u32,
    start: u64,
    limit: u64,
) -> Vec<u64> {
    let mut result = Vec::new(env);
    let total = u64::from(count);
    if start >= total || limit == 0 {
        return result;
    }
    let end = start.saturating_add(limit).min(total);
    let page_size = u64::from(crate::ESCROW_INDEX_PAGE_SIZE);
    let mut i = start;
    while i < end {
        let Ok(page_idx) = u32::try_from(i / page_size) else {
            break;
        };
        let key = page_key(page_idx);
        let page_end = ((i / page_size) + 1) * page_size;
        if let Some(page) = env.storage().persistent().get::<DataKey, Vec<u64>>(&key) {
            extend_ttl_for_key(env, &key);
            let mut j = i;
            while j < end.min(page_end) {
                let Ok(offset) = u32::try_from(j % page_size) else {
                    break;
                };
                if let Some(id) = page.get(offset) {
                    result.push_back(id);
                }
                j += 1;
            }
        }
        i = end.min(page_end);
    }
    result
}

/// Writes `ids` into fixed-size pages and stores the total count under
/// `count_key`.
fn write_pages(env: &Env, page_key: impl Fn(u32) -> DataKey, count_key: &DataKey, ids: &Vec<u64>) {
    let total = ids.len();
    let mut i = 0;
    let mut page_idx = 0;
    while i < total {
        let mut page = Vec::new(env);
        let mut in_page = 0;
        while in_page < crate::ESCROW_INDEX_PAGE_SIZE && i < total {
            if let Some(id) = ids.get(i) {
                page.push_back(id);
            }
            i += 1;
            in_page += 1;
        }
        let key = page_key(page_idx);
        env.storage().persistent().set(&key, &page);
        extend_ttl_for_key(env, &key);
        page_idx += 1;
    }
    env.storage().persistent().set(count_key, &total);
    extend_ttl_for_key(env, count_key);
}

pub fn write_timelock_proposal(env: &Env, operation: u32, proposal: &TimelockProposal) {
    let key = DataKey::TimelockOp(operation);
    env.storage().instance().set(&key, proposal);
    extend_instance_ttl(env);
}

pub fn read_timelock_proposal(env: &Env, operation: u32) -> Option<TimelockProposal> {
    let key = DataKey::TimelockOp(operation);
    let result: Option<TimelockProposal> = env.storage().instance().get(&key);
    if result.is_some() {
        extend_instance_ttl(env);
    }
    result
}

pub fn remove_timelock_proposal(env: &Env, operation: u32) {
    let key = DataKey::TimelockOp(operation);
    if env.storage().instance().has(&key) {
        env.storage().instance().remove(&key);
    }
}

// ── Admin registries: O(1) membership + paged enumeration (issue #1463) ─────
//
// The token allowlist and the approved-resolver registry used to live as
// single `Vec<Address>` entries in *instance* storage, so every invocation
// deserialized the whole list and membership checks were O(N). Membership now
// lives in per-address persistent keys (`AllowedToken` / `ApprovedResolver`)
// read in O(1); enumeration for `get_allowed_tokens` / `get_approved_resolvers`
// is served from fixed-size persistent pages (`*Page(u32)` + `*Count`).

/// Entries per `AllowedTokenPage` / `ApprovedResolverPage` page.
const REGISTRY_PAGE_SIZE: u32 = 50;

fn registry_page_count(total: u32) -> u32 {
    total.div_ceil(REGISTRY_PAGE_SIZE)
}

/// Appends `entry` to the tail page of a paged address registry.
fn append_address_page(
    env: &Env,
    count_key: &DataKey,
    page_key: impl Fn(u32) -> DataKey,
    entry: &Address,
) {
    let count: u32 = env.storage().persistent().get(count_key).unwrap_or(0);
    let key = page_key(count / REGISTRY_PAGE_SIZE);
    let mut page: Vec<Address> = env
        .storage()
        .persistent()
        .get(&key)
        .unwrap_or(Vec::new(env));
    page.push_back(entry.clone());
    env.storage().persistent().set(&key, &page);
    extend_ttl_for_key(env, &key);

    env.storage().persistent().set(count_key, &(count + 1));
    extend_ttl_for_key(env, count_key);
}

/// Removes `entry` from a paged address registry, rewriting the pages in
/// order and dropping stale tail pages. Returns whether it was present.
fn remove_address_page(
    env: &Env,
    count_key: &DataKey,
    page_key: impl Fn(u32) -> DataKey,
    entry: &Address,
) -> bool {
    let count: u32 = env.storage().persistent().get(count_key).unwrap_or(0);
    if count == 0 {
        return false;
    }
    let pages = registry_page_count(count);
    let mut kept = Vec::new(env);
    let mut removed = false;
    for p in 0..pages {
        let key = page_key(p);
        if let Some(page) = env
            .storage()
            .persistent()
            .get::<DataKey, Vec<Address>>(&key)
        {
            for addr in page.iter() {
                if addr == *entry {
                    removed = true;
                } else {
                    kept.push_back(addr);
                }
            }
        }
    }
    if !removed {
        return false;
    }

    let new_count = kept.len();
    let mut i = 0;
    let mut p = 0;
    while i < new_count {
        let mut page = Vec::new(env);
        let mut in_page = 0;
        while in_page < REGISTRY_PAGE_SIZE && i < new_count {
            if let Some(addr) = kept.get(i) {
                page.push_back(addr);
            }
            i += 1;
            in_page += 1;
        }
        let key = page_key(p);
        env.storage().persistent().set(&key, &page);
        extend_ttl_for_key(env, &key);
        p += 1;
    }
    for stale in p..pages {
        env.storage().persistent().remove(&page_key(stale));
    }
    env.storage().persistent().set(count_key, &new_count);
    extend_ttl_for_key(env, count_key);
    true
}

/// Reassembles every address stored across a registry's pages, in insertion
/// order, extending each touched page's TTL.
fn read_address_registry(
    env: &Env,
    count_key: &DataKey,
    page_key: impl Fn(u32) -> DataKey,
) -> Vec<Address> {
    let count: u32 = env.storage().persistent().get(count_key).unwrap_or(0);
    let mut result = Vec::new(env);
    for p in 0..registry_page_count(count) {
        let key = page_key(p);
        if let Some(page) = env
            .storage()
            .persistent()
            .get::<DataKey, Vec<Address>>(&key)
        {
            extend_ttl_for_key(env, &key);
            for addr in page.iter() {
                result.push_back(addr);
            }
        }
    }
    result
}

// ── Token allowlist ─────────────────────────────────────────────────────────

/// Drains a legacy instance-storage `TokenAllowlist` vector into the
/// per-address membership keys and paged enumeration, then removes the legacy
/// key. Idempotent and also invoked lazily by every allowlist read/write, so
/// contracts that never run `migrate` still observe consistent state.
fn migrate_legacy_token_allowlist(env: &Env) {
    let legacy_key = DataKey::TokenAllowlist;
    if !env.storage().instance().has(&legacy_key) {
        return;
    }
    let legacy: Vec<Address> = env
        .storage()
        .instance()
        .get(&legacy_key)
        .unwrap_or(Vec::new(env));
    for token in legacy.iter() {
        let key = DataKey::AllowedToken(token.clone());
        if !env.storage().persistent().has(&key) {
            env.storage().persistent().set(&key, &true);
            extend_ttl_for_key(env, &key);
            append_address_page(
                env,
                &DataKey::AllowedTokenCount,
                |p| DataKey::AllowedTokenPage(p),
                &token,
            );
        }
    }
    env.storage().instance().remove(&legacy_key);
}

/// O(1) allowlist membership check. Migrates any legacy vector first, so the
/// answer is always consistent with the paged enumeration.
pub fn is_token_allowlisted(env: &Env, token: &Address) -> bool {
    migrate_legacy_token_allowlist(env);
    let key = DataKey::AllowedToken(token.clone());
    let member = env
        .storage()
        .persistent()
        .get::<DataKey, bool>(&key)
        .unwrap_or(false);
    if member {
        extend_ttl_for_key(env, &key);
    }
    member
}

/// Sets or clears `token`'s allowlist membership, maintaining the paged
/// enumeration. No-op when the state is already as requested.
pub fn set_token_allowlisted(env: &Env, token: &Address, allowed: bool) {
    migrate_legacy_token_allowlist(env);
    let key = DataKey::AllowedToken(token.clone());
    if allowed {
        if env
            .storage()
            .persistent()
            .get::<DataKey, bool>(&key)
            .unwrap_or(false)
        {
            return;
        }
        env.storage().persistent().set(&key, &true);
        extend_ttl_for_key(env, &key);
        append_address_page(
            env,
            &DataKey::AllowedTokenCount,
            |p| DataKey::AllowedTokenPage(p),
            token,
        );
    } else {
        if !env.storage().persistent().has(&key) {
            return;
        }
        env.storage().persistent().remove(&key);
        remove_address_page(
            env,
            &DataKey::AllowedTokenCount,
            |p| DataKey::AllowedTokenPage(p),
            token,
        );
    }
}

/// Returns every allowlisted token in insertion order.
pub fn read_allowed_tokens(env: &Env) -> Vec<Address> {
    migrate_legacy_token_allowlist(env);
    read_address_registry(env, &DataKey::AllowedTokenCount, |p| {
        DataKey::AllowedTokenPage(p)
    })
}

// ── Approved-resolver registry ──────────────────────────────────────────────

/// Drains a legacy instance-storage `ApprovedResolvers` vector into the
/// per-address membership keys and paged enumeration. Idempotent; also run
/// lazily by every registry read/write.
fn migrate_legacy_resolver_registry(env: &Env) {
    let legacy_key = DataKey::ApprovedResolvers;
    if !env.storage().instance().has(&legacy_key) {
        return;
    }
    let legacy: Vec<Address> = env
        .storage()
        .instance()
        .get(&legacy_key)
        .unwrap_or(Vec::new(env));
    for resolver in legacy.iter() {
        let key = DataKey::ApprovedResolver(resolver.clone());
        if !env.storage().persistent().has(&key) {
            env.storage().persistent().set(&key, &true);
            extend_ttl_for_key(env, &key);
            append_address_page(
                env,
                &DataKey::ApprovedResolverCount,
                |p| DataKey::ApprovedResolverPage(p),
                &resolver,
            );
        }
    }
    env.storage().instance().remove(&legacy_key);
}

/// O(1) approved-resolver membership check (strict resolver mode).
pub fn is_resolver_approved(env: &Env, resolver: &Address) -> bool {
    migrate_legacy_resolver_registry(env);
    let key = DataKey::ApprovedResolver(resolver.clone());
    let member = env
        .storage()
        .persistent()
        .get::<DataKey, bool>(&key)
        .unwrap_or(false);
    if member {
        extend_ttl_for_key(env, &key);
    }
    member
}

/// Sets or clears `resolver`'s approved-registry membership, maintaining the
/// paged enumeration. No-op when the state is already as requested.
pub fn set_resolver_approved(env: &Env, resolver: &Address, approved: bool) {
    migrate_legacy_resolver_registry(env);
    let key = DataKey::ApprovedResolver(resolver.clone());
    if approved {
        if env
            .storage()
            .persistent()
            .get::<DataKey, bool>(&key)
            .unwrap_or(false)
        {
            return;
        }
        env.storage().persistent().set(&key, &true);
        extend_ttl_for_key(env, &key);
        append_address_page(
            env,
            &DataKey::ApprovedResolverCount,
            |p| DataKey::ApprovedResolverPage(p),
            resolver,
        );
    } else {
        if !env.storage().persistent().has(&key) {
            return;
        }
        env.storage().persistent().remove(&key);
        remove_address_page(
            env,
            &DataKey::ApprovedResolverCount,
            |p| DataKey::ApprovedResolverPage(p),
            resolver,
        );
    }
}

/// Returns every approved resolver in insertion order.
pub fn read_approved_resolvers(env: &Env) -> Vec<Address> {
    migrate_legacy_resolver_registry(env);
    read_address_registry(env, &DataKey::ApprovedResolverCount, |p| {
        DataKey::ApprovedResolverPage(p)
    })
}

/// v2 -> v3 migration step (issue #1463): drains the legacy instance-storage
/// `TokenAllowlist` / `ApprovedResolvers` vectors into the per-address
/// membership keys and paged enumeration, and trims `UpgradeHistory` to the
/// ring-buffer bound (issue #1458). Idempotent; the individual registry
/// migrations also run lazily on first registry access.
pub fn migrate_legacy_registries(env: &Env) {
    migrate_legacy_token_allowlist(env);
    migrate_legacy_resolver_registry(env);
    trim_upgrade_history(env);
    // Issue #1457: deployments already at v2 may still carry the obsolete
    // `DataKey::FeeCollector` instance key written by the old
    // `accept_fee_collector`; `GlobalConfig.fee_collector` is authoritative.
    env.storage().instance().remove(&DataKey::FeeCollector);
}

// ── Bounded upgrade history ring buffer (issue #1458) ───────────────────────

/// Reads the retained upgrade records (the most recent
/// `MAX_UPGRADE_HISTORY_RECORDS`), extending the entry's TTL so the audit
/// log does not silently expire between upgrades.
pub fn read_upgrade_history(env: &Env) -> Vec<UpgradeRecord> {
    let key = DataKey::UpgradeHistory;
    match env
        .storage()
        .persistent()
        .get::<DataKey, Vec<UpgradeRecord>>(&key)
    {
        Some(history) => {
            extend_ttl_for_key(env, &key);
            history
        }
        None => Vec::new(env),
    }
}

/// Trims `UpgradeHistory` to `MAX_UPGRADE_HISTORY_RECORDS`, evicting the
/// oldest records, and seeds `UpgradeCount` from the pre-trim length when the
/// counter does not exist yet — legacy deployments derived `version` from the
/// vector length, so the first post-upgrade append must continue that
/// sequence. Idempotent; called by `migrate` and by every append.
pub fn trim_upgrade_history(env: &Env) {
    let key = DataKey::UpgradeHistory;
    let history: Vec<UpgradeRecord> = env
        .storage()
        .persistent()
        .get(&key)
        .unwrap_or(Vec::new(env));
    let count_key = DataKey::UpgradeCount;
    let stored: Option<u32> = env.storage().persistent().get(&count_key);
    let total = stored.unwrap_or_else(|| history.len());

    if history.len() > crate::MAX_UPGRADE_HISTORY_RECORDS {
        let drop = history.len() - crate::MAX_UPGRADE_HISTORY_RECORDS;
        let mut kept = Vec::new(env);
        for i in drop..history.len() {
            if let Some(record) = history.get(i) {
                kept.push_back(record);
            }
        }
        env.storage().persistent().set(&key, &kept);
    }
    if stored.is_none() && total > 0 {
        env.storage().persistent().set(&count_key, &total);
        extend_ttl_for_key(env, &count_key);
    }
    if env.storage().persistent().has(&key) {
        extend_ttl_for_key(env, &key);
    }
}

/// Appends a new [`UpgradeRecord`] to the bounded `UpgradeHistory` ring
/// buffer and returns its monotonic `version`. Once
/// `MAX_UPGRADE_HISTORY_RECORDS` is exceeded the oldest record is evicted, so
/// each call touches a bounded entry no matter how many upgrades the contract
/// has seen (issue #1458).
pub fn append_upgrade_record(env: &Env, wasm_hash: &BytesN<32>, upgraded_by: &Address) -> u32 {
    trim_upgrade_history(env);
    let mut history = read_upgrade_history(env);
    let count_key = DataKey::UpgradeCount;
    let total: u32 = env
        .storage()
        .persistent()
        .get(&count_key)
        .unwrap_or_else(|| history.len());
    let version = total.saturating_add(1);

    history.push_back(UpgradeRecord {
        wasm_hash: wasm_hash.clone(),
        upgraded_at: env.ledger().timestamp(),
        upgraded_by: upgraded_by.clone(),
        version,
    });
    if history.len() > crate::MAX_UPGRADE_HISTORY_RECORDS {
        history.pop_front();
    }

    let key = DataKey::UpgradeHistory;
    env.storage().persistent().set(&key, &history);
    extend_ttl_for_key(env, &key);
    env.storage().persistent().set(&count_key, &version);
    extend_ttl_for_key(env, &count_key);
    version
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Escrow, EscrowClient};
    use soroban_sdk::testutils::Address as _;

    #[test]
    fn admin_and_counter_helpers_roundtrip() {
        let env = Env::default();
        let contract_id = env.register(Escrow, ());
        let _client = EscrowClient::new(&env, &contract_id);
        let admin = Address::generate(&env);

        env.as_contract(&contract_id, || {
            write_admin_address(&env, &admin);
            write_escrow_counter(&env, 42);
        });

        let read_admin = env.as_contract(&contract_id, || read_admin_address(&env));
        let read_counter = env.as_contract(&contract_id, || read_escrow_counter(&env));

        assert_eq!(read_admin, Some(admin));
        assert_eq!(read_counter, 42);
    }

    #[test]
    fn vendor_and_buyer_index_helpers_roundtrip() {
        let env = Env::default();
        let contract_id = env.register(Escrow, ());
        let vendor = Address::generate(&env);
        let buyer = Address::generate(&env);

        let mut vendor_ids = Vec::new(&env);
        vendor_ids.push_back(1);
        vendor_ids.push_back(7);

        let mut buyer_ids = Vec::new(&env);
        buyer_ids.push_back(2);
        buyer_ids.push_back(9);

        env.as_contract(&contract_id, || {
            write_vendor_escrow_index(&env, &vendor, &vendor_ids);
            write_buyer_escrow_index(&env, &buyer, &buyer_ids);
        });

        let read_vendors =
            env.as_contract(&contract_id, || read_vendor_escrow_index(&env, &vendor));
        let read_buyers = env.as_contract(&contract_id, || read_buyer_escrow_index(&env, &buyer));

        assert_eq!(read_vendors, vendor_ids);
        assert_eq!(read_buyers, buyer_ids);
    }

    #[test]
    fn unified_key_enum_no_collision_between_buyer_and_vendor() {
        let env = Env::default();
        let contract_id = env.register(Escrow, ());
        let addr = Address::generate(&env);

        let mut vendor_ids = Vec::new(&env);
        vendor_ids.push_back(10u64);

        let mut buyer_ids = Vec::new(&env);
        buyer_ids.push_back(20u64);

        env.as_contract(&contract_id, || {
            write_vendor_escrow_index(&env, &addr, &vendor_ids);
            write_buyer_escrow_index(&env, &addr, &buyer_ids);
        });

        let got_vendor = env.as_contract(&contract_id, || read_vendor_escrow_index(&env, &addr));
        let got_buyer = env.as_contract(&contract_id, || read_buyer_escrow_index(&env, &addr));

        assert_eq!(
            got_vendor, vendor_ids,
            "VendorEscrowIndex and BuyerEscrowIndex must not collide for the same address"
        );
        assert_eq!(
            got_buyer, buyer_ids,
            "BuyerEscrowIndex must be independent of VendorEscrowIndex"
        );
    }
}
