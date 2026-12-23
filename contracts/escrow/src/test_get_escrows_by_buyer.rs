#![cfg(test)]

use crate::test_helpers::{create_funded_escrow, setup_contract};
use crate::Payee;
use soroban_sdk::{testutils::Address as _, Address, Env, IntoVal, Vec};

fn register_token(env: &Env) -> Address {
    let token_admin = Address::generate(env);
    env.register_stellar_asset_contract_v2(token_admin)
        .address()
}

fn mint_tokens(env: &Env, token: &Address, to: &Address, amount: i128) {
    let sac = soroban_sdk::token::StellarAssetClient::new(env, token);
    sac.mint(to, &amount);
}

#[test]
fn test_get_escrows_by_buyer() {
    let env = Env::default();
    env.mock_all_auths();

    let token = register_token(&env);
    let (_contract_id, client, _admin, _fee_collector) = setup_contract(&env);

    let seller = Address::generate(&env);
    let buyer_1 = Address::generate(&env);
    let buyer_2 = Address::generate(&env);
    let resolver = Address::generate(&env);

    // Create 2 escrows for buyer 1
    let id1 = create_funded_escrow(
        &env, &client, &seller, &buyer_1, &resolver, &token, 1000, 100, 3600,
    );
    let id2 = create_funded_escrow(
        &env, &client, &seller, &buyer_1, &resolver, &token, 2000, 100, 3600,
    );

    // Create 1 escrow for buyer 2
    let id3 = create_funded_escrow(
        &env, &client, &seller, &buyer_2, &resolver, &token, 3000, 100, 3600,
    );

    // Create 1 pending escrow (no buyer yet)
    let mut payees_47 = Vec::new(&env);
    payees_47.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_val = payees_47.into_val(&env);
    let _id4 = client.create_escrow_8(
        &payees_val,
        &None::<Address>,
        &resolver,
        &token,
        &4000_i128,
        &100_u32,
        &3600_u64,
    );

    // Check escrows for buyer 1
    let escrows_1 = client.get_escrows_by_buyer(&buyer_1);
    assert_eq!(escrows_1.len(), 2);
    assert_eq!(escrows_1.get(0).unwrap(), id1);
    assert_eq!(escrows_1.get(1).unwrap(), id2);

    // Check escrows for buyer 2
    let escrows_2 = client.get_escrows_by_buyer(&buyer_2);
    assert_eq!(escrows_2.len(), 1);
    assert_eq!(escrows_2.get(0).unwrap(), id3);

    // Check escrows for a buyer with no escrows
    let buyer_3 = Address::generate(&env);
    let escrows_3 = client.get_escrows_by_buyer(&buyer_3);
    assert_eq!(escrows_3.len(), 0);
}

#[test]
fn test_buyer_index_populated_on_fund() {
    let env = Env::default();
    env.mock_all_auths();

    let token = register_token(&env);
    let (_contract_id, client, _admin, _fee_collector) = setup_contract(&env);

    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);

    mint_tokens(&env, &token, &buyer, 1000);

    let mut payees_46 = Vec::new(&env);
    payees_46.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_val = payees_46.into_val(&env);
    let id = client.create_escrow_8(
        &payees_val,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &100_u32,
        &3600_u64,
    );
    client.fund_escrow(&id, &buyer);

    let escrows = client.get_escrows_by_buyer(&buyer);
    assert_eq!(escrows.len(), 1);
    assert_eq!(escrows.get(0).unwrap(), id);
}

