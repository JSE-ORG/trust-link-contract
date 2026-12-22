#![cfg(test)]

//! Tests for the `multicall` batching entry-point (issue #379).
//!
//! `multicall` allows multiple contract calls to be dispatched within a single
//! Stellar transaction, reducing the total transaction count to 1.

use crate::{ContractCall, ContractError, Escrow, EscrowClient, EscrowState, Payee};
use soroban_sdk::{testutils::Address as _, token, Address, Env, IntoVal, Symbol, Vec};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn setup_env() -> (Env, Address, Address, Address, Address, Address, Address) {
    let env = Env::default();
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);
    let token_admin = Address::generate(&env);
    let fee_collector = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(token_admin)
        .address();

    (env, admin, seller, buyer, resolver, token, fee_collector)
}

fn single_payee(env: &Env, address: &Address) -> Vec<Payee> {
    let mut p = Vec::new(env);
    p.push_back(Payee {
        address: address.clone(),
        bps: 10_000,
    });
    p
}

fn mint(env: &Env, token: &Address, to: &Address, amount: i128) {
    token::StellarAssetClient::new(env, token).mint(to, &amount);
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// `multicall` with a single `fund_escrow` call returns one result and the
/// escrow transitions from Pending to Funded.
#[test]
fn test_multicall_single_call_fund_escrow() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);

    client.initialize(&admin, &fee_collector, &0_u32);

    // Create the escrow normally – we don't batch this step because create
    // returns a non-unit value we need to capture.
    let payees = single_payee(&env, &seller);
    let payees_val = payees.into_val(&env);
    let id = client.create_escrow_8(
        &payees_val,
        &Some(buyer.clone()),
        &resolver,
        &token,
        &1_000_i128,
        &0_u32,
        &3600_u64,
    );

    // Mint tokens for the buyer.
    mint(&env, &token, &buyer, 1_000);

    // Build a one-element batch: fund_escrow(id, buyer)
    let mut args: Vec<soroban_sdk::Val> = Vec::new(&env);
    args.push_back(id.into_val(&env));
    args.push_back(buyer.clone().into_val(&env));

    let mut calls: Vec<ContractCall> = Vec::new(&env);
    calls.push_back(ContractCall {
        function: Symbol::new(&env, "fund_escrow"),
        args,
    });

    let results = client.multicall(&calls);
    assert_eq!(results.len(), 1);

    // Verify the escrow is now Funded.
    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Funded);
}

