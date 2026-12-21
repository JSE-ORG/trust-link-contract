#![cfg(test)]
//! Storage-migration tests for the upgrade path.
//!
//! `upgrade` only swaps the contract WASM; storage survives untouched. The
//! risk is therefore not that data disappears but that a new build reads old
//! entries under a changed schema. These tests pin down the contract used to
//! manage that: `get_storage_version` reports what is on chain, and `migrate`
//! moves it forward exactly once, without disturbing existing escrows.
//!
//! Simulating a real WASM swap requires two compiled artifacts, which the unit
//! test environment does not have. Instead the "old deployment" is reproduced
//! by removing the version marker from instance storage — what an initialized
//! v1 contract looks like to the new code.

use crate::{
    ContractError, DataKey, Escrow, EscrowClient, EscrowData, EscrowState, FeeConfig, Payee,
    STORAGE_VERSION,
};
use soroban_sdk::{
    testutils::Address as _, token, Address, Env, IntoVal, String as SorobanString, Vec,
};

struct Fixture {
    contract_id: Address,
    client: EscrowClient<'static>,
    admin: Address,
    seller: Address,
    buyer: Address,
    resolver: Address,
    token: Address,
}

fn setup(env: &Env) -> Fixture {
    env.mock_all_auths();

    let admin = Address::generate(env);
    let fee_collector = Address::generate(env);
    let seller = Address::generate(env);
    let buyer = Address::generate(env);
    let resolver = Address::generate(env);

    let token = env
        .register_stellar_asset_contract_v2(Address::generate(env))
        .address();

    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    Fixture {
        contract_id,
        client,
        admin,
        seller,
        buyer,
        resolver,
        token,
    }
}

fn single_payee(env: &Env, address: &Address) -> Vec<Payee> {
    let mut payees = Vec::new(env);
    payees.push_back(Payee {
        address: address.clone(),
        bps: 10_000,
    });
    payees
}

/// Creates and funds an escrow, returning its id.
fn funded_escrow(env: &Env, f: &Fixture, amount: i128) -> u64 {
    token::StellarAssetClient::new(env, &f.token).mint(&f.buyer, &amount);

    let payees = single_payee(env, &f.seller).into_val(env);
    let escrow_id = f.client.create_escrow_8(
        &payees,
        &Some(f.buyer.clone()),
        &f.resolver,
        &f.token,
        &amount,
        &0_u32,
        &3_600_u64,
    );
    f.client.fund_escrow(&escrow_id, &f.buyer);
    escrow_id
}

/// Reproduces a deployment made before storage versioning existed.
fn downgrade_to_unversioned(env: &Env, contract_id: &Address) {
    env.as_contract(contract_id, || {
        env.storage().instance().remove(&DataKey::StorageVersion);
    });
}

#[test]
fn fresh_deployment_is_already_at_current_storage_version() {
    let env = Env::default();
    let f = setup(&env);

    assert_eq!(f.client.get_storage_version(), STORAGE_VERSION);
    // Nothing to migrate; a retry is a successful no-op.
    f.client.migrate(&f.admin);
    assert_eq!(f.client.get_storage_version(), STORAGE_VERSION);
}

#[test]
fn migrate_preserves_escrow_data() {
    let env = Env::default();
    let f = setup(&env);

    let amount = 1_000_i128;
    let escrow_id = funded_escrow(&env, &f, amount);
    let before: EscrowData = f.client.get_escrow(&escrow_id);
    assert_eq!(before.state, EscrowState::Funded);

    downgrade_to_unversioned(&env, &f.contract_id);
    assert_eq!(f.client.get_storage_version(), 1);

    f.client.migrate(&f.admin);

    assert_eq!(f.client.get_storage_version(), STORAGE_VERSION);
    assert_eq!(
        f.client.get_escrow(&escrow_id),
        before,
        "migration must not alter stored escrow data",
    );
}

#[test]
fn migrated_escrow_remains_operable() {
    let env = Env::default();
    let f = setup(&env);

    let escrow_id = funded_escrow(&env, &f, 1_000_i128);
    downgrade_to_unversioned(&env, &f.contract_id);
    f.client.migrate(&f.admin);

    // The lifecycle continues from exactly where it left off.
    f.client.mark_shipped(
        &f.seller,
        &escrow_id,
        &SorobanString::from_str(&env, "TRACK-1"),
    );
    assert_eq!(f.client.get_escrow(&escrow_id).state, EscrowState::Shipped);
}

#[test]
fn migrate_is_idempotent() {
    let env = Env::default();
    let f = setup(&env);

    let escrow_id = funded_escrow(&env, &f, 1_000_i128);
    downgrade_to_unversioned(&env, &f.contract_id);

    f.client.migrate(&f.admin);
    let after_first: EscrowData = f.client.get_escrow(&escrow_id);

    // A retried deployment step is a successful no-op, not a downgrade.
    f.client.migrate(&f.admin);
    assert_eq!(f.client.get_escrow(&escrow_id), after_first);
    assert_eq!(f.client.get_storage_version(), STORAGE_VERSION);
}

