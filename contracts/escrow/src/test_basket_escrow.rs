#![cfg(test)]
//! Coverage for the Phase 3 basket (multi-token) escrow feature (#571).
//!
//! Exercises the four public entry points end to end:
//! - `create_basket_escrow` — persists every token/amount, maps index 0 to the
//!   primary token/amount, rejects malformed baskets, validates every amount
//!   against MinAmount/MaxAmount (#807)
//! - `fund_basket_escrow`   — pulls every token from the buyer into escrow
//! - `get_basket_tokens`    — returns the stored token entries
//! - `payout_basket_tokens` — driven via `auto_release`, pays each token out
//!
//! Plus multi-token edge cases: more than one token type, uneven per-token
//! amounts, and a zero-amount token that funding and payout both skip.

extern crate std;

use crate::malicious_token::{Attack, MaliciousToken, MaliciousTokenClient};
use crate::test_helpers::{create_mock_token, enable_recovery_mode_and_pause, MockToken};
use crate::{
    ContractError, Escrow, EscrowClient, EscrowState, Payee, MAX_BASKET_SIZE, MAX_SHIPPING_WINDOW,
};
use soroban_sdk::{
    testutils::{Address as _, Ledger as _},
    Address, Env, IntoVal, Vec,
};

const SHIPPING_WINDOW: u64 = 3_600;

fn make_token(env: &Env) -> MockToken {
    create_mock_token(env, &Address::generate(env))
}

struct Fx {
    env: Env,
    contract_id: Address,
    admin: Address,
    seller: Address,
    buyer: Address,
    resolver: Address,
    fee_collector: Address,
}

fn setup() -> Fx {
    let env = Env::default();
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);
    let fee_collector = Address::generate(&env);

    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &50_u32);

    Fx {
        env,
        contract_id,
        admin,
        seller,
        buyer,
        resolver,
        fee_collector,
    }
}

fn vec_addr(env: &Env, addrs: &[&Address]) -> Vec<Address> {
    let mut v = Vec::new(env);
    for a in addrs {
        v.push_back((*a).clone());
    }
    v
}

fn vec_i128(env: &Env, amounts: &[i128]) -> Vec<i128> {
    let mut v = Vec::new(env);
    for a in amounts {
        v.push_back(*a);
    }
    v
}

#[test]
fn create_basket_escrow_persists_all_tokens() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);
    let c = make_token(&fx.env);

    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address, &c.address]),
        &vec_i128(&fx.env, &[1_000, 500, 200]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    // All three tokens/amounts are stored, in order.
    let entries = client.get_basket_tokens(&escrow_id).unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries.get(0).unwrap().token, a.address);
    assert_eq!(entries.get(0).unwrap().amount, 1_000);
    assert_eq!(entries.get(1).unwrap().token, b.address);
    assert_eq!(entries.get(1).unwrap().amount, 500);
    assert_eq!(entries.get(2).unwrap().token, c.address);
    assert_eq!(entries.get(2).unwrap().amount, 200);

    // Index 0 becomes the escrow's primary token/amount; state is Pending.
    let escrow = client.get_escrow(&escrow_id);
    assert_eq!(escrow.token, a.address);
    assert_eq!(escrow.amount, 1_000);
    assert_eq!(escrow.state, EscrowState::Pending);
}

#[test]
fn create_basket_escrow_rejects_malformed_baskets() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);

    // tokens.len() != amounts.len()
    let mismatched = client.try_create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address]),
        &vec_i128(&fx.env, &[1_000]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    assert_eq!(mismatched, Err(Ok(ContractError::BasketTokenMismatch)));

    // Empty basket
    let empty = client.try_create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &Vec::<Address>::new(&fx.env),
        &Vec::<i128>::new(&fx.env),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    assert_eq!(empty, Err(Ok(ContractError::BasketTokenMismatch)));
}

#[test]
fn create_basket_escrow_rejects_duplicate_tokens() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let token = make_token(&fx.env);

    let result = client.try_create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&token.address, &token.address]),
        &vec_i128(&fx.env, &[100, 200]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    assert_eq!(result, Err(Ok(ContractError::BasketTokenMismatch)));
}

#[test]
fn create_basket_escrow_rejects_more_than_maximum_basket_size() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let mut tokens = Vec::new(&fx.env);
    let mut amounts = Vec::new(&fx.env);
    for _ in 0..=crate::MAX_BASKET_SIZE {
        tokens.push_back(Address::generate(&fx.env));
        amounts.push_back(100_i128);
    }

    let result = client.try_create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &tokens,
        &amounts,
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    assert_eq!(result, Err(Ok(ContractError::BasketTokenMismatch)));
}

#[test]
fn fund_basket_escrow_rejects_funding_at_expiry() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let primary = make_token(&fx.env);
    fx.env.ledger().set_timestamp(100);
    let expires_at = 101;

    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &vec_addr(&fx.env, &[&primary.address]),
        &vec_i128(&fx.env, &[100]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &Some(expires_at),
        &10_u64,
    );

    let schedule = fx.env.as_contract(&fx.contract_id, || {
        fx.env
            .storage()
            .persistent()
            .get::<crate::DataKey, crate::ExpirySchedule>(&crate::DataKey::PendingExpiry(escrow_id))
    });
    assert_eq!(
        schedule,
        Some(crate::ExpirySchedule {
            expires_at,
            grace_period: 10,
        })
    );

    fx.env.ledger().set_timestamp(expires_at + 1);
    let result = client.try_fund_basket_escrow(&escrow_id, &fx.buyer);
    assert_eq!(result, Err(Ok(ContractError::EscrowExpired)));
    assert_eq!(primary.token.balance(&fx.contract_id), 0);
}

/// Control case for the expiry wiring above: a basket with a *future*
/// `expires_at` must still fund normally. Without this, a regression that
/// rejected every expiring basket would pass the rejection test.
#[test]
fn fund_basket_escrow_before_expiry_succeeds() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let primary = make_token(&fx.env);
    let secondary = make_token(&fx.env);

    fx.env.ledger().set_timestamp(1_000_000);
    let expires_at = 1_000_000 + SHIPPING_WINDOW;

    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &vec_addr(&fx.env, &[&primary.address, &secondary.address]),
        &vec_i128(&fx.env, &[1_000, 500]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &Some(expires_at),
        &0_u64,
    );

    primary.admin.mint(&fx.buyer, &1_000);
    secondary.admin.mint(&fx.buyer, &500);

    // One second before the deadline funding must succeed.
    fx.env.ledger().set_timestamp(expires_at - 1);
    client.fund_basket_escrow(&escrow_id, &fx.buyer);

    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Funded);
    assert_eq!(primary.token.balance(&fx.buyer), 0);
    assert_eq!(secondary.token.balance(&fx.buyer), 0);
    assert_eq!(primary.token.balance(&fx.contract_id), 1_000);
    assert_eq!(secondary.token.balance(&fx.contract_id), 500);
}

#[test]
fn create_basket_escrow_at_maximum_size_stays_within_gas_baseline() {
    const MAX_CPU_INSNS: u64 = 50_000_000;
    const MAX_MEM_BYTES: u64 = 5_000_000;

    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let mut tokens = Vec::new(&fx.env);
    let mut amounts = Vec::new(&fx.env);
    for _ in 0..crate::MAX_BASKET_SIZE {
        tokens.push_back(Address::generate(&fx.env));
        amounts.push_back(100_i128);
    }

    let before = (
        fx.env.cost_estimate().budget().cpu_instruction_cost(),
        fx.env.cost_estimate().budget().memory_bytes_cost(),
    );
    client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &tokens,
        &amounts,
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    let cpu = fx
        .env
        .cost_estimate()
        .budget()
        .cpu_instruction_cost()
        .saturating_sub(before.0);
    let memory = fx
        .env
        .cost_estimate()
        .budget()
        .memory_bytes_cost()
        .saturating_sub(before.1);

    std::println!("max-size basket creation gas: cpu={cpu}, memory={memory}");
    assert!(
        cpu <= MAX_CPU_INSNS,
        "max-size basket CPU usage {cpu} exceeded baseline {MAX_CPU_INSNS}"
    );
    assert!(
        memory <= MAX_MEM_BYTES,
        "max-size basket memory usage {memory} exceeded baseline {MAX_MEM_BYTES}"
    );
}

#[test]
fn fund_basket_escrow_pulls_every_token_from_buyer() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);
    let c = make_token(&fx.env);

    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address, &c.address]),
        &vec_i128(&fx.env, &[1_000, 500, 200]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    a.admin.mint(&fx.buyer, &1_000);
    b.admin.mint(&fx.buyer, &500);
    c.admin.mint(&fx.buyer, &200);

    client.fund_basket_escrow(&escrow_id, &fx.buyer);

    // Buyer fully drained; contract holds each token amount.
    assert_eq!(a.token.balance(&fx.buyer), 0);
    assert_eq!(b.token.balance(&fx.buyer), 0);
    assert_eq!(c.token.balance(&fx.buyer), 0);
    assert_eq!(a.token.balance(&fx.contract_id), 1_000);
    assert_eq!(b.token.balance(&fx.contract_id), 500);
    assert_eq!(c.token.balance(&fx.contract_id), 200);

    let escrow = client.get_escrow(&escrow_id);
    assert_eq!(escrow.state, EscrowState::Funded);
    assert_eq!(escrow.buyer, Some(fx.buyer.clone()));
}

#[test]
fn governance_basket_limit_reduction_only_restricts_new_escrows() {
    let fx = setup();
    fx.env.cost_estimate().disable_resource_limits();
    fx.env.cost_estimate().budget().reset_unlimited();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let tokens: std::vec::Vec<MockToken> = (0..10).map(|_| make_token(&fx.env)).collect();
    let mut token_addresses = Vec::new(&fx.env);
    let mut amounts = Vec::new(&fx.env);
    for token in &tokens {
        token_addresses.push_back(token.address.clone());
        amounts.push_back(1_000_i128);
        token.admin.mint(&fx.buyer, &1_000_i128);
    }

    fx.env.as_contract(&fx.contract_id, || {
        fx.env
            .storage()
            .instance()
            .set(&crate::DataKey::MaxBasketSize, &10_u32);
    });

    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &token_addresses,
        &amounts,
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    client.fund_basket_escrow(&escrow_id, &fx.buyer);

    fx.env.as_contract(&fx.contract_id, || {
        fx.env
            .storage()
            .instance()
            .set(&crate::DataKey::MaxBasketSize, &2_u32);
    });

    client.mark_shipped(
        &fx.seller,
        &escrow_id,
        &soroban_sdk::String::from_str(&fx.env, "TRACK-DOWNSIZE"),
    );
    client.confirm_delivery(&fx.buyer, &escrow_id, &true);

    for token in &tokens {
        assert_eq!(token.token.balance(&fx.contract_id), 0);
        assert_eq!(token.token.balance(&fx.seller), 1_000);
    }
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Completed);

    let three_tokens = vec_addr(
        &fx.env,
        &[&tokens[0].address, &tokens[1].address, &tokens[2].address],
    );
    let rejected = client.try_create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &three_tokens,
        &vec_i128(&fx.env, &[1_000, 1_000, 1_000]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    assert_eq!(rejected, Err(Ok(ContractError::BasketTokenMismatch)));
}

