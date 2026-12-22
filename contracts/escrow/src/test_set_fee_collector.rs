#![cfg(test)]
//! `set_fee_collector` begins a 2-step change: the pending address is stored
//! but the active `FeeCollector` is unchanged until `accept_fee_collector` is
//! called by the pending address.  This prevents accidental lockouts from typos
//! (#434 / 2-step accept requirement).

use crate::test_helpers::setup_contract;
use crate::{ContractError, DataKey};
use soroban_sdk::{
    testutils::{Address as _, Events as _},
    Address, Env, Symbol, TryFromVal,
};

#[test]
fn set_fee_collector_rejects_zero_address() {
    let env = Env::default();
    env.mock_all_auths();
    let (_contract_id, client, _admin, fee_collector) = setup_contract(&env);

    let res = client.try_set_fee_collector(&crate::zero_address(&env));
    assert_eq!(
        res,
        Err(Ok(ContractError::InvalidAddress)),
        "set_fee_collector must reject the zero address with InvalidAddress",
    );

    // The active collector must be unchanged after the rejected call.
    let stored: Address = env
        .as_contract(&client.address, || {
            crate::storage::read_global_config(&env).fee_collector
        })
        .expect("fee collector still set");
    assert_eq!(stored, fee_collector);
}

#[test]
fn set_fee_collector_stores_pending_address() {
    let env = Env::default();
    env.mock_all_auths();
    let (_contract_id, client, _admin, old_collector) = setup_contract(&env);

    let new_collector = Address::generate(&env);
    client.set_fee_collector(&new_collector);

    // Active fee collector must NOT have changed yet.
    let active: Address = env
        .as_contract(&client.address, || {
            crate::storage::read_global_config(&env).fee_collector
        })
        .expect("active fee collector set");
    assert_eq!(
        active, old_collector,
        "active collector must be unchanged before accept"
    );

    // The pending address must be set.
    let pending: Address = env
        .as_contract(&client.address, || {
            env.storage().instance().get(&DataKey::PendingFeeCollector)
        })
        .expect("pending fee collector set");
    assert_eq!(pending, new_collector);
}

#[test]
fn accept_fee_collector_finalizes_change() {
    let env = Env::default();
    env.mock_all_auths();
    let (_contract_id, client, _admin, _old_collector) = setup_contract(&env);

    let new_collector = Address::generate(&env);
    client.set_fee_collector(&new_collector);
    client.accept_fee_collector(&new_collector);

    // Active fee collector must now be updated.
    let active: Address = env
        .as_contract(&client.address, || {
            crate::storage::read_global_config(&env).fee_collector
        })
        .expect("fee collector set");
    assert_eq!(active, new_collector);

    // Pending slot must be cleared.
    let pending: Option<Address> = env.as_contract(&client.address, || {
        env.storage().instance().get(&DataKey::PendingFeeCollector)
    });
    assert!(
        pending.is_none(),
        "pending fee collector must be cleared after accept"
    );
}

/// Issue #1457: `accept_fee_collector` must not resurrect the obsolete
/// `DataKey::FeeCollector` instance key — the collector lives only in
/// `GlobalConfig`, and any stale copy is removed.
#[test]
fn accept_fee_collector_does_not_write_legacy_key() {
    let env = Env::default();
    env.mock_all_auths();
    let (_contract_id, client, _admin, _old_collector) = setup_contract(&env);

    // Simulate a pre-v3 deployment still carrying the stale legacy key.
    let stale = Address::generate(&env);
    env.as_contract(&client.address, || {
        env.storage().instance().set(&DataKey::FeeCollector, &stale);
    });

    let new_collector = Address::generate(&env);
    client.set_fee_collector(&new_collector);
    client.accept_fee_collector(&new_collector);

    env.as_contract(&client.address, || {
        assert!(
            !env.storage().instance().has(&DataKey::FeeCollector),
            "obsolete DataKey::FeeCollector must not exist after accept"
        );
        assert!(!env.storage().instance().has(&DataKey::PendingFeeCollector));
        assert_eq!(
            crate::storage::read_global_config(&env).fee_collector,
            Some(new_collector.clone())
        );
    });

    // Public config queries report the new collector.
    let config = client.get_contract_config();
    assert_eq!(config.fee_collector, new_collector);
}