#[test]
fn migrate_rejects_non_admin() {
    let env = Env::default();
    let f = setup(&env);

    downgrade_to_unversioned(&env, &f.contract_id);

    let intruder = Address::generate(&env);
    assert_eq!(
        f.client.try_migrate(&intruder),
        Err(Ok(ContractError::NotAuthorized)),
    );
    // The failed attempt must leave the legacy version unchanged.
    assert_eq!(f.client.get_storage_version(), 1);
}

#[test]
fn migrate_rejects_a_newer_storage_version() {
    let env = Env::default();
    let f = setup(&env);
    env.as_contract(&f.contract_id, || {
        env.storage()
            .instance()
            .set(&DataKey::StorageVersion, &3_u32);
    });

    assert_eq!(
        f.client.try_migrate(&f.admin),
        Err(Ok(ContractError::InvalidOperation)),
    );
    assert_eq!(f.client.get_storage_version(), 3);
}

/// Rewrites the admin config as a v1 build stored it: one instance key per
/// setting and no `GlobalConfig` entry.
fn downgrade_to_v1_config_layout(env: &Env, contract_id: &Address, treasury: &Address) {
    env.as_contract(contract_id, || {
        let config = crate::storage::read_global_config(env);
        let storage = env.storage().instance();
        storage.remove(&DataKey::GlobalConfig);
        storage.set(&DataKey::StorageVersion, &1_u32);
        storage.set(&DataKey::FeeCollector, &config.fee_collector.unwrap());
        storage.set(&DataKey::Treasury, treasury);
        storage.set(
            &DataKey::FeeConfig,
            &FeeConfig {
                protocol_fee_bps: 75,
                arbitration_fee_bps: 120,
            },
        );
        storage.set(&DataKey::PlatformFeeBps, &40_u32);
        storage.set(&DataKey::AppealFeeBps, &25_u32);
        storage.set(&DataKey::MinAmount, &10_i128);
        storage.set(&DataKey::MaxAmount, &5_000_i128);
        storage.set(&DataKey::DisputeTimeout, &86_400_u64);
        storage.set(&DataKey::TtlExtensionLedgers, &50_000_u32);
        storage.set(&DataKey::Paused, &true);
        storage.set(&DataKey::TokenAllowlistEnabled, &true);
        storage.set(&DataKey::ResolverStrict, &true);
        storage.set(&DataKey::RecoveryMode, &true);
    });
}

#[test]
fn v1_config_keys_are_readable_before_migrate_and_folded_by_it() {
    let env = Env::default();
    let f = setup(&env);
    let treasury = Address::generate(&env);
    let fee_collector = f.client.get_contract_config().fee_collector;

    downgrade_to_v1_config_layout(&env, &f.contract_id, &treasury);
    assert_eq!(f.client.get_storage_version(), 1);

    // Before `migrate`, reads fall back to the per-setting keys.
    assert_eq!(f.client.get_arbitration_fee(), 120);
    assert_eq!(f.client.get_dispute_timeout(), 86_400);
    assert!(f.client.is_resolver_strict());
    assert!(f.client.is_paused());

    f.client.migrate(&f.admin);
    assert_eq!(f.client.get_storage_version(), STORAGE_VERSION);

    env.as_contract(&f.contract_id, || {
        let storage = env.storage().instance();
        let config: crate::GlobalConfig = storage
            .get(&DataKey::GlobalConfig)
            .expect("migrate must write GlobalConfig");
        assert_eq!(config.fee_collector, Some(fee_collector));
        assert_eq!(config.treasury, Some(treasury));
        assert_eq!(config.protocol_fee_bps, 75);
        assert_eq!(config.arbitration_fee_bps, 120);
        assert_eq!(config.platform_fee_bps, 40);
        assert_eq!(config.appeal_fee_bps, 25);
        assert_eq!(config.min_amount, 10);
        assert_eq!(config.max_amount, 5_000);
        assert_eq!(config.dispute_timeout, 86_400);
        assert_eq!(config.ttl_extension_ledgers, 50_000);
        assert!(config.state_flags & crate::types::GLOBAL_CONFIG_FLAG_PAUSED != 0);
        assert!(config.state_flags & crate::types::GLOBAL_CONFIG_FLAG_TOKEN_ALLOWLIST_ENABLED != 0);
        assert!(config.state_flags & crate::types::GLOBAL_CONFIG_FLAG_RESOLVER_STRICT != 0);
        assert!(config.state_flags & crate::types::GLOBAL_CONFIG_FLAG_RECOVERY_MODE != 0);

        for key in [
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
        ] {
            assert!(!storage.has(&key), "legacy config key must be removed");
        }
    });
}

#[test]
fn setter_before_migrate_persists_global_config_without_losing_v1_values() {
    let env = Env::default();
    let f = setup(&env);
    let treasury = Address::generate(&env);

    downgrade_to_v1_config_layout(&env, &f.contract_id, &treasury);

    // A write before `migrate` must carry every other v1 value across.
    f.client.set_dispute_timeout(&f.admin, &172_800_u64);
    assert_eq!(f.client.get_dispute_timeout(), 172_800);
    assert_eq!(f.client.get_arbitration_fee(), 120);
    assert!(f.client.is_resolver_strict());

    f.client.migrate(&f.admin);
    assert_eq!(f.client.get_dispute_timeout(), 172_800);
    assert_eq!(f.client.get_arbitration_fee(), 120);
}