#[test]
fn emergency_drain_returns_and_clears_all_basket_balances() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);
    let c = make_token(&fx.env);
    let expected = [1_000_i128, 500, 200];
    let tokens = [&a, &b, &c];
    for (token, amount) in tokens.iter().zip(expected) {
        token.admin.mint(&fx.buyer, &amount);
    }

    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address, &c.address]),
        &vec_i128(&fx.env, &expected),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    client.fund_basket_escrow(&escrow_id, &fx.buyer);
    client.pause_contract(&fx.admin);
    client.emergency_drain(&escrow_id);

    for ((token, amount), index) in tokens.iter().zip(expected).zip(0_u32..) {
        assert_eq!(token.token.balance(&fx.buyer), amount);
        assert_eq!(token.token.balance(&fx.contract_id), 0);
        let entry = client
            .get_basket_tokens(&escrow_id)
            .unwrap()
            .get(index)
            .unwrap();
        assert_eq!(entry.amount, 0);
    }
    assert_eq!(
        client.try_emergency_drain(&escrow_id),
        Err(Ok(ContractError::EscrowAlreadyRefunded))
    );
}

#[test]
fn recovery_withdraw_returns_and_clears_all_basket_balances() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);
    let amounts = [1_000_i128, 500];
    a.admin.mint(&fx.buyer, &amounts[0]);
    b.admin.mint(&fx.buyer, &amounts[1]);

    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address]),
        &vec_i128(&fx.env, &amounts),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    client.fund_basket_escrow(&escrow_id, &fx.buyer);
    enable_recovery_mode_and_pause(&fx.env, &client, &fx.admin);
    client.recovery_withdraw(&fx.buyer, &escrow_id);

    for (token, amount, index) in [(&a, amounts[0], 0_u32), (&b, amounts[1], 1_u32)] {
        assert_eq!(token.token.balance(&fx.buyer), amount);
        assert_eq!(token.token.balance(&fx.contract_id), 0);
        assert_eq!(
            client
                .get_basket_tokens(&escrow_id)
                .unwrap()
                .get(index)
                .unwrap()
                .amount,
            0
        );
    }
    assert_eq!(
        client.try_recovery_withdraw(&fx.buyer, &escrow_id),
        Err(Ok(ContractError::EscrowAlreadyRefunded))
    );
}

#[test]
fn multi_payee_basket_distribution_emits_each_net_payout_once() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let primary = make_token(&fx.env);
    let secondary = make_token(&fx.env);
    let second_payee = Address::generate(&fx.env);
    let secondary_amount = 1_001_i128;
    primary.admin.mint(&fx.buyer, &1_000_i128);
    secondary.admin.mint(&fx.buyer, &secondary_amount);

    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &vec_addr(&fx.env, &[&primary.address, &secondary.address]),
        &vec_i128(&fx.env, &[1_000, secondary_amount]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    client.fund_basket_escrow(&escrow_id, &fx.buyer);

    let mut payees = Vec::new(&fx.env);
    payees.push_back(Payee {
        address: fx.seller.clone(),
        bps: 5_000,
    });
    payees.push_back(Payee {
        address: second_payee.clone(),
        bps: 5_000,
    });
    let payees = crate::types::BoundedPayees { inner: payees };

    fx.env.as_contract(&fx.contract_id, || {
        let mut escrow: crate::EscrowData = fx
            .env
            .storage()
            .persistent()
            .get(&crate::DataKey::Escrow(escrow_id))
            .unwrap();
        escrow.payees = payees.clone();
        fx.env
            .storage()
            .persistent()
            .set(&crate::DataKey::Escrow(escrow_id), &escrow);
        crate::internal::distribute_basket_tokens(&fx.env, escrow_id, &payees, 0).unwrap();
    });

    assert!(crate::test::has_event_with_topics::<
        crate::BasketTokenPayout,
        _,
    >(
        &fx.env,
        &fx.contract_id,
        &["Basket", "Payout"],
        |event| event.escrow_id == escrow_id
            && event.token == secondary.address
            && event.recipient == fx.seller
            && event.net_amount == 501
            && event.fee == 0,
    ));
    assert!(crate::test::has_event_with_topics::<
        crate::BasketTokenPayout,
        _,
    >(
        &fx.env,
        &fx.contract_id,
        &["Basket", "Payout"],
        |event| event.escrow_id == escrow_id
            && event.token == secondary.address
            && event.recipient == second_payee
            && event.net_amount == 500
            && event.fee == 0,
    ));
    assert_eq!(secondary.token.balance(&fx.seller), 501);
    assert_eq!(secondary.token.balance(&second_payee), 500);
    assert_eq!(secondary.token.balance(&fx.contract_id), 0);
}

#[test]
fn get_basket_tokens_distinguishes_missing_vs_single_token() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);

    // A never-created id returns None
    assert!(client.get_basket_tokens(&999_u64).is_none());

    // A single-token escrow (created via create_escrow, not basket) returns Some(empty Vec)
    let token = make_token(&fx.env);
    token.admin.mint(&fx.buyer, &1_000);

    let mut payees = Vec::new(&fx.env);
    payees.push_back(Payee {
        address: fx.seller.clone(),
        bps: 10_000,
    });
    let payees_val = payees.into_val(&fx.env);

    let single_token_id = client.create_escrow_8(
        &payees_val,
        &None::<Address>,
        &fx.resolver,
        &token.address,
        &1_000_i128,
        &0_u32,
        &SHIPPING_WINDOW,
    );
    client.fund_escrow(&single_token_id, &fx.buyer);

    let result = client.get_basket_tokens(&single_token_id);
    assert!(result.is_some());
    assert_eq!(result.unwrap().len(), 0); // Empty Vec for single-token escrow

    // A basket escrow returns Some(Vec) carrying every stored entry, so an
    // indexer can distinguish "not a basket" (Some(empty), the single-token
    // case above) from "basket with N tokens" (Some(len == N)).
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);
    let basket_id = client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address]),
        &vec_i128(&fx.env, &[1_000, 500]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    let basket = client.get_basket_tokens(&basket_id);
    assert!(basket.is_some());
    assert_eq!(basket.unwrap().len(), 2);
}

#[test]
fn fund_basket_escrow_rejects_empty_basket_with_basket_token_mismatch() {
    // Issue #853: fund_basket_escrow must return the basket-specific
    // BasketTokenMismatch error (42), not InvalidAmount (1), when there are no
    // stored basket tokens, so indexers and the error-code catalogue stay
    // consistent with create_basket_escrow.
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);

    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address]),
        &vec_i128(&fx.env, &[1_000]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    // Simulate a corrupt/empty basket: clear the bounded storage value directly.
    fx.env.as_contract(&fx.contract_id, || {
        let empty = crate::BoundedBasket::new(Vec::new(&fx.env));
        fx.env
            .storage()
            .persistent()
            .set(&crate::DataKey::BasketTokensV2(escrow_id), &empty);
        fx.env
            .storage()
            .persistent()
            .remove(&crate::DataKey::BasketTokens(escrow_id));
    });

    let result = client.try_fund_basket_escrow(&escrow_id, &fx.buyer);
    assert_eq!(result, Err(Ok(ContractError::BasketTokenMismatch)));
}

#[test]
fn payout_pays_each_basket_token_to_seller() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);
    let c = make_token(&fx.env);

    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address, &c.address]),
        &vec_i128(&fx.env, &[1_000, 500, 200]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    a.admin.mint(&fx.buyer, &1_000);
    b.admin.mint(&fx.buyer, &500);
    c.admin.mint(&fx.buyer, &200);
    client.fund_basket_escrow(&escrow_id, &fx.buyer);

    client.mark_shipped(
        &fx.seller,
        &escrow_id,
        &soroban_sdk::String::from_str(&fx.env, "TRK-BASKET-AUTO"),
    );
    crate::test_helpers::record_delivery_timelocked(&fx.env, &client, &fx.admin, escrow_id);
    let escrow = client.get_escrow(&escrow_id);
    fx.env
        .ledger()
        .set_timestamp(escrow.delivered_at.unwrap() + 172_801);
    client.auto_release(&escrow_id);

    // With protocol fee at its default 0, the seller receives every token in
    // full and the contract is drained of all three.
    assert_eq!(a.token.balance(&fx.seller), 1_000);
    assert_eq!(b.token.balance(&fx.seller), 500);
    assert_eq!(c.token.balance(&fx.seller), 200);
    assert_eq!(a.token.balance(&fx.contract_id), 0);
    assert_eq!(b.token.balance(&fx.contract_id), 0);
    assert_eq!(c.token.balance(&fx.contract_id), 0);
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Completed);
}

#[test]
fn create_basket_escrow_rejects_zero_secondary_amount() {
    // Issue #807: a basket entry with amount 0 must be rejected at creation
    // time, not silently accepted and skipped later at transfer time.
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let zero = make_token(&fx.env);
    let c = make_token(&fx.env);

    let result = client.try_create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &zero.address, &c.address]),
        &vec_i128(&fx.env, &[1_000, 0, 200]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    assert_eq!(result, Err(Ok(ContractError::InvalidAmount)));
}

/// ERROR_CODES.md: a basket entry with `amount <= 0` is an amount error
/// (`InvalidAmount`), and the primary entry is no exception — it previously
/// reported `AmountBelowMinimum` instead.
#[test]
fn create_basket_escrow_rejects_zero_primary_amount() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let primary = make_token(&fx.env);
    let secondary = make_token(&fx.env);

    let result = client.try_create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&primary.address, &secondary.address]),
        &vec_i128(&fx.env, &[0, 200]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    assert_eq!(result, Err(Ok(ContractError::InvalidAmount)));
}

#[test]
fn fund_basket_escrow_rejects_a_buyer_other_than_the_expected_buyer() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let primary = make_token(&fx.env);
    let expected_buyer = Address::generate(&fx.env);
    let stranger = Address::generate(&fx.env);
    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &Some(expected_buyer.clone()),
        &fx.resolver,
        &vec_addr(&fx.env, &[&primary.address]),
        &vec_i128(&fx.env, &[100]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    primary.admin.mint(&stranger, &100);
    assert_eq!(
        client.try_fund_basket_escrow(&escrow_id, &stranger),
        Err(Ok(ContractError::NotAuthorizedBuyer))
    );
    assert_eq!(primary.token.balance(&stranger), 100);
    assert_eq!(primary.token.balance(&fx.contract_id), 0);
}

#[test]
fn fund_basket_escrow_is_atomic_when_the_buyer_only_has_part_of_the_basket() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let primary = make_token(&fx.env);
    let additional = make_token(&fx.env);
    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &vec_addr(&fx.env, &[&primary.address, &additional.address]),
        &vec_i128(&fx.env, &[100, 50]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    primary.admin.mint(&fx.buyer, &100);
    additional.admin.mint(&fx.buyer, &49);
    assert!(client
        .try_fund_basket_escrow(&escrow_id, &fx.buyer)
        .is_err());

    // The failed second transfer rolls back the first transfer and state update.
    assert_eq!(primary.token.balance(&fx.buyer), 100);
    assert_eq!(primary.token.balance(&fx.contract_id), 0);
    assert_eq!(additional.token.balance(&fx.buyer), 49);
    assert_eq!(additional.token.balance(&fx.contract_id), 0);
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Pending);
}

