#![cfg(test)]

//! Tests for query improvements addressing issues #823, #824, #825, #826

use crate::test_helpers::{create_funded_escrow, setup_contract};
use crate::{Payee, ResolutionType};
use soroban_sdk::{testutils::Address as _, Address, BytesN, Env, IntoVal, String, Symbol, Vec};

fn register_token(env: &Env) -> Address {
    let token_admin = Address::generate(env);
    env.register_stellar_asset_contract_v2(token_admin)
        .address()
}

fn mint_tokens(env: &Env, token: &Address, to: &Address, amount: i128) {
    let sac = soroban_sdk::token::StellarAssetClient::new(env, token);
    sac.mint(to, &amount);
}

fn private_query_fixture(
    env: &Env,
) -> (
    crate::EscrowClient<'_>,
    u64,
    Address,
    Address,
    Address,
    Address,
) {
    let token = register_token(env);
    let (contract_id, client, admin, _fee_collector) = setup_contract(env);
    let seller = Address::generate(env);
    let buyer = Address::generate(env);
    let resolver = Address::generate(env);
    let id = create_funded_escrow(
        env, &client, &seller, &buyer, &resolver, &token, 1_000, 100, 3_600,
    );

    env.as_contract(&contract_id, || {
        let mut escrow = crate::internal::load_escrow(env, id).unwrap();
        escrow.notes = String::from_str(env, "private escrow notes");
        crate::storage::write_escrow_data(env, id, &escrow);
    });

    (client, id, admin, seller, buyer, resolver)
}

#[test]
fn private_escrow_query_returns_full_notes_to_privileged_roles() {
    let env = Env::default();
    env.mock_all_auths();
    let (client, id, admin, seller, buyer, resolver) = private_query_fixture(&env);
    let expected = client.get_escrow(&id);

    for caller in [&admin, &seller, &buyer, &resolver] {
        assert_eq!(client.get_escrow_private(caller, &id), expected);
    }
}

#[test]
fn private_escrow_query_masks_only_notes_for_authenticated_random_caller() {
    let env = Env::default();
    env.mock_all_auths();
    let (client, id, _admin, _seller, _buyer, _resolver) = private_query_fixture(&env);
    let caller = Address::generate(&env);
    let original = client.get_escrow(&id);
    let mut expected = original.clone();
    expected.notes = String::from_str(&env, "");

    assert_eq!(client.get_escrow_private(&caller, &id), expected);
    assert_eq!(client.get_escrow(&id), original);
}

#[test]
fn private_escrow_query_requires_caller_authentication() {
    let env = Env::default();
    env.mock_all_auths();
    let (client, id, _admin, _seller, _buyer, _resolver) = private_query_fixture(&env);
    let caller = Address::generate(&env);
    env.mock_auths(&[]);

    assert!(client.try_get_escrow_private(&caller, &id).is_err());
}

#[test]
fn public_escrow_query_keeps_returning_original_notes() {
    let env = Env::default();
    env.mock_all_auths();
    let (client, id, _admin, _seller, _buyer, _resolver) = private_query_fixture(&env);

    assert_eq!(
        client.get_escrow(&id).notes,
        String::from_str(&env, "private escrow notes")
    );
}

// ── Issue #823: get_escrows_by_buyer fallback scan without TTL extension ─────

#[test]
fn test_get_escrows_by_buyer_fallback_without_ttl_extension() {
    // The fallback scan should not extend TTL for non-matching escrows
    let env = Env::default();
    env.mock_all_auths();

    let token = register_token(&env);
    let (_contract_id, client, _admin, _fee_collector) = setup_contract(&env);

    let seller = Address::generate(&env);
    let buyer_target = Address::generate(&env);
    let buyer_other = Address::generate(&env);
    let resolver = Address::generate(&env);

    // Create escrows without funding to force fallback scan (no index)
    let mut payees = Vec::new(&env);
    payees.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_val = payees.into_val(&env);

    // Create 15 escrows: 5 for target buyer, 10 for other buyer
    let mut target_ids = Vec::new(&env);
    for _ in 0..5 {
        let id = client.create_escrow_8(
            &payees_val,
            &Some(buyer_target.clone()),
            &resolver,
            &token,
            &1000_i128,
            &100_u32,
            &3600_u64,
        );
        target_ids.push_back(id);
    }

    for _ in 0..10 {
        let _id = client.create_escrow_8(
            &payees_val,
            &Some(buyer_other.clone()),
            &resolver,
            &token,
            &1000_i128,
            &100_u32,
            &3600_u64,
        );
    }

    // Query performs deterministic index read (no fallback linear scan).
    assert_eq!(client.get_escrows_by_buyer(&buyer_target).len(), 0);

    // Backfill the explicit range so target buyer's escrows are indexed.
    assert_eq!(client.backfill_buyer_index_range(&1, &15), 15);
    let result = client.get_escrows_by_buyer(&buyer_target);
    assert_eq!(result.len(), 5);
    for i in 0..5 {
        let expected_id = target_ids.get(i).unwrap();
        assert_eq!(result.get(i).unwrap(), expected_id);
    }
}

