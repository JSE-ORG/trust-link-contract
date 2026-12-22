#![cfg(test)]
//! Issue #1463: the token allowlist and approved-resolver registry are stored
//! as per-address persistent keys (`AllowedToken(addr)` /
//! `ApprovedResolver(addr)`) plus paged enumeration, replacing the legacy
//! instance-storage `Vec<Address>` entries that were re-serialized on every
//! call. Legacy vectors are drained lazily on first access and by `migrate`.

use crate::test_helpers::setup_contract;
use crate::{ContractError, DataKey};
use soroban_sdk::{testutils::Address as _, Address, Env, Vec};

fn allowlisted(env: &Env, contract_id: &Address, token: &Address) -> bool {
    env.as_contract(contract_id, || {
        crate::storage::is_token_allowlisted(env, token)
    })
}

fn resolver_approved(env: &Env, contract_id: &Address, resolver: &Address) -> bool {
    env.as_contract(contract_id, || {
        crate::storage::is_resolver_approved(env, resolver)
    })
}

#[test]
fn allowed_token_roundtrips_through_per_address_key() {
    let env = Env::default();
    env.mock_all_auths();
    let (contract_id, client, admin, _fee_collector) = setup_contract(&env);

    let token = Address::generate(&env);
    let other = Address::generate(&env);

    assert!(!allowlisted(&env, &contract_id, &token));

    client.add_allowed_token(&admin, &token);
    assert!(allowlisted(&env, &contract_id, &token));
    assert!(!allowlisted(&env, &contract_id, &other));

    // The O(1) membership flag exists in persistent storage.
    env.as_contract(&contract_id, || {
        let key = DataKey::AllowedToken(token.clone());
        assert!(env.storage().persistent().has(&key));
    });

    let tokens = client.get_allowed_tokens();
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens.get(0).unwrap(), token);

    client.remove_allowed_token(&admin, &token);
    assert!(!allowlisted(&env, &contract_id, &token));
    assert!(client.get_allowed_tokens().is_empty());
}

#[test]
fn add_allowed_token_is_idempotent() {
    let env = Env::default();
    env.mock_all_auths();
    let (_contract_id, client, admin, _fee_collector) = setup_contract(&env);

    let token = Address::generate(&env);
    client.add_allowed_token(&admin, &token);
    client.add_allowed_token(&admin, &token);

    assert_eq!(client.get_allowed_tokens().len(), 1);
}

#[test]
fn legacy_token_allowlist_vector_is_drained_on_read() {
    let env = Env::default();
    env.mock_all_auths();
    let (contract_id, client, admin, _fee_collector) = setup_contract(&env);

    let t1 = Address::generate(&env);
    let t2 = Address::generate(&env);

    // Simulate a pre-#1463 deployment: allowlist still lives in the legacy
    // instance-storage vector.
    env.as_contract(&contract_id, || {
        let mut legacy = Vec::new(&env);
        legacy.push_back(t1.clone());
        legacy.push_back(t2.clone());
        env.storage()
            .instance()
            .set(&DataKey::TokenAllowlist, &legacy);
    });

    // First read drains the vector into per-address keys and removes it.
    let tokens = client.get_allowed_tokens();
    assert_eq!(tokens.len(), 2);
    assert!(allowlisted(&env, &contract_id, &t1));
    assert!(allowlisted(&env, &contract_id, &t2));
    env.as_contract(&contract_id, || {
        assert!(!env.storage().instance().has(&DataKey::TokenAllowlist));
    });

    // New writes go to the keyed layout and enumeration stays consistent.
    let t3 = Address::generate(&env);
    client.add_allowed_token(&admin, &t3);
    assert_eq!(client.get_allowed_tokens().len(), 3);
}

#[test]
fn approved_resolver_roundtrips_through_per_address_key() {
    let env = Env::default();
    env.mock_all_auths();
    let (contract_id, client, admin, _fee_collector) = setup_contract(&env);

    let resolver = Address::generate(&env);
    let other = Address::generate(&env);

    assert!(!resolver_approved(&env, &contract_id, &resolver));

    client.add_approved_resolver(&admin, &resolver);
    assert!(resolver_approved(&env, &contract_id, &resolver));
    assert!(!resolver_approved(&env, &contract_id, &other));

    env.as_contract(&contract_id, || {
        let key = DataKey::ApprovedResolver(resolver.clone());
        assert!(env.storage().persistent().has(&key));
    });

    let resolvers = client.get_approved_resolvers();
    assert_eq!(resolvers.len(), 1);
    assert_eq!(resolvers.get(0).unwrap(), resolver);

    client.remove_approved_resolver(&admin, &resolver);
    assert!(!resolver_approved(&env, &contract_id, &resolver));
    assert!(client.get_approved_resolvers().is_empty());

    // Removing an unknown resolver still fails.
    assert_eq!(
        client.try_remove_approved_resolver(&admin, &resolver),
        Err(Ok(ContractError::InvalidAddress))
    );
}

#[test]
fn legacy_resolver_vector_is_drained_on_read() {
    let env = Env::default();
    env.mock_all_auths();
    let (contract_id, client, admin, _fee_collector) = setup_contract(&env);

    let r1 = Address::generate(&env);
    let r2 = Address::generate(&env);

    env.as_contract(&contract_id, || {
        let mut legacy = Vec::new(&env);
        legacy.push_back(r1.clone());
        legacy.push_back(r2.clone());
        env.storage()
            .instance()
            .set(&DataKey::ApprovedResolvers, &legacy);
    });

    let resolvers = client.get_approved_resolvers();
    assert_eq!(resolvers.len(), 2);
    assert!(resolver_approved(&env, &contract_id, &r1));
    assert!(resolver_approved(&env, &contract_id, &r2));
    env.as_contract(&contract_id, || {
        assert!(!env.storage().instance().has(&DataKey::ApprovedResolvers));
    });

    client.remove_approved_resolver(&admin, &r1);
    assert!(!resolver_approved(&env, &contract_id, &r1));
    assert_eq!(client.get_approved_resolvers().len(), 1);
}

#[test]
fn paged_enumeration_preserves_insertion_order_across_pages() {
    let env = Env::default();
    env.mock_all_auths();
    let (_contract_id, client, admin, _fee_collector) = setup_contract(&env);

    // REGISTRY_PAGE_SIZE is 50; add 55 tokens to force a second page.
    let mut expected = Vec::new(&env);
    for _i in 0..55_u32 {
        let token = Address::generate(&env);
        client.add_allowed_token(&admin, &token);
        expected.push_back(token);
    }

    let tokens = client.get_allowed_tokens();
    assert_eq!(tokens.len(), expected.len());
    for i in 0..expected.len() {
        assert_eq!(tokens.get(i).unwrap(), expected.get(i).unwrap());
    }

    // Removing a middle entry keeps the rest in order.
    let middle = expected.get(30).unwrap();
    client.remove_allowed_token(&admin, &middle);
    let tokens = client.get_allowed_tokens();
    assert_eq!(tokens.len(), 54);
    assert!(!tokens.iter().any(|t| t == middle));
}