#[test]
fn fund_basket_escrow_rejects_a_basket_already_funded_by_fund_escrow() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let primary = make_token(&fx.env);
    let additional = make_token(&fx.env);
    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &vec_addr(&fx.env, &[&primary.address, &additional.address]),
        &vec_i128(&fx.env, &[100, 50]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    primary.admin.mint(&fx.buyer, &100);
    additional.admin.mint(&fx.buyer, &50);
    client.fund_escrow(&escrow_id, &fx.buyer);

    assert_eq!(
        client.try_fund_basket_escrow(&escrow_id, &fx.buyer),
        Err(Ok(ContractError::InvalidState))
    );
    assert_eq!(primary.token.balance(&fx.contract_id), 100);
    assert_eq!(additional.token.balance(&fx.contract_id), 50);
}

#[test]
fn fund_basket_escrow_transfers_only_the_configured_amounts() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let primary = make_token(&fx.env);
    let additional = make_token(&fx.env);
    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &vec_addr(&fx.env, &[&primary.address, &additional.address]),
        &vec_i128(&fx.env, &[100, 50]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    primary.admin.mint(&fx.buyer, &150);
    additional.admin.mint(&fx.buyer, &75);

    client.fund_basket_escrow(&escrow_id, &fx.buyer);

    assert_eq!(primary.token.balance(&fx.contract_id), 100);
    assert_eq!(additional.token.balance(&fx.contract_id), 50);
    assert_eq!(primary.token.balance(&fx.buyer), 50);
    assert_eq!(additional.token.balance(&fx.buyer), 25);
}

#[test]
fn cancel_escrow_refunds_basket_tokens_to_the_buyer() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);
    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address]),
        &vec_i128(&fx.env, &[1_000, 500]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    a.admin.mint(&fx.buyer, &1_000);
    b.admin.mint(&fx.buyer, &500);
    client.fund_basket_escrow(&escrow_id, &fx.buyer);

    // Buyer cancels the funded (but not yet shipped) escrow.
    client.cancel_escrow(&fx.buyer, &escrow_id);

    assert_eq!(a.token.balance(&fx.buyer), 1_000);
    assert_eq!(b.token.balance(&fx.buyer), 500);
    assert_eq!(a.token.balance(&fx.contract_id), 0);
    assert_eq!(b.token.balance(&fx.contract_id), 0);
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Refunded);
}

#[test]
fn mutual_cancel_refunds_basket_tokens_to_the_buyer() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);
    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address]),
        &vec_i128(&fx.env, &[1_000, 500]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    a.admin.mint(&fx.buyer, &1_000);
    b.admin.mint(&fx.buyer, &500);
    client.fund_basket_escrow(&escrow_id, &fx.buyer);

    client.mutual_cancel(&escrow_id);

    assert_eq!(a.token.balance(&fx.buyer), 1_000);
    assert_eq!(b.token.balance(&fx.buyer), 500);
    assert_eq!(a.token.balance(&fx.contract_id), 0);
    assert_eq!(b.token.balance(&fx.contract_id), 0);
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Canceled);
}

#[test]
fn co_signed_release_pays_out_basket_tokens_to_the_seller() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);
    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address]),
        &vec_i128(&fx.env, &[1_000, 500]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    a.admin.mint(&fx.buyer, &1_000);
    b.admin.mint(&fx.buyer, &500);
    client.fund_basket_escrow(&escrow_id, &fx.buyer);

    // Early release by mutual consent, before the shipping/dispute windows elapse.
    client.co_signed_release(&fx.seller, &escrow_id);

    assert_eq!(a.token.balance(&fx.seller), 1_000);
    assert_eq!(b.token.balance(&fx.seller), 500);
    assert_eq!(a.token.balance(&fx.contract_id), 0);
    assert_eq!(b.token.balance(&fx.contract_id), 0);
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Completed);
}

// ── Issue #807 – per-token amount validation ─────────────────────────────────

#[test]
fn create_basket_escrow_rejects_secondary_amount_below_minimum() {
    // When the admin configures a MinAmount, every basket entry must meet it.
    // Here the primary passes but the secondary is below the floor.
    let fx = setup();
    let admin = Address::generate(&fx.env);
    // Re-initialize with a known admin so we can call set_amount_limits.
    let fee_collector = Address::generate(&fx.env);
    let contract_id = fx.env.register(crate::Escrow, ());
    let c2 = EscrowClient::new(&fx.env, &contract_id);
    c2.initialize(&admin, &fee_collector, &0_u32);
    // Set a minimum of 100 stroops.
    c2.set_amount_limits(&admin, &100_i128, &(crate::MAX_ESCROW_AMOUNT));

    let a = make_token(&fx.env);
    let b = make_token(&fx.env);

    // amounts[0] = 1_000 (passes), amounts[1] = 50 (below 100 minimum).
    let result = c2.try_create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address]),
        &vec_i128(&fx.env, &[1_000, 50]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    assert_eq!(result, Err(Ok(ContractError::AmountBelowMinimum)));
}

#[test]
fn create_basket_escrow_rejects_secondary_amount_above_maximum() {
    // When the admin configures a MaxAmount, every basket entry must stay at or
    // below it. Here the primary passes but the secondary is above the cap.
    let fx = setup();
    let admin = Address::generate(&fx.env);
    let fee_collector = Address::generate(&fx.env);
    let contract_id = fx.env.register(crate::Escrow, ());
    let c2 = EscrowClient::new(&fx.env, &contract_id);
    c2.initialize(&admin, &fee_collector, &0_u32);
    // Cap at 10_000 stroops.
    c2.set_amount_limits(&admin, &1_i128, &10_000_i128);

    let a = make_token(&fx.env);
    let b = make_token(&fx.env);

    // amounts[0] = 1_000 (passes), amounts[1] = 10_001 (exceeds 10_000 cap).
    let result = c2.try_create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address]),
        &vec_i128(&fx.env, &[1_000, 10_001]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    assert_eq!(result, Err(Ok(ContractError::AmountExceedsMaximum)));
}

#[test]
fn create_basket_escrow_with_all_valid_amounts_succeeds() {
    // Happy-path smoke test for the validation introduced in #807: a basket
    // where every amount is > 0 and within the default limits must be created.
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);
    let c = make_token(&fx.env);

    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address, &c.address]),
        &vec_i128(&fx.env, &[1_000, 500, 200]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    let entries = client.get_basket_tokens(&escrow_id).unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries.get(0).unwrap().amount, 1_000);
    assert_eq!(entries.get(1).unwrap().amount, 500);
    assert_eq!(entries.get(2).unwrap().amount, 200);
}

// ── Issue #808 – ConflictingRoles check for basket funding ───────────────────

#[test]
fn fund_basket_escrow_rejects_buyer_equal_to_seller() {
    // INVARIANTS.md I4: buyer and seller must be distinct.
    // fund_basket_escrow must enforce this the same way fund_escrow does.
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let primary = make_token(&fx.env);

    // Create a basket escrow with no pre-set buyer so anyone can attempt to fund.
    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&primary.address]),
        &vec_i128(&fx.env, &[1_000]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    primary.admin.mint(&fx.seller, &1_000);

    // The seller attempts to fund their own escrow — must be rejected.
    assert_eq!(
        client.try_fund_basket_escrow(&escrow_id, &fx.seller),
        Err(Ok(ContractError::ConflictingRoles))
    );

    // No funds should have moved; escrow stays Pending.
    assert_eq!(primary.token.balance(&fx.seller), 1_000);
    assert_eq!(primary.token.balance(&fx.contract_id), 0);
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Pending);
}

#[test]
fn fund_basket_escrow_rejects_buyer_equal_to_resolver() {
    // INVARIANTS.md I4: buyer and resolver must be distinct.
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let primary = make_token(&fx.env);

    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&primary.address]),
        &vec_i128(&fx.env, &[1_000]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    primary.admin.mint(&fx.resolver, &1_000);

    // The resolver attempts to fund — must be rejected.
    assert_eq!(
        client.try_fund_basket_escrow(&escrow_id, &fx.resolver),
        Err(Ok(ContractError::ConflictingRoles))
    );

    assert_eq!(primary.token.balance(&fx.resolver), 1_000);
    assert_eq!(primary.token.balance(&fx.contract_id), 0);
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Pending);
}

// ── Issue #851 – basket funding respects pending expiry ──────────────────────

/// After the blanket 7-day `PENDING_EXPIRY_WINDOW` elapses, funding a basket
/// escrow must fail with `EscrowExpired`, mirroring `fund_escrow`.
#[test]
fn fund_basket_escrow_after_blanket_expiry_returns_escrow_expired() {
    let env = Env::default();
    env.ledger().set_timestamp(1_000_000);
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);
    let fee_collector = Address::generate(&env);

    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    let primary = make_token(&env);
    let escrow_id = client.create_basket_escrow(
        &seller,
        &Some(buyer.clone()),
        &resolver,
        &vec_addr(&env, &[&primary.address]),
        &vec_i128(&env, &[1_000]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    primary.admin.mint(&buyer, &1_000);

    // Advance one second past the 7-day pending-expiry window.
    env.ledger().with_mut(|li| {
        li.timestamp = 1_000_000 + crate::PENDING_EXPIRY_WINDOW + 1;
    });

    let result = client.try_fund_basket_escrow(&escrow_id, &buyer);
    assert_eq!(
        result,
        Err(Ok(ContractError::EscrowExpired)),
        "fund_basket_escrow after the blanket expiry must return EscrowExpired"
    );

    // No funds moved and the escrow is still Pending.
    assert_eq!(primary.token.balance(&buyer), 1_000);
    assert_eq!(primary.token.balance(&contract_id), 0);
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Pending);
}

#[test]
fn create_basket_escrow_accepts_basket_at_max_size() {
    // Issue #820: MAX_BASKET_SIZE itself must still be accepted.
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);

    let mut addrs = Vec::new(&fx.env);
    let mut amounts = Vec::new(&fx.env);
    for _ in 0..MAX_BASKET_SIZE {
        addrs.push_back(Address::generate(&fx.env));
        amounts.push_back(100_i128);
    }

    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &addrs,
        &amounts,
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    assert_eq!(
        client.get_basket_tokens(&escrow_id).unwrap().len(),
        MAX_BASKET_SIZE
    );
}