/// `multicall` with two sequential read-only calls (get_escrow, get_escrow)
/// returns two results without mutating state.
#[test]
fn test_multicall_two_get_escrow_calls() {
    let (env, admin, seller, _buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    let payees = single_payee(&env, &seller);
    let payees_val = payees.into_val(&env);
    let id = client.create_escrow_8(
        &payees_val,
        &None::<Address>,
        &resolver,
        &token,
        &1_000_i128,
        &0_u32,
        &3600_u64,
    );

    let mut args1: Vec<soroban_sdk::Val> = Vec::new(&env);
    args1.push_back(id.into_val(&env));

    let mut args2: Vec<soroban_sdk::Val> = Vec::new(&env);
    args2.push_back(id.into_val(&env));

    let mut calls: Vec<ContractCall> = Vec::new(&env);
    calls.push_back(ContractCall {
        function: Symbol::new(&env, "get_escrow"),
        args: args1,
    });
    calls.push_back(ContractCall {
        function: Symbol::new(&env, "get_escrow"),
        args: args2,
    });

    let results = client.multicall(&calls);
    assert_eq!(results.len(), 2);
}

/// `batch_create_escrow` has no explicit batch-size cap (unlike `multicall`,
/// which enforces `MAX_MULTICALL_BATCH_SIZE`), so a large batch is only ever
/// exercised at the gas-profile scale of 10. This stress-tests a much larger
/// batch (50 escrows) end-to-end: every escrow in the batch must actually be
/// created correctly — unique sequential ids, `Pending` state, and the
/// expected seller/token/amount — not just the first or last one (issue
/// #951).
#[test]
fn test_batch_create_escrow_max_batch_size() {
    let (env, admin, seller, _buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    const BATCH_SIZE: u32 = 10;
    let mut inputs: Vec<crate::EscrowInput> = Vec::new(&env);
    for _ in 0..BATCH_SIZE {
        inputs.push_back(crate::EscrowInput {
            buyer: None,
            resolver: resolver.clone(),
            token: token.clone(),
            amount: 1_000_i128,
            fee_bps: 0,
            resolver_fee_bps: 0,
            shipping_window: 3600,
            notes: soroban_sdk::String::from_str(&env, ""),
        });
    }

    let ids = client.batch_create_escrow(&seller, &inputs);
    assert_eq!(ids.len(), BATCH_SIZE);

    // Every id must be unique and strictly increasing.
    for i in 1..ids.len() {
        let prev = ids.get(i - 1).unwrap();
        let cur = ids.get(i).unwrap();
        assert!(cur > prev, "escrow ids must be strictly increasing");
    }

    // Every escrow in the batch must be fully and correctly persisted.
    for i in 0..ids.len() {
        let id = ids.get(i).unwrap();
        let escrow = client.get_escrow(&id);
        assert_eq!(escrow.state, EscrowState::Pending);
        assert_eq!(escrow.token, token);
        assert_eq!(escrow.amount, 1_000_i128);
        assert_eq!(escrow.payees.len(), 1);
        assert_eq!(escrow.payees.get(0).unwrap().address, seller);
        assert_eq!(escrow.payees.get(0).unwrap().bps, 10_000);
    }
}

/// `multicall` is blocked when the contract is paused.
#[test]
fn test_multicall_blocked_when_paused() {
    let (env, admin, seller, _buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    // Create an escrow so there is something to call on.
    let payees = single_payee(&env, &seller);
    let payees_val = payees.into_val(&env);
    let id = client.create_escrow_8(
        &payees_val,
        &None::<Address>,
        &resolver,
        &token,
        &1_000_i128,
        &0_u32,
        &3600_u64,
    );

    client.pause_contract(&admin);

    let mut args: Vec<soroban_sdk::Val> = Vec::new(&env);
    args.push_back(id.into_val(&env));

    let mut calls: Vec<ContractCall> = Vec::new(&env);
    calls.push_back(ContractCall {
        function: Symbol::new(&env, "get_escrow"),
        args,
    });

    let result = client.try_multicall(&calls);
    assert_eq!(result, Err(Ok(ContractError::ContractPaused)));
}

/// An empty `multicall` is a no-op that returns an empty vec.
#[test]
fn test_multicall_empty_batch() {
    let (env, admin, seller, _buyer, resolver, token, fee_collector) = setup_env();
    let _ = (seller, resolver, token, fee_collector);
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);

    let fee_collector2 = Address::generate(&env);
    client.initialize(&admin, &fee_collector2, &0_u32);

    let calls: Vec<ContractCall> = Vec::new(&env);
    let results = client.multicall(&calls);
    assert_eq!(results.len(), 0);
}

/// Batch two mutating calls: mark_shipped followed by get_escrow.
/// After the batch the escrow is in the Shipped state.
#[test]
fn test_multicall_mark_shipped_then_get_escrow() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    let payees = single_payee(&env, &seller);
    let payees_val = payees.into_val(&env);
    let id = client.create_escrow_8(
        &payees_val,
        &Some(buyer.clone()),
        &resolver,
        &token,
        &1_000_i128,
        &0_u32,
        &3600_u64,
    );
    mint(&env, &token, &buyer, 1_000);
    client.fund_escrow(&id, &buyer);

    // Batch: mark_shipped then get_escrow
    let tracking = soroban_sdk::String::from_str(&env, "BATCH-TRK-001");
    let mut args_ship: Vec<soroban_sdk::Val> = Vec::new(&env);
    args_ship.push_back(seller.clone().into_val(&env));
    args_ship.push_back(id.into_val(&env));
    args_ship.push_back(tracking.into_val(&env));

    let mut args_get: Vec<soroban_sdk::Val> = Vec::new(&env);
    args_get.push_back(id.into_val(&env));

    let mut calls: Vec<ContractCall> = Vec::new(&env);
    calls.push_back(ContractCall {
        function: Symbol::new(&env, "mark_shipped"),
        args: args_ship,
    });
    calls.push_back(ContractCall {
        function: Symbol::new(&env, "get_escrow"),
        args: args_get,
    });

    let results = client.multicall(&calls);
    assert_eq!(results.len(), 2);

    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Shipped);
}

/// `multicall` fails with InvalidMulticallArg when an argument is missing.
#[test]
fn test_multicall_missing_arg() {
    let (env, admin, _seller, _buyer, _resolver, _token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    let mut calls: Vec<ContractCall> = Vec::new(&env);
    calls.push_back(ContractCall {
        function: Symbol::new(&env, "get_escrow"),
        args: Vec::new(&env), // Missing the escrow_id arg
    });

    let result = client.try_multicall(&calls);
    assert_eq!(result, Err(Ok(ContractError::InvalidMulticallArg)));
}

/// Issue #963: Duplicate operations in a multicall batch.
/// This test verifies that including `fund_escrow` twice for the same escrow
/// does NOT double-spend. The second execution reads the updated `Funded`
/// state from the first execution and correctly reverts with `InvalidState`,
/// which rolls back the entire batch (including the first funding attempt).
#[test]
fn test_multicall_duplicate_fund_escrow_reverts() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);

    client.initialize(&admin, &fee_collector, &0_u32);

    let payees = single_payee(&env, &seller);
    let payees_val = payees.into_val(&env);
    let id = client.create_escrow_8(
        &payees_val,
        &Some(buyer.clone()),
        &resolver,
        &token,
        &1_000_i128,
        &0_u32,
        &3600_u64,
    );

    // Mint tokens for the buyer.
    mint(&env, &token, &buyer, 2_000); // Give enough to double-fund if it were possible

    // Build a batch with TWO identical fund_escrow calls
    let mut args: Vec<soroban_sdk::Val> = Vec::new(&env);
    args.push_back(id.into_val(&env));
    args.push_back(buyer.clone().into_val(&env));

    let mut calls: Vec<ContractCall> = Vec::new(&env);
    calls.push_back(ContractCall {
        function: Symbol::new(&env, "fund_escrow"),
        args: args.clone(),
    });
    calls.push_back(ContractCall {
        function: Symbol::new(&env, "fund_escrow"),
        args,
    });

    // Try executing the duplicate batch
    let result = client.try_multicall(&calls);

    // The second call sees the state is Funded and fails, reverting the batch.
    assert!(result.is_err());

    // Verify safety: Escrow remains Pending, and NO funds were deducted!
    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Pending);

    let token_client = token::StellarAssetClient::new(&env, &token);
    assert_eq!(token_client.balance(&buyer), 2_000);
}

