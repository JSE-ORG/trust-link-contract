#![cfg(test)]

use crate::test_helpers::{create_funded_escrow, setup_contract};
use soroban_sdk::{
    symbol_short,
    testutils::{Address as _, Events as _, Ledger as _},
    Address, Env, Symbol, TryFromVal,
};

fn register_token(env: &Env) -> Address {
    let token_admin = Address::generate(env);
    env.register_stellar_asset_contract_v2(token_admin)
        .address()
}

#[test]
fn test_prune_terminal_escrows_keeps_only_active_and_preserves_history() {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_timestamp(1_000);

    let token = register_token(&env);
    let (contract_id, client, _admin, _fee_collector) = setup_contract(&env);

    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);

    // Create 30 escrows for the same seller.
    let mut ids = soroban_sdk::Vec::new(&env);
    for _ in 0..30_u32 {
        let id = create_funded_escrow(
            &env, &client, &seller, &buyer, &resolver, &token, 1_000, 0, 3_600,
        );
        ids.push_back(id);
    }

    // Advance past the dispute window so mark_shipped + confirm_delivery succeed for the first 28.
    env.ledger()
        .set_timestamp(1_000 + crate::DISPUTE_WINDOW + 1);
    let mut active_ids = soroban_sdk::Vec::new(&env);
    let tracking = soroban_sdk::String::from_str(&env, "TRACK-ACTIVE");
    for i in 0..30_u32 {
        let id = ids.get(i).unwrap();
        if i < 28 {
            client.mark_shipped(&seller, &id, &tracking);
            client.confirm_delivery(&buyer, &id, &true);
        } else {
            active_ids.push_back(id);
        }
    }

    // Zero limit is a no-op.
    assert_eq!(client.prune_terminal_escrows(&seller, &0), 0);

    // Prune up to 50 entries from the seller's active index.
    let pruned = client.prune_terminal_escrows(&seller, &50);
    assert_eq!(pruned, 28);

    // IndexPruned event was emitted by prune_terminal_escrows (check before subsequent calls).
    let emitted = env.events().all().filter_by_contract(&contract_id);
    let found = emitted.events().iter().any(|event| {
        let soroban_sdk::xdr::ContractEventBody::V0(body) = &event.body;
        let [first, second] = body.topics.as_slice() else {
            return false;
        };
        Symbol::try_from_val(&env, first).ok() == Some(symbol_short!("Index"))
            && Symbol::try_from_val(&env, second).ok() == Some(symbol_short!("Pruned"))
    });
    assert!(found, "expected IndexPruned event to be emitted");

    // Active vendor index returns strictly the 2 open escrows.
    let active = client.get_active_escrows_by_vendor(&seller, &0, &50);
    assert_eq!(active, active_ids);

    // Full-history vendor index retains all 30 escrows in original ascending order.
    let history = client.get_escrows_by_vendor(&seller, &0, &50);
    assert_eq!(history.len(), 30);
    for i in 0..30_u32 {
        assert_eq!(history.get(i).unwrap(), u64::from(i) + 1);
    }
}

#[test]
fn test_prune_terminal_escrows_25_complete_23_leaves_2() {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_timestamp(1_000);

    let token = register_token(&env);
    let (_contract_id, client, _admin, _fee_collector) = setup_contract(&env);

    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);

    let mut ids = soroban_sdk::Vec::new(&env);
    for _ in 0..25_u32 {
        let id = create_funded_escrow(
            &env, &client, &seller, &buyer, &resolver, &token, 500, 0, 3_600,
        );
        ids.push_back(id);
    }

    env.ledger()
        .set_timestamp(1_000 + crate::DISPUTE_WINDOW + 1);
    let mut expected_active = soroban_sdk::Vec::new(&env);
    let tracking = soroban_sdk::String::from_str(&env, "TRACK-ACTIVE");
    for i in 0..25_u32 {
        let id = ids.get(i).unwrap();
        if i < 23 {
            client.mark_shipped(&seller, &id, &tracking);
            client.confirm_delivery(&buyer, &id, &true);
        } else {
            expected_active.push_back(id);
        }
    }

    assert_eq!(client.prune_terminal_escrows(&seller, &50), 23);
    assert_eq!(
        client.get_active_escrows_by_vendor(&seller, &0, &50),
        expected_active
    );
    assert_eq!(client.get_escrows_by_vendor(&seller, &0, &50).len(), 25);

    // Calling prune again is a no-op.
    assert_eq!(client.prune_terminal_escrows(&seller, &50), 0);
}