#[test]
fn test_get_escrows_by_buyer_no_linear_scan_and_backfill() {
    let env = Env::default();
    env.mock_all_auths();

    let token = register_token(&env);
    let (_contract_id, client, _admin, _fee_collector) = setup_contract(&env);

    let seller = Address::generate(&env);
    let buyer_1 = Address::generate(&env);
    let buyer_2 = Address::generate(&env);
    let resolver = Address::generate(&env);

    // Create escrows with buyers specified but DO NOT fund them, so no
    // BuyerEscrow index entry is written automatically.
    let id1 = client.create_escrow_8(
        &seller.clone().into_val(&env),
        &Some(buyer_1.clone()),
        &resolver,
        &token,
        &1000_i128,
        &100_u32,
        &3600_u64,
    );
    let id2 = client.create_escrow_8(
        &seller.clone().into_val(&env),
        &Some(buyer_1.clone()),
        &resolver,
        &token,
        &2000_i128,
        &100_u32,
        &3600_u64,
    );
    let id3 = client.create_escrow_8(
        &seller.clone().into_val(&env),
        &Some(buyer_2.clone()),
        &resolver,
        &token,
        &3000_i128,
        &100_u32,
        &3600_u64,
    );

    // Deterministic index read does NOT perform a linear scan.
    assert_eq!(client.get_escrows_by_buyer(&buyer_1).len(), 0);
    assert_eq!(client.get_escrows_by_buyer(&buyer_2).len(), 0);

    // Explicit migration helper backfills the index range.
    let backfilled = client.backfill_buyer_index_range(&id1, &id3);
    assert_eq!(backfilled, 3);

    // Calling backfill again is idempotent (no duplicate entries).
    assert_eq!(client.backfill_buyer_index_range(&id1, &id3), 0);

    let escrows_1 = client.get_escrows_by_buyer(&buyer_1);
    assert_eq!(escrows_1.len(), 2);
    assert_eq!(escrows_1.get(0).unwrap(), id1);
    assert_eq!(escrows_1.get(1).unwrap(), id2);

    let escrows_2 = client.get_escrows_by_buyer(&buyer_2);
    assert_eq!(escrows_2.len(), 1);
    assert_eq!(escrows_2.get(0).unwrap(), id3);

    // Unknown buyer gets empty result
    let buyer_3 = Address::generate(&env);
    assert_eq!(client.get_escrows_by_buyer(&buyer_3).len(), 0);
}

#[test]
fn test_backfill_buyer_index_range_many_escrows() {
    let env = Env::default();
    env.mock_all_auths();

    let token = register_token(&env);
    let (_contract_id, client, _admin, _fee_collector) = setup_contract(&env);

    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);

    // Create 15 escrows for the same buyer without funding.
    let mut expected_ids: Vec<u64> = Vec::new(&env);
    for _ in 0..15 {
        let id = client.create_escrow_8(
            &seller.clone().into_val(&env),
            &Some(buyer.clone()),
            &resolver,
            &token,
            &1000_i128,
            &100_u32,
            &3600_u64,
        );
        expected_ids.push_back(id);
    }

    // Create 5 escrows for a different buyer (should not appear in buyer's results)
    let other_buyer = Address::generate(&env);
    for _ in 0..5 {
        let _id = client.create_escrow_8(
            &seller.clone().into_val(&env),
            &Some(other_buyer.clone()),
            &resolver,
            &token,
            &1000_i128,
            &100_u32,
            &3600_u64,
        );
    }

    assert_eq!(client.get_escrows_by_buyer(&buyer).len(), 0);
    let backfilled = client.backfill_buyer_index_range(&1, &20);
    assert_eq!(backfilled, 20);

    let escrows = client.get_escrows_by_buyer(&buyer);
    assert_eq!(escrows.len(), 15);
    for i in 0..15 {
        assert_eq!(escrows.get(i).unwrap(), expected_ids.get(i).unwrap());
    }
}

/// After clearing a buyer's index, `get_escrows_by_buyer` returns empty until
/// `backfill_buyer_index_range` restores the exact ascending IDs.
#[test]
fn test_backfill_restores_cleared_buyer_index() {
    let env = Env::default();
    env.mock_all_auths();

    let token = register_token(&env);
    let (_contract_id, client, _admin, _fee_collector) = setup_contract(&env);

    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let other = Address::generate(&env);
    let resolver = Address::generate(&env);

    let mut expected = Vec::new(&env);
    for i in 0..12_u32 {
        let id = create_funded_escrow(
            &env, &client, &seller, &buyer, &resolver, &token, 1000, 100, 3600,
        );
        expected.push_back(id);
        if i % 3 == 0 {
            create_funded_escrow(
                &env, &client, &seller, &other, &resolver, &token, 1000, 100, 3600,
            );
        }
    }

    let via_index = client.get_escrows_by_buyer(&buyer);
    assert_eq!(via_index, expected);

    // Clear the buyer's index: deterministic read returns empty (no linear scan).
    env.as_contract(&client.address, || {
        crate::storage::write_buyer_escrow_index(&env, &buyer, &Vec::new(&env));
    });
    assert_eq!(client.get_escrows_by_buyer(&buyer).len(), 0);

    // Backfill restores the exact IDs in ascending order.
    let count = client.backfill_buyer_index_range(&1, &16);
    assert_eq!(count, 12);
    assert_eq!(client.get_escrows_by_buyer(&buyer), via_index);

    // Invalid ranges are rejected cleanly.
    assert_eq!(
        client.try_backfill_buyer_index_range(&0, &5),
        Err(Ok(crate::ContractError::InvalidAmount))
    );
    assert_eq!(
        client.try_backfill_buyer_index_range(&10, &5),
        Err(Ok(crate::ContractError::InvalidAmount))
    );
}