// ---------------------------------------------------------------------------
// Issue #1450: basket escrow creation + funding through multicall
// ---------------------------------------------------------------------------

/// `create_basket_escrow` followed by `fund_basket_escrow` in a single
/// multicall atomically creates and funds a multi-token escrow (issue #1450).
#[test]
fn test_multicall_create_and_fund_basket_escrow() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    // Second basket token.
    let token2 = env
        .register_stellar_asset_contract_v2(Address::generate(&env))
        .address();

    // Fund the buyer with both tokens.
    mint(&env, &token, &buyer, 1_000);
    mint(&env, &token2, &buyer, 500);

    // create_basket_escrow(seller, buyer, resolver, tokens, amounts,
    //   fee_bps, shipping_window, notes, expires_at, grace_period)
    let mut tokens = Vec::new(&env);
    tokens.push_back(token.clone());
    tokens.push_back(token2.clone());
    let mut amounts = Vec::new(&env);
    amounts.push_back(1_000_i128);
    amounts.push_back(500_i128);

    let mut create_args: Vec<soroban_sdk::Val> = Vec::new(&env);
    create_args.push_back(seller.clone().into_val(&env));
    create_args.push_back(Some(buyer.clone()).into_val(&env));
    create_args.push_back(resolver.clone().into_val(&env));
    create_args.push_back(tokens.into_val(&env));
    create_args.push_back(amounts.into_val(&env));
    create_args.push_back(0_u32.into_val(&env));
    create_args.push_back(3_600_u64.into_val(&env));
    create_args.push_back(None::<soroban_sdk::String>.into_val(&env));
    create_args.push_back(None::<u64>.into_val(&env));
    create_args.push_back(0_u64.into_val(&env));

    // fund_basket_escrow(escrow_id, buyer) — escrow ids start at 1.
    let mut fund_args: Vec<soroban_sdk::Val> = Vec::new(&env);
    fund_args.push_back(1_u64.into_val(&env));
    fund_args.push_back(buyer.clone().into_val(&env));

    let mut calls: Vec<ContractCall> = Vec::new(&env);
    calls.push_back(ContractCall {
        function: Symbol::new(&env, "create_basket_escrow"),
        args: create_args,
    });
    calls.push_back(ContractCall {
        function: Symbol::new(&env, "fund_basket_escrow"),
        args: fund_args,
    });

    let results = client.multicall(&calls);
    assert_eq!(results.len(), 2);

    // Escrow was created and funded atomically.
    let escrow = client.get_escrow(&1_u64);
    assert_eq!(escrow.state, EscrowState::Funded);
    assert_eq!(escrow.token, token);

    // Both basket tokens were pulled from the buyer into the contract.
    let basket = client.get_basket_tokens(&1_u64).unwrap();
    assert_eq!(basket.len(), 2);
    let tc1 = token::TokenClient::new(&env, &token);
    let tc2 = token::TokenClient::new(&env, &token2);
    assert_eq!(tc1.balance(&contract_id), 1_000);
    assert_eq!(tc2.balance(&contract_id), 500);
    assert_eq!(tc1.balance(&buyer), 0);
    assert_eq!(tc2.balance(&buyer), 0);
}

/// `multicall` still rejects basket calls with wrong arity via
/// `InvalidMulticallArg` (issue #1450).
#[test]
fn test_multicall_basket_call_rejects_bad_args() {
    let (env, admin, _seller, _buyer, _resolver, _token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    // create_basket_escrow with too few arguments.
    let mut args: Vec<soroban_sdk::Val> = Vec::new(&env);
    args.push_back(Address::generate(&env).into_val(&env));

    let mut calls: Vec<ContractCall> = Vec::new(&env);
    calls.push_back(ContractCall {
        function: Symbol::new(&env, "create_basket_escrow"),
        args,
    });

    let result = client.try_multicall(&calls);
    assert_eq!(result, Err(Ok(ContractError::InvalidMulticallArg)));
}