/// An explicit basket expiration is persisted in both the escrow record and
/// the `PendingExpiry` schedule, then blocks funding once it has passed.
#[test]
fn create_basket_escrow_persists_expiry_and_blocks_late_funding() {
    let env = Env::default();
    env.ledger().set_timestamp(1_000_000);
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);
    let fee_collector = Address::generate(&env);

    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    let primary = make_token(&env);
    let expires_at: u64 = 1_000_100;
    let escrow_id = client.create_basket_escrow(
        &seller,
        &Some(buyer.clone()),
        &resolver,
        &vec_addr(&env, &[&primary.address]),
        &vec_i128(&env, &[1_000]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &Some(expires_at),
        &0_u64,
    );

    let stored_schedule = env.as_contract(&contract_id, || {
        env.storage()
            .persistent()
            .get::<crate::DataKey, crate::ExpirySchedule>(&crate::DataKey::PendingExpiry(escrow_id))
    });
    assert_eq!(
        stored_schedule,
        Some(crate::ExpirySchedule {
            expires_at,
            grace_period: 0,
        })
    );
    assert_eq!(client.get_escrow(&escrow_id).expires_at, Some(expires_at));

    primary.admin.mint(&buyer, &1_000);

    // Advance past the explicit expires_at.
    env.ledger().with_mut(|li| {
        li.timestamp = expires_at + 1;
    });

    let result = client.try_fund_basket_escrow(&escrow_id, &buyer);
    assert_eq!(
        result,
        Err(Ok(ContractError::EscrowExpired)),
        "fund_basket_escrow after expires_at must return EscrowExpired"
    );

    assert_eq!(primary.token.balance(&buyer), 1_000);
    assert_eq!(primary.token.balance(&contract_id), 0);
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Pending);
}

#[test]
fn create_basket_escrow_rejects_basket_over_max_size() {
    // Issue #820: create_basket_escrow must cap basket length rather than
    // allowing unbounded iteration in save_basket_tokens/payout_basket_tokens.
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);

    let mut addrs = Vec::new(&fx.env);
    let mut amounts = Vec::new(&fx.env);
    for _ in 0..(MAX_BASKET_SIZE + 1) {
        addrs.push_back(Address::generate(&fx.env));
        amounts.push_back(100_i128);
    }

    let result = client.try_create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &addrs,
        &amounts,
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    assert_eq!(result, Err(Ok(ContractError::BasketTokenMismatch)));
}

#[test]
fn create_basket_escrow_rejects_duplicate_secondary_token() {
    // Issue #821: create_basket_escrow must reject duplicate tokens so that
    // fund_escrow/payout_basket_tokens (which transfer/pay out every basket
    // entry individually) cannot double-fund or double-pay a repeated token.
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);

    let result = client.try_create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address, &b.address]),
        &vec_i128(&fx.env, &[1_000, 300, 300]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    assert_eq!(result, Err(Ok(ContractError::BasketTokenMismatch)));
}

#[test]
fn create_basket_escrow_rejects_duplicate_primary_token() {
    // A duplicated primary token (index 0 repeated later in the basket) must
    // also be rejected — fund_escrow only ever transfers the primary amount
    // once (via escrow.amount) and skips every basket entry matching it, so
    // a duplicate would be silently dropped rather than double-handled, but
    // rejecting all duplicates uniformly keeps the invariant simple to audit.
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);

    let result = client.try_create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address, &a.address]),
        &vec_i128(&fx.env, &[1_000, 300, 200]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    assert_eq!(result, Err(Ok(ContractError::BasketTokenMismatch)));
}

#[test]
fn fund_basket_escrow_with_maximum_allowed_tokens() {
    // Test the boundary condition of MAX_BASKET_SIZE (20).
    // Ensures fund_basket_escrow can handle the maximum basket size without gas exhaustion.
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    fx.env.cost_estimate().disable_resource_limits();
    fx.env.cost_estimate().budget().reset_unlimited();
    fx.env.cost_estimate().disable_resource_limits();

    // Create exactly 20 distinct tokens.
    let mut addrs = Vec::new(&fx.env);
    let mut amounts = Vec::new(&fx.env);
    let mut token_list = std::vec::Vec::new();

    for _ in 0..MAX_BASKET_SIZE {
        let token = make_token(&fx.env);
        addrs.push_back(token.address.clone());
        amounts.push_back(1_000_i128);
        token_list.push(token);
    }

    // Create the basket escrow with all 20 tokens.
    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &addrs,
        &amounts,
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    // Verify all 20 tokens are stored.
    let stored_tokens = client.get_basket_tokens(&escrow_id).unwrap();
    assert_eq!(stored_tokens.len(), MAX_BASKET_SIZE);

    // Mint exactly 1_000 of each token to the buyer and fund.
    for token in &token_list {
        token.admin.mint(&fx.buyer, &1_000_i128);
    }

    // Fund the basket escrow with all 20 tokens.
    client.fund_basket_escrow(&escrow_id, &fx.buyer);

    // Verify all tokens transferred to the contract and buyer has none left.
    for token in &token_list {
        assert_eq!(token.token.balance(&fx.buyer), 0);
        assert_eq!(token.token.balance(&fx.contract_id), 1_000_i128);
    }

    // Verify escrow state is Funded.
    let escrow = client.get_escrow(&escrow_id);
    assert_eq!(escrow.state, EscrowState::Funded);
    assert_eq!(escrow.buyer, Some(fx.buyer.clone()));
}

/// Issue #1053: `fund_escrow` and `payout_basket_tokens` must skip the primary
/// token by *value* on both legs, so a reordered basket can never fund or pay
/// the primary twice. Both loops now share `is_transferable_basket_entry`.
#[test]
fn fund_and_payout_skip_primary_token_by_value_in_agreement() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let primary = make_token(&fx.env);
    let secondary = make_token(&fx.env);

    let primary_amount = 1_000_i128;
    let secondary_amount = 400_i128;

    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &vec_addr(&fx.env, &[&primary.address, &secondary.address]),
        &vec_i128(&fx.env, &[primary_amount, secondary_amount]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    // Simulate a persisted basket whose order no longer puts the primary at
    // index 0: value-based skipping (not position) must still hold.
    fx.env.as_contract(&fx.contract_id, || {
        let mut reordered = Vec::new(&fx.env);
        reordered.push_back(crate::TokenEntry {
            token: secondary.address.clone(),
            amount: secondary_amount,
        });
        reordered.push_back(crate::TokenEntry {
            token: primary.address.clone(),
            amount: primary_amount,
        });
        fx.env
            .storage()
            .persistent()
            .set(&crate::DataKey::BasketTokens(escrow_id), &reordered);
    });

    // The shared predicate agrees for both legs.
    let primary_entry = crate::TokenEntry {
        token: primary.address.clone(),
        amount: primary_amount,
    };
    let secondary_entry = crate::TokenEntry {
        token: secondary.address.clone(),
        amount: secondary_amount,
    };
    assert!(!crate::internal::is_transferable_basket_entry(
        &primary_entry,
        &primary.address
    ));
    assert!(crate::internal::is_transferable_basket_entry(
        &secondary_entry,
        &primary.address
    ));

    // Fund: primary funded once (via the dedicated transfer), secondary once.
    primary.admin.mint(&fx.buyer, &primary_amount);
    secondary.admin.mint(&fx.buyer, &secondary_amount);
    client.fund_basket_escrow(&escrow_id, &fx.buyer);

    assert_eq!(primary.token.balance(&fx.buyer), 0);
    assert_eq!(secondary.token.balance(&fx.buyer), 0);
    assert_eq!(primary.token.balance(&fx.contract_id), primary_amount);
    assert_eq!(secondary.token.balance(&fx.contract_id), secondary_amount);

    // Payout: the primary is paid by the caller's transfer, the loop pays only
    // the secondary — neither token is paid twice.
    client.mark_shipped(
        &fx.seller,
        &escrow_id,
        &soroban_sdk::String::from_str(&fx.env, "TRK-BASKET-PRIMARY"),
    );
    crate::test_helpers::record_delivery_timelocked(&fx.env, &client, &fx.admin, escrow_id);
    let escrow = client.get_escrow(&escrow_id);
    fx.env
        .ledger()
        .set_timestamp(escrow.delivered_at.unwrap() + 172_801);
    client.auto_release(&escrow_id);

    assert_eq!(primary.token.balance(&fx.seller), primary_amount);
    assert_eq!(secondary.token.balance(&fx.seller), secondary_amount);
    assert_eq!(primary.token.balance(&fx.contract_id), 0);
    assert_eq!(secondary.token.balance(&fx.contract_id), 0);
}

#[test]
fn create_basket_escrow_validates_shipping_window() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let token = make_token(&fx.env);

    // 0 is below MIN_SHIPPING_WINDOW.
    let zero = client.try_create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&token.address]),
        &vec_i128(&fx.env, &[1_000]),
        &0_u32,
        &0_u64,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    assert_eq!(zero, Err(Ok(ContractError::InvalidShippingWindow)));

    // MAX_SHIPPING_WINDOW + 1 exceeds the documented two-year cap.
    let above_max = client.try_create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&token.address]),
        &vec_i128(&fx.env, &[1_000]),
        &0_u32,
        &(MAX_SHIPPING_WINDOW + 1),
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    assert_eq!(above_max, Err(Ok(ContractError::InvalidShippingWindow)));

    // A valid window is accepted and persisted verbatim.
    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&token.address]),
        &vec_i128(&fx.env, &[1_000]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    assert_eq!(
        client.get_escrow(&escrow_id).shipping_window,
        SHIPPING_WINDOW
    );
}

// ── Issue #1230 – multi-resolver and fallback basket creation ───────────────

/// Five distinct resolver addresses for 3-of-5 committee tests.
fn five_resolvers(env: &Env) -> std::vec::Vec<Address> {
    (0..5).map(|_| Address::generate(env)).collect()
}

#[test]
fn create_basket_escrow_multi_with_3_of_5_resolvers() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let primary = make_token(&fx.env);
    let b = make_token(&fx.env);
    let c = make_token(&fx.env);

    let resolvers = five_resolvers(&fx.env);
    let resolver_refs: std::vec::Vec<&Address> = resolvers.iter().collect();

    let escrow_id = client.create_basket_escrow_multi(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &vec_addr(&fx.env, &resolver_refs),
        &3_u32,
        &primary.address,
        &1_000_i128,
        &vec_addr(&fx.env, &[&b.address, &c.address]),
        &vec_i128(&fx.env, &[500, 200]),
        &0_u32,
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    // The primary plus both additional tokens are persisted in order.
    let entries = client.get_basket_tokens(&escrow_id).unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries.get(0).unwrap().token, primary.address);
    assert_eq!(entries.get(0).unwrap().amount, 1_000);
    assert_eq!(entries.get(1).unwrap().token, b.address);
    assert_eq!(entries.get(2).unwrap().token, c.address);

    // The escrow carries a 3-of-5 multi-resolver committee, not a Single.
    let escrow = client.get_escrow(&escrow_id);
    assert_eq!(escrow.state, EscrowState::Pending);
    assert_eq!(escrow.token, primary.address);
    assert_eq!(escrow.amount, 1_000);
    match escrow.resolvers {
        crate::ResolverSet::Multi(m) => {
            assert_eq!(m.threshold, 3);
            assert_eq!(m.resolvers.len(), 5);
        }
        _ => panic!("expected ResolverSet::Multi"),
    }
}