#[test]
fn accept_fee_collector_rejects_wrong_caller() {
    let env = Env::default();
    env.mock_all_auths();
    let (_contract_id, client, _admin, _old_collector) = setup_contract(&env);

    let new_collector = Address::generate(&env);
    let impostor = Address::generate(&env);
    client.set_fee_collector(&new_collector);

    let res = client.try_accept_fee_collector(&impostor);
    assert_eq!(res, Err(Ok(ContractError::NotAuthorized)));
}

#[test]
fn accept_fee_collector_rejects_when_no_pending() {
    let env = Env::default();
    env.mock_all_auths();
    let (_contract_id, client, _admin, _fee_collector) = setup_contract(&env);

    let caller = Address::generate(&env);
    let res = client.try_accept_fee_collector(&caller);
    assert_eq!(res, Err(Ok(ContractError::NoPendingFeeCollector)));
}

#[test]
fn set_fee_collector_rejects_the_admin_address() {
    let env = Env::default();
    env.mock_all_auths();
    let (_contract_id, client, admin, fee_collector) = setup_contract(&env);

    let res = client.try_set_fee_collector(&admin);
    assert_eq!(
        res,
        Err(Ok(ContractError::InvalidAddress)),
        "set_fee_collector must reject the admin address with InvalidAddress",
    );

    // The active collector must be unchanged after the rejected call.
    let stored: Address = env
        .as_contract(&client.address, || {
            crate::storage::read_global_config(&env).fee_collector
        })
        .expect("fee collector still set");
    assert_eq!(stored, fee_collector);
}

/// Issue #1067: a missing fee-collector config is `NotInitialized` (35), the
/// same as the treasury path, not `NotAuthorized` (5).
#[test]
fn set_fee_collector_rejects_when_collector_unset() {
    let env = Env::default();
    env.mock_all_auths();
    let (_contract_id, client, _admin, _fee_collector) = setup_contract(&env);

    env.as_contract(&client.address, || {
        crate::storage::update_global_config(&env, |c| c.fee_collector = None);
    });

    let new_collector = Address::generate(&env);
    let res = client.try_set_fee_collector(&new_collector);
    assert_eq!(res, Err(Ok(ContractError::NotInitialized)));
}

#[test]
fn rotation_emits_pending_and_accepted_events() {
    let env = Env::default();
    env.mock_all_auths();
    let (contract_id, client, _admin, _fee_collector) = setup_contract(&env);

    let next_collector = Address::generate(&env);
    client.set_fee_collector(&next_collector);
    client.accept_fee_collector(&next_collector);

    let next_treasury = Address::generate(&env);
    client.set_treasury(&next_treasury);
    client.accept_treasury(&next_treasury);

    let events = env.events().all().filter_by_contract(&contract_id);
    let has_topics = |t0: Symbol, t1: Symbol| {
        events.events().iter().any(|event| match &event.body {
            soroban_sdk::xdr::ContractEventBody::V0(v0) => {
                v0.topics.len() >= 2
                    && Symbol::try_from_val(&env, &v0.topics[0]).ok() == Some(t0.clone())
                    && Symbol::try_from_val(&env, &v0.topics[1]).ok() == Some(t1.clone())
            }
            _ => false,
        })
    };
    assert!(has_topics(
        soroban_sdk::symbol_short!("FeeColl"),
        soroban_sdk::symbol_short!("Pending")
    ));
    assert!(has_topics(
        soroban_sdk::symbol_short!("Treasury"),
        soroban_sdk::symbol_short!("Accepted")
    ));
}