#[test]
fn test_get_escrows_by_buyer_with_index() {
    // When index exists (after funding), it should use the index path
    let env = Env::default();
    env.mock_all_auths();

    let token = register_token(&env);
    let (_contract_id, client, _admin, _fee_collector) = setup_contract(&env);

    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);

    // Create funded escrows - this populates the buyer index
    let id1 = create_funded_escrow(
        &env, &client, &seller, &buyer, &resolver, &token, 1000, 100, 3600,
    );
    let id2 = create_funded_escrow(
        &env, &client, &seller, &buyer, &resolver, &token, 2000, 100, 3600,
    );

    let result = client.get_escrows_by_buyer(&buyer);
    assert_eq!(result.len(), 2);
    assert_eq!(result.get(0).unwrap(), id1);
    assert_eq!(result.get(1).unwrap(), id2);
}

// ── Issue #824: get_state_history returns EscrowNotFound for missing escrow ──

#[test]
fn test_get_state_history_missing_escrow() {
    let env = Env::default();
    env.mock_all_auths();

    let (_contract_id, client, _admin, _fee_collector) = setup_contract(&env);

    // Query non-existent escrow should return EscrowNotFound
    let result = client.try_get_state_history(&999_u64);
    assert!(result.is_err());
}

#[test]
fn test_get_state_history_new_escrow() {
    let env = Env::default();
    env.mock_all_auths();

    let token = register_token(&env);
    let (_contract_id, client, _admin, _fee_collector) = setup_contract(&env);

    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);

    // Create a new escrow - it should have at least Pending state in history
    let id = create_funded_escrow(
        &env, &client, &seller, &buyer, &resolver, &token, 1000, 100, 3600,
    );

    let history = client.get_state_history(&id);
    // New escrow should have history with at least Pending and Funded states
    assert!(!history.is_empty());
}

// ── Issue #825: get_basket_tokens distinguishes missing vs single-token ──────

#[test]
fn test_get_basket_tokens_missing_escrow() {
    let env = Env::default();
    env.mock_all_auths();

    let (_contract_id, client, _admin, _fee_collector) = setup_contract(&env);

    // Missing escrow should return None
    let result = client.get_basket_tokens(&999_u64);
    assert!(result.is_none());
}

#[test]
fn test_get_basket_tokens_single_token_escrow() {
    let env = Env::default();
    env.mock_all_auths();

    let token = register_token(&env);
    let (_contract_id, client, _admin, _fee_collector) = setup_contract(&env);

    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);

    mint_tokens(&env, &token, &buyer, 1000);

    // Create single-token escrow (not basket)
    let mut payees = Vec::new(&env);
    payees.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_val = payees.into_val(&env);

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

    // Single-token escrow returns Some(empty Vec)
    let result = client.get_basket_tokens(&id);
    assert!(result.is_some());
    assert_eq!(result.unwrap().len(), 0);
}

#[test]
fn test_get_resolver_votes_with_fifty_votes() {
    let env = Env::default();
    env.mock_all_auths();

    let token = register_token(&env);
    let (_contract_id, client, _admin, _fee_collector) = setup_contract(&env);
    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let mut resolvers = Vec::new(&env);
    for _ in 0..50 {
        resolvers.push_back(Address::generate(&env));
    }

    mint_tokens(&env, &token, &buyer, 1_000);
    let escrow_id = client.create_escrow_multi(
        &seller,
        &Some(buyer.clone()),
        &resolvers,
        &50_u32,
        &token,
        &1_000_i128,
        &0_u32,
        &3_600_u64,
    );
    client.fund_escrow(&escrow_id, &buyer);
    client.raise_dispute(
        &buyer,
        &escrow_id,
        &Symbol::new(&env, "ITEM_NOT_RECEIVED"),
        &soroban_sdk::Bytes::from_slice(&env, b"not received"),
        &BytesN::from_array(&env, &[1; 32]),
    );

    for resolver in resolvers.iter() {
        client.vote(&resolver, &escrow_id, &ResolutionType::Release);
    }

    let votes = client.get_resolver_votes(&escrow_id);
    assert_eq!(votes.len(), 50);
    for index in 0..50 {
        assert_eq!(
            votes.get(index).unwrap().resolver,
            resolvers.get(index).unwrap()
        );
    }
}

// ── Issue #826: get_escrows_by_ids enforces input length cap ─────────────────