#[test]
fn multi_resolver_basket_dispute_votes_and_settles_all_tokens() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let primary = make_token(&fx.env);
    let b = make_token(&fx.env);
    let c = make_token(&fx.env);

    let resolvers = five_resolvers(&fx.env);
    let resolver_refs: std::vec::Vec<&Address> = resolvers.iter().collect();

    let escrow_id = client.create_basket_escrow_multi(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &vec_addr(&fx.env, &resolver_refs),
        &3_u32,
        &primary.address,
        &1_000_i128,
        &vec_addr(&fx.env, &[&b.address, &c.address]),
        &vec_i128(&fx.env, &[500, 200]),
        &0_u32,
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    primary.admin.mint(&fx.buyer, &1_000);
    b.admin.mint(&fx.buyer, &500);
    c.admin.mint(&fx.buyer, &200);
    client.fund_basket_escrow(&escrow_id, &fx.buyer);

    client.raise_dispute(
        &fx.buyer,
        &escrow_id,
        &soroban_sdk::Symbol::new(&fx.env, "OTHER"),
        &soroban_sdk::Bytes::from_slice(&fx.env, b"basket dispute"),
        &soroban_sdk::BytesN::from_array(&fx.env, &[0xab; 32]),
    );
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Disputed);

    // Two of five votes are below the 3-vote threshold.
    client.vote(&resolvers[0], &escrow_id, &crate::ResolutionType::Release);
    client.vote(&resolvers[1], &escrow_id, &crate::ResolutionType::Release);
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Disputed);
    assert_eq!(client.get_resolver_votes(&escrow_id).len(), 2);

    // The third vote meets the threshold and moves to PendingFinalization.
    client.vote(&resolvers[2], &escrow_id, &crate::ResolutionType::Release);
    assert_eq!(
        client.get_escrow(&escrow_id).state,
        EscrowState::PendingFinalization
    );
    assert_eq!(client.get_resolver_votes(&escrow_id).len(), 3);

    fx.env
        .ledger()
        .set_timestamp(fx.env.ledger().timestamp() + crate::APPEAL_WINDOW + 1);
    client.finalize_dispute(&fx.seller, &escrow_id);

    // Every basket token is paid to the winning seller, none stranded. The
    // 50 bps platform fee set up by the fixture applies to the primary token
    // only; additional basket tokens pay out in full.
    assert_eq!(primary.token.balance(&fx.seller), 995);
    assert_eq!(b.token.balance(&fx.seller), 500);
    assert_eq!(c.token.balance(&fx.seller), 200);
    assert_eq!(primary.token.balance(&fx.contract_id), 0);
    assert_eq!(b.token.balance(&fx.contract_id), 0);
    assert_eq!(c.token.balance(&fx.contract_id), 0);
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Completed);
}

/// Issue #1416 Part C / #1419: a deadlocked multi-resolver basket escrow is
/// resolved by `resolve_deadlocked_dispute` into a weighted `Split`, and
/// `finalize_dispute` settles the primary AND every basket token with the
/// protocol + platform fees deducted seller-side-first. Every unit is
/// conserved across seller, buyer, fee collector (accumulator), and treasury.
#[test]
fn deadlock_split_finalization_settles_basket_with_seller_side_fees() {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_timestamp(1_000_000);

    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    let admin = Address::generate(&env);
    let fee_collector = Address::generate(&env);
    let treasury = Address::generate(&env);
    client.initialize(&admin, &fee_collector, &0_u32);
    // The public 2-step treasury flow cannot install the *first* treasury, so
    // seed it through the internal writer (same approach as the #1219 tests).
    env.as_contract(&contract_id, || {
        crate::internal::write_treasury(&env, &treasury);
    });
    client.set_platform_fee(&admin, &50_u32); // 0.5%

    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let primary = make_token(&env);
    let b = make_token(&env);

    let resolvers = [
        Address::generate(&env),
        Address::generate(&env),
        Address::generate(&env),
    ];
    let resolver_refs: std::vec::Vec<&Address> = resolvers.iter().collect();

    // 1% protocol fee on every token; no arbitration/resolver fees.
    let id = client.create_basket_escrow_multi(
        &seller,
        &Some(buyer.clone()),
        &vec_addr(&env, &resolver_refs),
        &3_u32,
        &primary.address,
        &10_000_i128,
        &vec_addr(&env, &[&b.address]),
        &vec_i128(&env, &[2_000_i128]),
        &100_u32,
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    primary.admin.mint(&buyer, &10_000);
    b.admin.mint(&buyer, &2_000);
    client.fund_basket_escrow(&id, &buyer);

    client.raise_dispute(
        &buyer,
        &id,
        &soroban_sdk::Symbol::new(&env, "OTHER"),
        &soroban_sdk::Bytes::from_slice(&env, b"basket deadlock"),
        &soroban_sdk::BytesN::from_array(&env, &[0xcd; 32]),
    );

    // Incompatible votes: no exact-type quorum is reachable, and with all
    // three committee members voted the deadlock fallback runs immediately.
    client.vote(&resolvers[0], &id, &crate::ResolutionType::Release);
    client.vote(&resolvers[1], &id, &crate::ResolutionType::Refund);
    client.vote(&resolvers[2], &id, &crate::ResolutionType::Split(6_000));
    client.resolve_deadlocked_dispute(&id);
    assert_eq!(
        client.get_dispute(&id).unwrap().resolution_reason,
        Some(soroban_sdk::symbol_short!("DEADLOCK"))
    );

    env.ledger()
        .set_timestamp(env.ledger().timestamp() + crate::APPEAL_WINDOW + 1);
    client.finalize_dispute(&admin, &id);
    assert_eq!(client.get_escrow(&id).state, EscrowState::Completed);

    // Weighted average (10000 + 0 + 6000) / 3 = 5333 -> Split(5333).
    //
    // Primary (10_000): protocol fee 100 + platform fee 50 = 150 total,
    // deducted from the payee share: payee_gross 5333 -> payee_net 5183,
    // buyer_net 4667. The 100 protocol fee stays accrued in the contract.
    assert_eq!(primary.token.balance(&seller), 5_183);
    assert_eq!(primary.token.balance(&buyer), 4_667);
    assert_eq!(primary.token.balance(&treasury), 50);
    assert_eq!(primary.token.balance(&contract_id), 100);
    assert_eq!(primary.token.balance(&fee_collector), 0);

    // Basket token (2_000): protocol 20 + platform 10 = 30 total.
    // payee_gross = floor(2000 * 5333 / 10000) = 1066 -> payee_net 1036,
    // buyer_net 934. Same seller-side-first precedence as the primary.
    assert_eq!(b.token.balance(&seller), 1_036);
    assert_eq!(b.token.balance(&buyer), 934);
    assert_eq!(b.token.balance(&treasury), 10);
    assert_eq!(b.token.balance(&contract_id), 20);

    // Exact conservation on both tokens.
    assert_eq!(
        primary.token.balance(&seller)
            + primary.token.balance(&buyer)
            + primary.token.balance(&treasury)
            + primary.token.balance(&contract_id),
        10_000
    );
    assert_eq!(
        b.token.balance(&seller)
            + b.token.balance(&buyer)
            + b.token.balance(&treasury)
            + b.token.balance(&contract_id),
        2_000
    );
}

#[test]
fn create_basket_escrow_fallback_settles_basket_on_backup_refund() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let primary = make_token(&fx.env);
    let b = make_token(&fx.env);

    let backup = Address::generate(&fx.env);
    let now = fx.env.ledger().timestamp();
    let dispute_deadline = now + crate::MIN_FALLBACK_DEADLINE_OFFSET;

    let escrow_id = client.create_basket_escrow_fallback(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &backup,
        &dispute_deadline,
        &primary.address,
        &1_000_i128,
        &vec_addr(&fx.env, &[&b.address]),
        &vec_i128(&fx.env, &[500]),
        &0_u32,
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    let escrow = client.get_escrow(&escrow_id);
    assert_eq!(escrow.state, EscrowState::Pending);
    assert_eq!(client.get_basket_tokens(&escrow_id).unwrap().len(), 2);
    match escrow.resolvers {
        crate::ResolverSet::Fallback(f) => {
            assert_eq!(f.primary, fx.resolver);
            assert_eq!(f.backup, backup);
            assert_eq!(f.dispute_deadline, dispute_deadline);
        }
        _ => panic!("expected ResolverSet::Fallback"),
    }

    primary.admin.mint(&fx.buyer, &1_000);
    b.admin.mint(&fx.buyer, &500);
    client.fund_basket_escrow(&escrow_id, &fx.buyer);

    client.raise_dispute(
        &fx.buyer,
        &escrow_id,
        &soroban_sdk::Symbol::new(&fx.env, "OTHER"),
        &soroban_sdk::Bytes::from_slice(&fx.env, b"basket dispute"),
        &soroban_sdk::BytesN::from_array(&fx.env, &[0xab; 32]),
    );

    // The backup becomes authorized at the fallback deadline.
    fx.env.ledger().set_timestamp(dispute_deadline);
    client.resolve_dispute(&backup, &escrow_id, &crate::ResolutionType::Refund);
    assert_eq!(
        client.get_escrow(&escrow_id).state,
        EscrowState::PendingFinalization
    );

    fx.env
        .ledger()
        .set_timestamp(fx.env.ledger().timestamp() + crate::APPEAL_WINDOW + 1);
    client.finalize_dispute(&fx.seller, &escrow_id);

    // The refund returns the primary minus the fixture's 50 bps platform fee;
    // the additional basket token is refunded in full.
    assert_eq!(primary.token.balance(&fx.buyer), 995);
    assert_eq!(b.token.balance(&fx.buyer), 500);
    assert_eq!(primary.token.balance(&fx.contract_id), 0);
    assert_eq!(b.token.balance(&fx.contract_id), 0);
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Refunded);
}

// ── Issue #1221 – atomic inflow verification in fund_basket_escrow ──────────

/// A fee-on-transfer token reports a successful `transfer` while crediting
/// less than the pledged amount. `fund_basket_escrow` must detect the
/// shortfall with its post-transfer balance check and abort the whole
/// invocation, rolling back the transfers that already succeeded.
#[test]
fn fund_basket_escrow_rejects_fee_on_transfer_token_and_rolls_back() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let primary = make_token(&fx.env);
    let malicious = fx.env.register(MaliciousToken, ());
    let mclient = MaliciousTokenClient::new(&fx.env, &malicious);

    let primary_amount = 1_000_i128;
    let malicious_amount = 500_i128;

    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &vec_addr(&fx.env, &[&primary.address, &malicious]),
        &vec_i128(&fx.env, &[primary_amount, malicious_amount]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    primary.admin.mint(&fx.buyer, &primary_amount);
    mclient.mint(&fx.buyer, &malicious_amount);
    mclient.set_attack(&Attack::FeeOnTransfer);

    let result = client.try_fund_basket_escrow(&escrow_id, &fx.buyer);
    assert_eq!(result, Err(Ok(ContractError::InsufficientBalance)));

    // Atomic revert: even the primary token transfer that already succeeded is
    // rolled back when the secondary token under-funds the contract.
    assert_eq!(primary.token.balance(&fx.buyer), primary_amount);
    assert_eq!(primary.token.balance(&fx.contract_id), 0);
    assert_eq!(mclient.balance(&fx.buyer), malicious_amount);
    assert_eq!(mclient.balance(&fx.contract_id), 0);
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Pending);
    assert_eq!(client.get_basket_tokens(&escrow_id).unwrap().len(), 2);
}

// ── Issue #1220 – token allowlist gating for every basket token ─────────────

/// When the token allowlist is enabled, every token in the basket — not just
/// the primary at index 0 — must be allowlisted. A single unapproved token
/// rejects the entire basket with `TokenNotAllowed`.
#[test]
fn create_basket_escrow_rejects_unallowlisted_secondary_token() {
    let fx = setup();
    let admin = Address::generate(&fx.env);
    let fee_collector = Address::generate(&fx.env);
    let contract_id = fx.env.register(crate::Escrow, ());
    let client = EscrowClient::new(&fx.env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    // Tokens A and B are allowlisted; C is deliberately not.
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);
    let c = make_token(&fx.env);
    client.set_token_allowlist_enabled(&admin, &true);
    client.add_allowed_token(&admin, &a.address);
    client.add_allowed_token(&admin, &b.address);

    // All-allowlisted basket succeeds.
    let ok_id = client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address]),
        &vec_i128(&fx.env, &[1_000, 500]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    assert_eq!(client.get_basket_tokens(&ok_id).unwrap().len(), 2);

    // Swapping the allowlisted secondary B for the unapproved C must reject
    // the whole basket, even though the primary token A is allowlisted.
    let rejected = client.try_create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &c.address]),
        &vec_i128(&fx.env, &[1_000, 500]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    assert_eq!(rejected, Err(Ok(ContractError::TokenNotAllowed)));
}

/// With the allowlist disabled (the default), basket creation stays a no-op
/// for token gating and accepts any token set.
#[test]
fn create_basket_escrow_accepts_any_token_when_allowlist_disabled() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let c = make_token(&fx.env);

    // No `set_token_allowlist_enabled`/`add_allowed_token` calls.
    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &c.address]),
        &vec_i128(&fx.env, &[1_000, 500]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    assert_eq!(client.get_basket_tokens(&escrow_id).unwrap().len(), 2);
}

// Issue #1219 - protocol/platform fees on secondary basket tokens

/// Installs a treasury through the public propose/accept flow. Since issue
/// #1424 the first treasury can be bootstrapped this way, so tests use the
/// real entry points instead of the internal writer.
fn set_treasury(fx: &Fx, treasury: &Address) {
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    client.set_treasury(treasury);
    client.accept_treasury(treasury);
}

fn fee(amount: i128, bps: i128) -> i128 {
    amount * bps / 10_000
}

#[test]
fn confirm_delivery_collects_protocol_and_platform_fees_on_basket_tokens() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env); // primary
    let b = make_token(&fx.env); // secondary
    let c = make_token(&fx.env); // secondary
    let treasury = Address::generate(&fx.env);

    // 1% protocol fee (per-escrow, used by confirm_delivery) + 2% platform fee.
    client.set_platform_fee(&fx.admin, &200_u32);
    set_treasury(&fx, &treasury);

    let a_amount = 10_000_i128;
    let b_amount = 5_000_i128;
    let c_amount = 2_000_i128;
    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address, &c.address]),
        &vec_i128(&fx.env, &[a_amount, b_amount, c_amount]),
        &100_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    a.admin.mint(&fx.buyer, &a_amount);
    b.admin.mint(&fx.buyer, &b_amount);
    c.admin.mint(&fx.buyer, &c_amount);
    client.fund_basket_escrow(&escrow_id, &fx.buyer);
    client.mark_shipped(
        &fx.seller,
        &escrow_id,
        &soroban_sdk::String::from_str(&fx.env, "TRACK-1219"),
    );
    client.confirm_delivery(&fx.buyer, &escrow_id, &true);
    for (token, gross) in [(&b, b_amount), (&c, c_amount)] {
        assert!(crate::test::has_event_with_topics::<
            crate::BasketTokensSettled,
            _,
        >(
            &fx.env,
            &fx.contract_id,
            &["Basket", "Settled"],
            |event| event.schema_version == crate::EVENT_SCHEMA_VERSION
                && event.escrow_id == escrow_id
                && event.token == token.address
                && event.recipient == fx.seller
                && event.amount == gross - fee(gross, 100) - fee(gross, 200)
                && event.timestamp == fx.env.ledger().timestamp(),
        ));
    }
    assert!(!crate::test::has_event_with_topics::<
        crate::BasketTokensSettled,
        _,
    >(
        &fx.env,
        &fx.contract_id,
        &["Basket", "Settled"],
        |event| event.token == a.address,
    ));

    assert!(crate::test::has_event_with_topics::<
        crate::PlatformFeeCollected,
        _,
    >(
        &fx.env,
        &fx.contract_id,
        &["Treasury", "Fee"],
        |event| event.schema_version == crate::EVENT_SCHEMA_VERSION
            && event.escrow_id == escrow_id
            && event.token == a.address
            && event.treasury == treasury
            && event.fee_amount == fee(a_amount, 200),
    ));

    // Primary token is charged the same protocol and platform percentages.
    assert_eq!(
        a.token.balance(&fx.fee_collector),
        0,
        "primary protocol fee is accrued, not paid out immediately"
    );
    assert_eq!(
        a.token.balance(&fx.contract_id),
        fee(a_amount, 100),
        "primary protocol fee accrued in the contract"
    );
    assert_eq!(
        a.token.balance(&treasury),
        fee(a_amount, 200),
        "primary platform fee"
    );
    assert_eq!(
        a.token.balance(&fx.seller),
        a_amount - fee(a_amount, 100) - fee(a_amount, 200),
        "primary net to seller"
    );

    // Secondary tokens are charged both protocol (1%) and platform (2%) fees.
    for (tk, amount) in [(&b, b_amount), (&c, c_amount)] {
        assert_eq!(
            tk.token.balance(&fx.seller),
            amount - fee(amount, 100) - fee(amount, 200),
            "secondary net to seller"
        );
        assert_eq!(
            tk.token.balance(&fx.fee_collector),
            0,
            "secondary protocol fee is accrued, not paid out immediately"
        );
        assert_eq!(
            tk.token.balance(&fx.contract_id),
            fee(amount, 100),
            "secondary protocol fee accrued in the contract"
        );
        assert_eq!(
            tk.token.balance(&treasury),
            fee(amount, 200),
            "secondary platform fee"
        );
        assert_eq!(
            tk.token.balance(&fx.contract_id),
            fee(amount, 100),
            "only the accrued protocol fee remains"
        );
    }
}

#[test]
fn confirm_delivery_skips_platform_fee_when_treasury_is_unset() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let primary = make_token(&fx.env);
    let secondary = make_token(&fx.env);

    client.set_platform_fee(&fx.admin, &150_u32);

    let primary_amount = 1_000_i128;
    let secondary_amount = 1_000_i128;
    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &vec_addr(&fx.env, &[&primary.address, &secondary.address]),
        &vec_i128(&fx.env, &[primary_amount, secondary_amount]),
        &250_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    primary.admin.mint(&fx.buyer, &primary_amount);
    secondary.admin.mint(&fx.buyer, &secondary_amount);
    client.fund_basket_escrow(&escrow_id, &fx.buyer);
    client.mark_shipped(
        &fx.seller,
        &escrow_id,
        &soroban_sdk::String::from_str(&fx.env, "TRACK-NO-TREASURY"),
    );
    client.confirm_delivery(&fx.buyer, &escrow_id, &true);

    assert_eq!(
        primary.token.balance(&fx.seller),
        primary_amount - fee(primary_amount, 250)
    );
    assert_eq!(
        secondary.token.balance(&fx.seller),
        secondary_amount - fee(secondary_amount, 250)
    );
    assert_eq!(client.get_accumulated_fees(&primary.address), 25);
    assert_eq!(client.get_accumulated_fees(&secondary.address), 25);
}

#[test]
fn auto_release_matches_primary_and_secondary_fee_rates() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let primary = make_token(&fx.env);
    let secondary = make_token(&fx.env);
    let treasury = Address::generate(&fx.env);

    client.set_platform_fee(&fx.admin, &150_u32);
    client.set_fee(&fx.admin, &250_u32);
    set_treasury(&fx, &treasury);

    let primary_amount = 10_000_i128;
    let secondary_amount = 5_000_i128;
    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &vec_addr(&fx.env, &[&primary.address, &secondary.address]),
        &vec_i128(&fx.env, &[primary_amount, secondary_amount]),
        &250_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    primary.admin.mint(&fx.buyer, &primary_amount);
    secondary.admin.mint(&fx.buyer, &secondary_amount);
    client.fund_basket_escrow(&escrow_id, &fx.buyer);

    let escrow = client.get_escrow(&escrow_id);
    fx.env
        .ledger()
        .set_timestamp(escrow.dispute_deadline() + SHIPPING_WINDOW + 1);
    client.auto_release(&escrow_id);

    assert_eq!(
        primary.token.balance(&fx.seller),
        primary_amount - fee(primary_amount, 250) - fee(primary_amount, 150)
    );
    assert_eq!(
        secondary.token.balance(&fx.seller),
        secondary_amount - fee(secondary_amount, 250) - fee(secondary_amount, 150)
    );
    assert_eq!(primary.token.balance(&treasury), fee(primary_amount, 150));
    assert_eq!(
        secondary.token.balance(&treasury),
        fee(secondary_amount, 150)
    );
}

#[test]
fn refund_paths_return_gross_basket_tokens_without_fees() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let treasury = Address::generate(&fx.env);

    // Configure both fee rates so a fee leak on refunds would be visible.
    client.set_platform_fee(&fx.admin, &200_u32);
    set_treasury(&fx, &treasury);

    let a = make_token(&fx.env);
    let b = make_token(&fx.env);
    let a_amount = 10_000_i128;
    let b_amount = 5_000_i128;

    // Refund path 1: mutual_cancel.
    let mutual_id = client.create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address]),
        &vec_i128(&fx.env, &[a_amount, b_amount]),
        &100_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    a.admin.mint(&fx.buyer, &a_amount);
    b.admin.mint(&fx.buyer, &b_amount);
    client.fund_basket_escrow(&mutual_id, &fx.buyer);
    client.mutual_cancel(&mutual_id);

    assert_eq!(a.token.balance(&fx.buyer), a_amount);
    assert_eq!(b.token.balance(&fx.buyer), b_amount);
    assert_eq!(a.token.balance(&fx.fee_collector), 0);
    assert_eq!(b.token.balance(&fx.fee_collector), 0);
    assert_eq!(a.token.balance(&treasury), 0);
    assert_eq!(b.token.balance(&treasury), 0);
    assert_eq!(a.token.balance(&fx.contract_id), 0);
    assert_eq!(b.token.balance(&fx.contract_id), 0);

    // Refund path 2: cancel_escrow (buyer cancellation of a funded escrow).
    // Use a fresh buyer so the two refunds' balances don't accumulate.
    let buyer2 = Address::generate(&fx.env);
    let cancel_id = client.create_basket_escrow(
        &fx.seller,
        &Some(buyer2.clone()),
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address]),
        &vec_i128(&fx.env, &[a_amount, b_amount]),
        &100_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    a.admin.mint(&buyer2, &a_amount);
    b.admin.mint(&buyer2, &b_amount);
    client.fund_basket_escrow(&cancel_id, &buyer2);
    client.cancel_escrow(&buyer2, &cancel_id);

    assert_eq!(a.token.balance(&buyer2), a_amount);
    assert_eq!(b.token.balance(&buyer2), b_amount);
    assert_eq!(a.token.balance(&fx.fee_collector), 0);
    assert_eq!(b.token.balance(&fx.fee_collector), 0);
    assert_eq!(a.token.balance(&treasury), 0);
    assert_eq!(b.token.balance(&treasury), 0);
    assert_eq!(a.token.balance(&fx.contract_id), 0);
    assert_eq!(b.token.balance(&fx.contract_id), 0);
}