#[test]
fn test_get_escrows_by_ids_respects_cap() {
    let env = Env::default();
    env.mock_all_auths();

    let token = register_token(&env);
    let (_contract_id, client, _admin, _fee_collector) = setup_contract(&env);

    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);

    // Create 10 escrows
    let mut created_ids = Vec::new(&env);
    for _ in 0..10 {
        let id = create_funded_escrow(
            &env, &client, &seller, &buyer, &resolver, &token, 1000, 100, 3600,
        );
        created_ids.push_back(id);
    }

    // Build query with 60 IDs (exceeds MAX_IDS_PER_QUERY = 50)
    let mut ids = Vec::new(&env);
    for i in 0..10 {
        ids.push_back(created_ids.get(i).unwrap());
    }
    // Add 50 more dummy IDs
    for i in 1000..1050 {
        ids.push_back(i);
    }

    assert_eq!(ids.len(), 60);

    // Should only return first 50 results (the cap)
    let results = client.get_escrows_by_ids(&ids);
    assert_eq!(results.len(), 50);

    // First 10 should be Some (our created escrows)
    for i in 0..10 {
        assert!(results.get(i).unwrap().is_some());
    }
}

#[test]
fn test_get_escrows_by_ids_under_cap() {
    let env = Env::default();
    env.mock_all_auths();

    let token = register_token(&env);
    let (_contract_id, client, _admin, _fee_collector) = setup_contract(&env);

    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);

    // Create 5 escrows
    let mut ids = Vec::new(&env);
    for _ in 0..5 {
        let id = create_funded_escrow(
            &env, &client, &seller, &buyer, &resolver, &token, 1000, 100, 3600,
        );
        ids.push_back(id);
    }

    // Query with 5 IDs (under cap)
    let results = client.get_escrows_by_ids(&ids);
    assert_eq!(results.len(), 5);

    // All should be present
    for i in 0..5 {
        assert!(results.get(i).unwrap().is_some());
    }
}

// ── Basket token balance inspection ─────────────────────────────────────────

#[test]
fn test_get_basket_balances_before_and_after_funding() {
    let env = Env::default();
    env.mock_all_auths();

    let (_contract_id, client, _admin, _fee_collector) = setup_contract(&env);
    let primary = register_token(&env);
    let secondary = register_token(&env);
    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);

    let mut tokens = Vec::new(&env);
    tokens.push_back(primary.clone());
    tokens.push_back(secondary.clone());
    let mut amounts = Vec::new(&env);
    amounts.push_back(1_000_i128);
    amounts.push_back(500_i128);

    let escrow_id = client.create_basket_escrow(
        &seller,
        &Some(buyer.clone()),
        &resolver,
        &tokens,
        &amounts,
        &0_u32,
        &3600_u64,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    let before = client.get_basket_balances(&escrow_id);
    assert_eq!(before.len(), 2);
    assert_eq!(before.get(0).unwrap().token, primary);
    assert_eq!(before.get(0).unwrap().pledged_amount, 1_000);
    assert_eq!(before.get(0).unwrap().contract_balance, 0);
    assert_eq!(before.get(1).unwrap().token, secondary);
    assert_eq!(before.get(1).unwrap().pledged_amount, 500);
    assert_eq!(before.get(1).unwrap().contract_balance, 0);

    mint_tokens(&env, &primary, &buyer, 1_000);
    mint_tokens(&env, &secondary, &buyer, 500);
    client.fund_basket_escrow(&escrow_id, &buyer);

    let after = client.get_basket_balances(&escrow_id);
    assert_eq!(after.len(), 2);
    assert_eq!(after.get(0).unwrap().pledged_amount, 1_000);
    assert_eq!(after.get(0).unwrap().contract_balance, 1_000);
    assert_eq!(after.get(1).unwrap().pledged_amount, 500);
    assert_eq!(after.get(1).unwrap().contract_balance, 500);
}

#[test]
fn test_get_basket_balances_missing_escrow() {
    let env = Env::default();
    env.mock_all_auths();
    let (_contract_id, client, _admin, _fee_collector) = setup_contract(&env);

    assert_eq!(
        client.try_get_basket_balances(&42_u64),
        Err(Ok(crate::ContractError::EscrowNotFound))
    );
}

#[test]
fn test_get_basket_balances_empty_for_single_token_escrow() {
    let env = Env::default();
    env.mock_all_auths();

    let token = register_token(&env);
    let (_contract_id, client, _admin, _fee_collector) = setup_contract(&env);
    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);

    let escrow_id = create_funded_escrow(
        &env, &client, &seller, &buyer, &resolver, &token, 1_000, 100, 3600,
    );

    assert_eq!(client.get_basket_balances(&escrow_id).len(), 0);
}