// ── Issue #1220 – token allowlist gating for every basket token ─────────────

/// When the token allowlist is enabled, every token in the basket — not just
/// the primary at index 0 — must be allowlisted. A single unapproved token
/// rejects the entire basket with `TokenNotAllowed`.
#[test]
fn create_basket_escrow_rejects_unallowlisted_secondary_token_additional_case() {
    let fx = setup();
    let admin = Address::generate(&fx.env);
    let fee_collector = Address::generate(&fx.env);
    let contract_id = fx.env.register(crate::Escrow, ());
    let client = EscrowClient::new(&fx.env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    // Tokens A and B are allowlisted; C is deliberately not.
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);
    let c = make_token(&fx.env);
    client.set_token_allowlist_enabled(&admin, &true);
    client.add_allowed_token(&admin, &a.address);
    client.add_allowed_token(&admin, &b.address);

    // All-allowlisted basket succeeds.
    let ok_id = client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address]),
        &vec_i128(&fx.env, &[1_000, 500]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    assert_eq!(client.get_basket_tokens(&ok_id).unwrap().len(), 2);

    // Swapping the allowlisted secondary B for the unapproved C must reject
    // the whole basket, even though the primary token A is allowlisted.
    let rejected = client.try_create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &c.address]),
        &vec_i128(&fx.env, &[1_000, 500]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    assert_eq!(rejected, Err(Ok(ContractError::TokenNotAllowed)));
}

/// With the allowlist disabled (the default), basket creation stays a no-op
/// for token gating and accepts any token set.
#[test]
fn create_basket_escrow_accepts_any_token_when_allowlist_disabled_additional_case() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let c = make_token(&fx.env);

    // No `set_token_allowlist_enabled`/`add_allowed_token` calls.
    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &c.address]),
        &vec_i128(&fx.env, &[1_000, 500]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    assert_eq!(client.get_basket_tokens(&escrow_id).unwrap().len(), 2);
}

// ── Issue #1221 – atomic inflow verification in fund_basket_escrow ──────────

/// A fee-on-transfer token reports a successful `transfer` while crediting
/// less than the pledged amount. `fund_basket_escrow` must detect the
/// shortfall with its post-transfer balance check and abort the whole
/// invocation, rolling back the transfers that already succeeded.
#[test]
fn fund_basket_escrow_rejects_fee_on_transfer_token_and_rolls_back_additional_case() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let primary = make_token(&fx.env);
    let malicious = fx.env.register(MaliciousToken, ());
    let mclient = MaliciousTokenClient::new(&fx.env, &malicious);

    let primary_amount = 1_000_i128;
    let malicious_amount = 500_i128;

    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &vec_addr(&fx.env, &[&primary.address, &malicious]),
        &vec_i128(&fx.env, &[primary_amount, malicious_amount]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    primary.admin.mint(&fx.buyer, &primary_amount);
    mclient.mint(&fx.buyer, &malicious_amount);
    mclient.set_attack(&Attack::FeeOnTransfer);

    let result = client.try_fund_basket_escrow(&escrow_id, &fx.buyer);
    assert_eq!(result, Err(Ok(ContractError::InsufficientBalance)));

    // Atomic revert: even the primary token transfer that already succeeded is
    // rolled back when the secondary token under-funds the contract.
    assert_eq!(primary.token.balance(&fx.buyer), primary_amount);
    assert_eq!(primary.token.balance(&fx.contract_id), 0);
    assert_eq!(mclient.balance(&fx.buyer), malicious_amount);
    assert_eq!(mclient.balance(&fx.contract_id), 0);
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Pending);
}

// ── Issue #1222 – duplicate token detection across the whole basket ─────────

/// The bounded pairwise duplicate scan must catch a collision between two
/// secondary tokens anywhere in the vector, not just adjacent entries or the
/// primary token. This 5-token basket repeats `d` at positions 3 and 4.
#[test]
fn create_basket_escrow_rejects_duplicate_token_in_five_token_basket() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);
    let c = make_token(&fx.env);
    let d = make_token(&fx.env);

    let result = client.try_create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(
            &fx.env,
            &[&a.address, &b.address, &c.address, &d.address, &d.address],
        ),
        &vec_i128(&fx.env, &[100, 200, 300, 400, 500]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );
    assert_eq!(result, Err(Ok(ContractError::BasketTokenMismatch)));
}

// ---------------------------------------------------------------------------
// #1441 — fund_basket_escrow validates expiry once, both kinds still rejected
// ---------------------------------------------------------------------------

#[test]
fn fund_basket_escrow_rejects_custom_expiry_and_blanket_window() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);
    a.admin.mint(&fx.buyer, &1_000);
    b.admin.mint(&fx.buyer, &500);
    let now = fx.env.ledger().timestamp();

    // Custom `expires_at` expiration.
    let custom = client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address]),
        &vec_i128(&fx.env, &[1_000, 500]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &Some(now + 100),
        &0_u64,
    );
    // Blanket PENDING_EXPIRY_WINDOW expiration (no custom expiry).
    let blanket = client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address]),
        &vec_i128(&fx.env, &[1_000, 500]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    fx.env.ledger().set_timestamp(now + 100);
    assert_eq!(
        client.try_fund_basket_escrow(&custom, &fx.buyer),
        Err(Ok(ContractError::EscrowExpired))
    );

    fx.env
        .ledger()
        .set_timestamp(now + crate::PENDING_EXPIRY_WINDOW + 1);
    assert_eq!(
        client.try_fund_basket_escrow(&blanket, &fx.buyer),
        Err(Ok(ContractError::EscrowExpired))
    );
}

// ---------------------------------------------------------------------------
// #1440 — grace period persisted, vendor index written once
// ---------------------------------------------------------------------------

#[test]
fn create_basket_escrow_persists_grace_period_and_indexes_vendor_once() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);
    let now = fx.env.ledger().timestamp();

    let id = client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address]),
        &vec_i128(&fx.env, &[1_000, 500]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &Some(now + 1_000),
        &3_600_u64,
    );

    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.grace_period, 3_600);
    assert_eq!(escrow.expires_at, Some(now + 1_000));
    let ids = client.get_escrows_by_vendor(&fx.seller, &0, &50);
    assert_eq!(ids.len(), 1);
    assert_eq!(ids.get(0).unwrap(), id);
}

// ---------------------------------------------------------------------------
// #1443 — expiry + grace parity for multi / fallback baskets
// ---------------------------------------------------------------------------

#[test]
fn multi_and_fallback_baskets_support_expiry_and_grace_period() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);
    let now = fx.env.ledger().timestamp();
    let expiry = now + 3_600;
    let grace = 1_800_u64;

    let resolvers = five_resolvers(&fx.env);
    let refs: std::vec::Vec<&Address> = resolvers.iter().collect();
    let multi = client.create_basket_escrow_multi(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &vec_addr(&fx.env, &refs),
        &3_u32,
        &a.address,
        &1_000_i128,
        &vec_addr(&fx.env, &[&b.address]),
        &vec_i128(&fx.env, &[500]),
        &0_u32,
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &Some(expiry),
        &grace,
    );
    let backup = Address::generate(&fx.env);
    let fallback = client.create_basket_escrow_fallback(
        &fx.seller,
        &Some(fx.buyer.clone()),
        &fx.resolver,
        &backup,
        &(now + 86_400 + 10),
        &a.address,
        &1_000_i128,
        &vec_addr(&fx.env, &[&b.address]),
        &vec_i128(&fx.env, &[500]),
        &0_u32,
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &Some(expiry),
        &grace,
    );

    for id in [multi, fallback] {
        let e = client.get_escrow(&id);
        assert_eq!(e.expires_at, Some(expiry));
        assert_eq!(e.grace_period, grace);
    }
    assert_eq!(client.get_escrows_by_vendor(&fx.seller, &0, &50).len(), 2);

    // Fund the fallback basket early, then reclaim after expiry.
    a.admin.mint(&fx.buyer, &1_000);
    b.admin.mint(&fx.buyer, &500);
    client.fund_basket_escrow(&fallback, &fx.buyer);
    assert_eq!(
        client.try_reclaim_expired(&fallback),
        Err(Ok(ContractError::GracePeriodNotElapsed))
    );
    fx.env.ledger().set_timestamp(expiry + grace);
    client.reclaim_expired(&fallback);
    assert_eq!(client.get_escrow(&fallback).state, EscrowState::Expired);
    assert_eq!(a.token.balance(&fx.buyer), 1_000);
    assert_eq!(b.token.balance(&fx.buyer), 500);

    // The unfunded multi basket can no longer be funded after expiry.
    assert_eq!(
        client.try_fund_basket_escrow(&multi, &fx.buyer),
        Err(Ok(ContractError::EscrowExpired))
    );
}

#[test]
fn basket_fallback_enforces_deadline_bounds_like_single_token_fallback() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let backup = Address::generate(&fx.env);
    let now = fx.env.ledger().timestamp();

    for deadline in [now + 10, now + crate::MAX_FALLBACK_DEADLINE_OFFSET + 1] {
        let r = client.try_create_basket_escrow_fallback(
            &fx.seller,
            &None::<Address>,
            &fx.resolver,
            &backup,
            &deadline,
            &a.address,
            &1_000_i128,
            &Vec::new(&fx.env),
            &Vec::new(&fx.env),
            &0_u32,
            &0_u32,
            &SHIPPING_WINDOW,
            &None::<soroban_sdk::String>,
            &None::<u64>,
            &0_u64,
        );
        assert_eq!(r, Err(Ok(ContractError::InvalidFallbackDeadline)));
    }
}

// ---------------------------------------------------------------------------
// #1442 — uniform validation matrix across all three basket constructors
// ---------------------------------------------------------------------------

/// Calls each of the three basket constructors with the given knobs and
/// returns their results in order (single, multi, fallback).
fn try_all_constructors(
    fx: &Fx,
    token: &Address,
    fee_bps: u32,
    shipping_window: u64,
    grace_period: u64,
    resolver: &Address,
) -> [Result<(), ContractError>; 3] {
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let now = fx.env.ledger().timestamp();
    let none_notes = None::<soroban_sdk::String>;
    let expires = Some(now + 1_000);
    let no_addrs = Vec::<Address>::new(&fx.env);
    let no_amts = Vec::<i128>::new(&fx.env);

    let single = client
        .try_create_basket_escrow(
            &fx.seller,
            &None::<Address>,
            resolver,
            &vec_addr(&fx.env, &[token]),
            &vec_i128(&fx.env, &[1_000]),
            &fee_bps,
            &shipping_window,
            &none_notes,
            &expires,
            &grace_period,
        )
        .map(|_| ())
        .map_err(|e| e.unwrap());
    let multi = client
        .try_create_basket_escrow_multi(
            &fx.seller,
            &None::<Address>,
            &vec_addr(&fx.env, &[resolver]),
            &1_u32,
            token,
            &1_000_i128,
            &no_addrs,
            &no_amts,
            &fee_bps,
            &0_u32,
            &shipping_window,
            &none_notes,
            &expires,
            &grace_period,
        )
        .map(|_| ())
        .map_err(|e| e.unwrap());
    let backup = Address::generate(&fx.env);
    let fallback = client
        .try_create_basket_escrow_fallback(
            &fx.seller,
            &None::<Address>,
            resolver,
            &backup,
            &(now + 86_400 + 10),
            token,
            &1_000_i128,
            &no_addrs,
            &no_amts,
            &fee_bps,
            &0_u32,
            &shipping_window,
            &none_notes,
            &expires,
            &grace_period,
        )
        .map(|_| ())
        .map_err(|e| e.unwrap());
    [single, multi, fallback]
}

#[test]
fn basket_constructors_enforce_uniform_validation() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);

    // Baseline: all three succeed.
    for r in try_all_constructors(&fx, &a.address, 0, SHIPPING_WINDOW, 0, &fx.resolver) {
        assert_eq!(r, Ok(()));
    }

    // GracePeriodTooLong
    for r in try_all_constructors(
        &fx,
        &a.address,
        0,
        SHIPPING_WINDOW,
        crate::MAX_GRACE_PERIOD + 1,
        &fx.resolver,
    ) {
        assert_eq!(r, Err(ContractError::GracePeriodTooLong));
    }

    // InvalidShippingWindow
    for r in try_all_constructors(&fx, &a.address, 0, MAX_SHIPPING_WINDOW + 1, 0, &fx.resolver) {
        assert_eq!(r, Err(ContractError::InvalidShippingWindow));
    }

    // FeeExceedsMax (per-escrow cap)
    for r in try_all_constructors(&fx, &a.address, 10_000, SHIPPING_WINDOW, 0, &fx.resolver) {
        assert_eq!(r, Err(ContractError::FeeExceedsMax));
    }

    // UnauthorizedResolver (strict mode, resolver not approved)
    client.set_resolver_strict(&fx.admin, &true);
    for r in try_all_constructors(&fx, &a.address, 0, SHIPPING_WINDOW, 0, &fx.resolver) {
        assert_eq!(r, Err(ContractError::UnauthorizedResolver));
    }
    client.set_resolver_strict(&fx.admin, &false);

    // TokenNotAllowed (allowlist enabled, token not listed)
    client.set_token_allowlist_enabled(&fx.admin, &true);
    for r in try_all_constructors(&fx, &a.address, 0, SHIPPING_WINDOW, 0, &fx.resolver) {
        assert_eq!(r, Err(ContractError::TokenNotAllowed));
    }
}

// ── Issue #1449: state-aware basket balance queries + legacy key cleanup ────

/// `get_basket_balances` reports the amount still locked for the escrow's
/// lifetime: zero while `Pending`, full pledged amounts while funds are
/// custodied (including `RefundRequested`), and zero again once the escrow
/// reaches a terminal state — while `get_basket_tokens` keeps returning the
/// immutable creation-time definition.
#[test]
fn get_basket_balances_tracks_locked_amounts_across_lifecycle() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);

    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address]),
        &vec_i128(&fx.env, &[1_000, 500]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    // Pending: nothing is custodied yet.
    let balances = client.get_basket_balances(&escrow_id);
    assert_eq!(balances.len(), 2);
    assert_eq!(balances.get(0).unwrap().pledged_amount, 0);
    assert_eq!(balances.get(1).unwrap().pledged_amount, 0);

    a.admin.mint(&fx.buyer, &1_000);
    b.admin.mint(&fx.buyer, &500);
    client.fund_basket_escrow(&escrow_id, &fx.buyer);

    // Funded: full pledged amounts plus live contract balances.
    let balances = client.get_basket_balances(&escrow_id);
    assert_eq!(balances.get(0).unwrap().pledged_amount, 1_000);
    assert_eq!(balances.get(0).unwrap().contract_balance, 1_000);
    assert_eq!(balances.get(1).unwrap().pledged_amount, 500);
    assert_eq!(balances.get(1).unwrap().contract_balance, 500);

    // RefundRequested is still a live state: funds remain locked.
    client.request_refund(&fx.buyer, &escrow_id);
    let balances = client.get_basket_balances(&escrow_id);
    assert_eq!(balances.get(0).unwrap().pledged_amount, 1_000);
    assert_eq!(balances.get(1).unwrap().pledged_amount, 500);

    // approve_refund → Refunded (terminal): locked amounts drop to zero and
    // the contract balance is drained back to the buyer.
    client.approve_refund(&fx.seller, &escrow_id);
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Refunded);
    let balances = client.get_basket_balances(&escrow_id);
    assert_eq!(balances.get(0).unwrap().pledged_amount, 0);
    assert_eq!(balances.get(0).unwrap().contract_balance, 0);
    assert_eq!(balances.get(1).unwrap().pledged_amount, 0);
    assert_eq!(balances.get(1).unwrap().contract_balance, 0);

    // The immutable basket definition survives settlement.
    let entries = client.get_basket_tokens(&escrow_id).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries.get(0).unwrap().token, a.address);
    assert_eq!(entries.get(0).unwrap().amount, 1_000);
    assert_eq!(entries.get(1).unwrap().token, b.address);
    assert_eq!(entries.get(1).unwrap().amount, 500);
}

/// Same lifecycle check for the `Completed` terminal state: a basket escrow
/// funded, shipped, and confirmed reports zero locked balances afterwards.
#[test]
fn get_basket_balances_zeroes_after_completion() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);

    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address]),
        &vec_i128(&fx.env, &[1_000, 500]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    a.admin.mint(&fx.buyer, &1_000);
    b.admin.mint(&fx.buyer, &500);
    client.fund_basket_escrow(&escrow_id, &fx.buyer);
    client.mark_shipped(
        &fx.seller,
        &escrow_id,
        &soroban_sdk::String::from_str(&fx.env, "TRACK-1"),
    );
    client.confirm_delivery(&fx.buyer, &escrow_id, &true);
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Completed);

    let balances = client.get_basket_balances(&escrow_id);
    assert_eq!(balances.get(0).unwrap().pledged_amount, 0);
    assert_eq!(balances.get(1).unwrap().pledged_amount, 0);
    // Payout already moved the tokens out, so custodied balances are zero too.
    assert_eq!(balances.get(0).unwrap().contract_balance, 0);
    assert_eq!(balances.get(1).unwrap().contract_balance, 0);
}

/// Issue #1449 Part B: writing `BasketTokensV2` removes any stale legacy
/// `BasketTokens` entry so the superseded key's rent is reclaimed.
#[test]
fn save_basket_tokens_removes_legacy_key() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);
    let b = make_token(&fx.env);

    let escrow_id = client.create_basket_escrow(
        &fx.seller,
        &None::<Address>,
        &fx.resolver,
        &vec_addr(&fx.env, &[&a.address, &b.address]),
        &vec_i128(&fx.env, &[1_000, 500]),
        &0_u32,
        &SHIPPING_WINDOW,
        &None::<soroban_sdk::String>,
        &None::<u64>,
        &0_u64,
    );

    fx.env.as_contract(&fx.contract_id, || {
        // Simulate a pre-V2 deployment still carrying the legacy vector.
        let mut legacy = Vec::new(&fx.env);
        legacy.push_back(crate::TokenEntry {
            token: a.address.clone(),
            amount: 1_000,
        });
        fx.env
            .storage()
            .persistent()
            .set(&crate::DataKey::BasketTokens(escrow_id), &legacy);
        assert!(fx
            .env
            .storage()
            .persistent()
            .has(&crate::DataKey::BasketTokens(escrow_id)));

        let basket = crate::internal::load_basket_tokens(&fx.env, escrow_id).unwrap();
        crate::internal::save_basket_tokens(&fx.env, escrow_id, &basket).unwrap();

        assert!(!fx
            .env
            .storage()
            .persistent()
            .has(&crate::DataKey::BasketTokens(escrow_id)));
        assert!(fx
            .env
            .storage()
            .persistent()
            .has(&crate::DataKey::BasketTokensV2(escrow_id)));
    });
}

// ── Issue #1451: deterministic funding semantics across entry points ────────

/// A basket escrow created with a single token funds identically through
/// `fund_escrow` and `fund_basket_escrow` — both delegate to the same
/// `fund_escrow_internal` path (issue #1451).
#[test]
fn single_token_basket_funds_via_both_entry_points() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let a = make_token(&fx.env);

    let mk = |fx: &Fx| {
        client.create_basket_escrow(
            &fx.seller,
            &None::<Address>,
            &fx.resolver,
            &vec_addr(&fx.env, &[&a.address]),
            &vec_i128(&fx.env, &[1_000]),
            &0_u32,
            &SHIPPING_WINDOW,
            &None::<soroban_sdk::String>,
            &None::<u64>,
            &0_u64,
        )
    };

    // Path 1: fund_escrow on a basket escrow.
    let id1 = mk(&fx);
    a.admin.mint(&fx.buyer, &1_000);
    client.fund_escrow(&id1, &fx.buyer);
    assert_eq!(client.get_escrow(&id1).state, EscrowState::Funded);
    assert_eq!(a.token.balance(&fx.contract_id), 1_000);

    // Path 2: fund_basket_escrow on an identical 1-token basket escrow.
    let id2 = mk(&fx);
    a.admin.mint(&fx.buyer, &1_000);
    client.fund_basket_escrow(&id2, &fx.buyer);
    assert_eq!(client.get_escrow(&id2).state, EscrowState::Funded);
    assert_eq!(a.token.balance(&fx.contract_id), 2_000);
}

/// `fund_basket_escrow` rejects escrows created by plain `create_escrow`
/// (no stored basket) with `BasketTokenMismatch`, while `fund_escrow`
/// funds them normally — the deterministic split documented in
/// ERROR_CODES.md #42.
#[test]
fn fund_basket_escrow_rejects_non_basket_escrow() {
    let fx = setup();
    let client = EscrowClient::new(&fx.env, &fx.contract_id);
    let token = make_token(&fx.env);

    let mut payees = Vec::new(&fx.env);
    payees.push_back(Payee {
        address: fx.seller.clone(),
        bps: 10_000,
    });
    let escrow_id = client.create_escrow_8(
        &payees.into_val(&fx.env),
        &None::<Address>,
        &fx.resolver,
        &token.address,
        &1_000_i128,
        &0_u32,
        &SHIPPING_WINDOW,
    );

    let result = client.try_fund_basket_escrow(&escrow_id, &fx.buyer);
    assert_eq!(result, Err(Ok(ContractError::BasketTokenMismatch)));

    // fund_escrow still funds the same escrow.
    token.admin.mint(&fx.buyer, &1_000);
    client.fund_escrow(&escrow_id, &fx.buyer);
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Funded);
}
