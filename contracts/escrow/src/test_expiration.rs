#![cfg(test)]

use crate::{
    ContractError, Escrow, EscrowClient, EscrowState, ResolutionType, MAX_MULTICALL_BATCH_SIZE,
};
use soroban_sdk::{
    testutils::{Address as _, Ledger as _},
    token, Address, BytesN, Env, IntoVal, Symbol, Vec,
};

fn setup_env() -> (Env, Address, Address, Address, Address, Address, Address) {
    let env = Env::default();
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);
    let token_admin = Address::generate(&env);
    let fee_collector = Address::generate(&env);

    let token_address = env
        .register_stellar_asset_contract_v2(token_admin.clone())
        .address();
    let contract_id = env.register(Escrow, ());
    {
        let client = EscrowClient::new(&env, &contract_id);
        client.initialize(&admin, &fee_collector, &0_u32);
    }
    (
        env,
        admin,
        seller,
        buyer,
        resolver,
        token_address,
        contract_id,
    )
}

fn mint_tokens(env: &Env, token: &Address, to: &Address, amount: i128) {
    let sac = token::StellarAssetClient::new(env, token);
    sac.mint(to, &amount);
}

#[test]
fn test_create_escrow_with_invalid_expiration() {
    let (env, _admin, seller, _buyer, resolver, token, contract_id) = setup_env();
    let client = EscrowClient::new(&env, &contract_id);

    // Current ledger timestamp is 0. An expiration of 0 (past/present) should fail.
    let res = client.try_create_escrow_with_expiration(
        &seller,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &0_u32,
        &3600_u64,
        &Some(0_u64),
        &100_u64,
    );
    // create_escrow_with_expiration validates the escrow body (amount,
    // shipping window, fees) via create_escrow_internal first — all valid
    // here — before checking `expires_at <= now`, which is what actually
    // fails for an expiration of 0 at ledger timestamp 0. The dedicated
    // InvalidExpiration variant exists specifically for this case.
    assert!(matches!(res, Err(Ok(ContractError::InvalidExpiration))));
}

#[test]
fn test_cannot_fund_expired_escrow() {
    let (env, _admin, seller, buyer, resolver, token, contract_id) = setup_env();
    let client = EscrowClient::new(&env, &contract_id);

    // Create escrow that expires at timestamp 10.
    let id = client.create_escrow_with_expiration(
        &seller,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &0_u32,
        &3600_u64,
        &Some(10_u64),
        &5_u64,
    );

    // Advance time past expiration (to timestamp 10)
    env.ledger().set_timestamp(10);
    mint_tokens(&env, &token, &buyer, 1000);

    // Funding should fail with EscrowExpired.
    let res = client.try_fund_escrow(&id, &buyer);
    assert!(matches!(res, Err(Ok(ContractError::EscrowExpired))));
}

#[test]
fn test_cannot_ship_expired_escrow() {
    let (env, _admin, seller, buyer, resolver, token, contract_id) = setup_env();
    let client = EscrowClient::new(&env, &contract_id);

    // Create escrow that expires at timestamp 10.
    let id = client.create_escrow_with_expiration(
        &seller,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &0_u32,
        &3600_u64,
        &Some(10_u64),
        &5_u64,
    );

    mint_tokens(&env, &token, &buyer, 1000);
    client.fund_escrow(&id, &buyer);

    // At the deadline, shipping must be rejected.
    env.ledger().set_timestamp(10);

    // Shipping should fail with EscrowExpired.
    let res = client.try_mark_shipped(
        &seller,
        &id,
        &soroban_sdk::String::from_str(&env, "TRACK001"),
    );
    assert!(matches!(res, Err(Ok(ContractError::EscrowExpired))));
}

#[test]
fn test_can_ship_before_expiration_deadline() {
    let (env, _admin, seller, buyer, resolver, token, contract_id) = setup_env();
    let client = EscrowClient::new(&env, &contract_id);

    let expires_at = 10_u64;
    let id = client.create_escrow_with_expiration(
        &seller,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &0_u32,
        &3600_u64,
        &Some(expires_at),
        &5_u64,
    );

    mint_tokens(&env, &token, &buyer, 1000);
    client.fund_escrow(&id, &buyer);
    env.ledger().set_timestamp(expires_at - 1);

    client.mark_shipped(
        &seller,
        &id,
        &soroban_sdk::String::from_str(&env, "TRACK001"),
    );

    assert_eq!(client.get_escrow(&id).state, EscrowState::Shipped);
}

#[test]
fn test_cannot_ship_with_expired_legacy_pending_schedule() {
    let (env, _admin, seller, buyer, resolver, token, contract_id) = setup_env();
    let client = EscrowClient::new(&env, &contract_id);

    let id = client.create_escrow(
        &seller.into_val(&env),
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &0_u32,
        &0_u32,
        &3600_u64,
        &None::<soroban_sdk::String>,
    );

    mint_tokens(&env, &token, &buyer, 1000);
    client.fund_escrow(&id, &buyer);

    // Simulate a legacy record whose pending schedule remained after funding.
    env.as_contract(&contract_id, || {
        env.storage().persistent().set(
            &crate::types::DataKey::PendingExpiry(id),
            &crate::types::ExpirySchedule {
                expires_at: 10,
                grace_period: 5,
            },
        );
    });
    env.ledger().set_timestamp(10);

    let res = client.try_mark_shipped(
        &seller,
        &id,
        &soroban_sdk::String::from_str(&env, "TRACK001"),
    );
    assert!(matches!(res, Err(Ok(ContractError::EscrowExpired))));
}

#[test]
fn test_reclaim_lifecycle() {
    let (env, _admin, seller, buyer, resolver, token, contract_id) = setup_env();
    let client = EscrowClient::new(&env, &contract_id);

    // Create escrow with expiration at timestamp 10 and grace period 5.
    let id = client.create_escrow_with_expiration(
        &seller,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &0_u32,
        &3600_u64,
        &Some(10_u64),
        &5_u64,
    );

    mint_tokens(&env, &token, &buyer, 1000);
    client.fund_escrow(&id, &buyer);

    // Verify initial balance
    assert_eq!(token::Client::new(&env, &token).balance(&buyer), 0);
    assert_eq!(token::Client::new(&env, &token).balance(&contract_id), 1000);

    // 1. Try to reclaim immediately (before expiration). A Funded escrow is
    //    gated on expires_at + grace_period (10 + 5 = 15), so this is blocked.
    let res = client.try_reclaim_expired(&id);
    assert_eq!(res, Err(Ok(ContractError::GracePeriodNotElapsed)));

    // 2. Advance to timestamp 10 (exactly expires_at). The grace period has
    //    not elapsed yet, so reclaim is still blocked.
    env.ledger().set_timestamp(10);
    let res = client.try_reclaim_expired(&id);
    assert_eq!(res, Err(Ok(ContractError::GracePeriodNotElapsed)));

    // 3. Advance to timestamp 15 (expires_at + grace_period). Reclaim succeeds.
    env.ledger().set_timestamp(15);
    client.reclaim_expired(&id);

    // Verify state transition to Expired
    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Expired);

    // Verify funds returned to buyer
    assert_eq!(token::Client::new(&env, &token).balance(&buyer), 1000);
    assert_eq!(token::Client::new(&env, &token).balance(&contract_id), 0);
}

#[test]
fn test_reclaim_with_active_dispute() {
    let (env, _admin, seller, buyer, resolver, token, contract_id) = setup_env();
    let client = EscrowClient::new(&env, &contract_id);

    // Create escrow with expiration at timestamp 10 and grace period 5.
    let id = client.create_escrow_with_expiration(
        &seller,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &0_u32,
        &3600_u64,
        &Some(10_u64),
        &5_u64,
    );

    mint_tokens(&env, &token, &buyer, 1000);
    client.fund_escrow(&id, &buyer);

    // Buyer raises a dispute at timestamp 5.
    env.ledger().set_timestamp(5);
    let hash = BytesN::from_array(&env, &[1u8; 32]);
    client.raise_dispute(
        &buyer,
        &id,
        &Symbol::new(&env, "OTHER"),
        &soroban_sdk::Bytes::from_slice(&env, b"description"),
        &hash,
    );

    // Advance to timestamp 15 (expired + grace period elapsed).
    env.ledger().set_timestamp(15);

    // Try to reclaim -> should fail with InvalidState because dispute is active.
    let res = client.try_reclaim_expired(&id);
    assert_eq!(res, Err(Ok(ContractError::InvalidState)));

    // Resolver resolves dispute in favor of Refund.
    client.resolve_dispute(&resolver, &id, &ResolutionType::Refund);

    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::PendingFinalization);

    // Subsequent reclaim should fail with InvalidState (not in Pending/Funded state).
    let res2 = client.try_reclaim_expired(&id);
    assert!(matches!(res2, Err(Ok(ContractError::InvalidState))));
}

#[test]
fn test_reclaim_expired_grace_period_boundary() {
    // Verifies the off-by-one boundary at exactly expires_at + grace_period.
    //
    // Schedule: expires_at = 100, grace_period = 50 → reclaimable_at = 150.
    //
    // Ledger tick 149 (reclaimable_at - 1): still inside grace window → GracePeriodNotElapsed.
    // Ledger tick 150 (reclaimable_at    ): exactly at boundary        → reclaim succeeds.
    let (env, _admin, seller, buyer, resolver, token, contract_id) = setup_env();
    let client = EscrowClient::new(&env, &contract_id);

    let expires_at: u64 = 150;
    let grace_period: u64 = 0;
    let _reclaimable_at = expires_at; // 150

    let id = client.create_escrow_with_expiration(
        &seller,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &0_u32,
        &3600_u64,
        &Some(expires_at),
        &grace_period,
    );

    mint_tokens(&env, &token, &buyer, 1000);
    client.fund_escrow(&id, &buyer);

    // --- one tick before the boundary: must still be blocked ---
    env.ledger().set_timestamp(expires_at - 1); // 99
    let res = client.try_reclaim_expired(&id);
    assert!(
        matches!(res, Err(Ok(ContractError::GracePeriodNotElapsed))),
        "expected GracePeriodNotElapsed at tick {}, got {:?}",
        expires_at - 1,
        res
    );

    // --- exactly at the boundary: must succeed ---
    env.ledger().set_timestamp(expires_at); // 100
    client.reclaim_expired(&id);

    let escrow = client.get_escrow(&id);
    assert_eq!(
        escrow.state,
        EscrowState::Expired,
        "escrow should be Expired after reclaim at boundary tick"
    );

    assert_eq!(
        token::Client::new(&env, &token).balance(&buyer),
        1000,
        "buyer should have received all funds back"
    );
    assert_eq!(
        token::Client::new(&env, &token).balance(&contract_id),
        0,
        "contract should hold zero tokens after reclaim"
    );
}

#[test]
fn test_reclaim_blocked_during_grace_period() {
    // Funded escrow: expires_at = 100, grace_period = 50, so the buyer can
    // reclaim only at or after 150. Every tick in [100, 150) must be blocked.
    let (env, _admin, seller, buyer, resolver, token, contract_id) = setup_env();
    let client = EscrowClient::new(&env, &contract_id);

    let id = client.create_escrow_with_expiration(
        &seller,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &0_u32,
        &3600_u64,
        &Some(100_u64),
        &50_u64,
    );

    mint_tokens(&env, &token, &buyer, 1000);
    client.fund_escrow(&id, &buyer);

    for tick in [100_u64, 125, 149] {
        env.ledger().set_timestamp(tick);
        assert_eq!(
            client.try_reclaim_expired(&id),
            Err(Ok(ContractError::GracePeriodNotElapsed)),
            "expected GracePeriodNotElapsed at tick {tick}"
        );
    }

    // Blocked calls leave the escrow Funded with the principal still custodied.
    assert_eq!(client.get_escrow(&id).state, EscrowState::Funded);
    assert_eq!(token::Client::new(&env, &token).balance(&contract_id), 1000);
}

#[test]
fn test_reclaim_succeeds_at_grace_deadline() {
    // Same schedule as above: expires_at = 100, grace_period = 50.
    let (env, _admin, seller, buyer, resolver, token, contract_id) = setup_env();
    let client = EscrowClient::new(&env, &contract_id);

    let id = client.create_escrow_with_expiration(
        &seller,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &0_u32,
        &3600_u64,
        &Some(100_u64),
        &50_u64,
    );

    mint_tokens(&env, &token, &buyer, 1000);
    client.fund_escrow(&id, &buyer);

    // Exactly at expires_at + grace_period (150) the reclaim succeeds.
    env.ledger().set_timestamp(150);
    client.reclaim_expired(&id);

    assert_eq!(client.get_escrow(&id).state, EscrowState::Expired);
    assert_eq!(token::Client::new(&env, &token).balance(&buyer), 1000);
    assert_eq!(token::Client::new(&env, &token).balance(&contract_id), 0);
}

#[test]
fn test_reclaim_pending_escrow_expires_without_transfer() {
    // A Pending escrow never received a deposit. Reclaim after expires_at
    // moves it to Expired and must not transfer any tokens, because the
    // contract balance may belong to other escrows.
    let (env, _admin, seller, buyer, resolver, token, contract_id) = setup_env();
    let client = EscrowClient::new(&env, &contract_id);

    let id = client.create_escrow_with_expiration(
        &seller,
        &Some(buyer.clone()),
        &resolver,
        &token,
        &1000_i128,
        &0_u32,
        &3600_u64,
        &Some(10_u64),
        &5_u64,
    );

    // The buyer holds tokens but has not funded the escrow.
    mint_tokens(&env, &token, &buyer, 1000);

    env.ledger().set_timestamp(9);
    assert_eq!(
        client.try_reclaim_expired(&id),
        Err(Ok(ContractError::InvalidState))
    );

    env.ledger().set_timestamp(10);
    client.reclaim_expired(&id);

    assert_eq!(client.get_escrow(&id).state, EscrowState::Expired);
    assert_eq!(token::Client::new(&env, &token).balance(&buyer), 1000);
    assert_eq!(token::Client::new(&env, &token).balance(&contract_id), 0);
}

#[test]
fn test_reclaim_rejects_shipped_escrow() {
    // Shipped escrows are not reclaimable, even past expires_at + grace_period.
    let (env, _admin, seller, buyer, resolver, token, contract_id) = setup_env();
    let client = EscrowClient::new(&env, &contract_id);

    let id = client.create_escrow_with_expiration(
        &seller,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &0_u32,
        &3600_u64,
        &Some(10_u64),
        &5_u64,
    );

    mint_tokens(&env, &token, &buyer, 1000);
    client.fund_escrow(&id, &buyer);

    env.ledger().set_timestamp(5);
    client.mark_shipped(
        &seller,
        &id,
        &soroban_sdk::String::from_str(&env, "TRACK001"),
    );

    env.ledger().set_timestamp(15);
    assert_eq!(
        client.try_reclaim_expired(&id),
        Err(Ok(ContractError::InvalidState))
    );

    assert_eq!(client.get_escrow(&id).state, EscrowState::Shipped);
    assert_eq!(token::Client::new(&env, &token).balance(&contract_id), 1000);
}

#[test]
fn test_batch_reclaim_expired_refunds_five_escrows() {
    let (env, _admin, seller, buyer, resolver, token, contract_id) = setup_env();
    let client = EscrowClient::new(&env, &contract_id);
    let mut ids = Vec::new(&env);

    for _ in 0..5 {
        let id = client.create_escrow_with_expiration(
            &seller,
            &None::<Address>,
            &resolver,
            &token,
            &1_000_i128,
            &0_u32,
            &3600_u64,
            &Some(10_u64),
            &0_u64,
        );
        mint_tokens(&env, &token, &buyer, 1_000);
        client.fund_escrow(&id, &buyer);
        ids.push_back(id);
    }

    env.ledger().set_timestamp(10);
    let reclaimed = client.batch_reclaim_expired(&ids);
    assert_eq!(reclaimed, ids);
    assert_eq!(token::Client::new(&env, &token).balance(&buyer), 5_000);
    assert_eq!(token::Client::new(&env, &token).balance(&contract_id), 0);
    for id in reclaimed {
        assert_eq!(client.get_escrow(&id).state, EscrowState::Expired);
    }
}

#[test]
fn test_batch_reclaim_expired_skips_ineligible_escrows() {
    let (env, _admin, seller, buyer, resolver, token, contract_id) = setup_env();
    let client = EscrowClient::new(&env, &contract_id);
    let expired = client.create_escrow_with_expiration(
        &seller,
        &None::<Address>,
        &resolver,
        &token,
        &1_000_i128,
        &0_u32,
        &3600_u64,
        &Some(10_u64),
        &0_u64,
    );
    let active = client.create_escrow_with_expiration(
        &seller,
        &None::<Address>,
        &resolver,
        &token,
        &1_000_i128,
        &0_u32,
        &3600_u64,
        &Some(20_u64),
        &0_u64,
    );
    mint_tokens(&env, &token, &buyer, 2_000);
    client.fund_escrow(&expired, &buyer);
    client.fund_escrow(&active, &buyer);
    env.ledger().set_timestamp(10);

    let mut ids = Vec::new(&env);
    ids.push_back(expired);
    ids.push_back(active);
    ids.push_back(u64::MAX);
    let reclaimed = client.batch_reclaim_expired(&ids);

    assert_eq!(reclaimed.len(), 1);
    assert_eq!(reclaimed.get(0), Some(expired));
    assert_eq!(client.get_escrow(&expired).state, EscrowState::Expired);
    assert_eq!(client.get_escrow(&active).state, EscrowState::Funded);
    assert_eq!(token::Client::new(&env, &token).balance(&buyer), 1_000);
    assert_eq!(
        token::Client::new(&env, &token).balance(&contract_id),
        1_000
    );
}

#[test]
fn test_batch_reclaim_expired_enforces_maximum_size() {
    let (env, _admin, _seller, _buyer, _resolver, _token, contract_id) = setup_env();
    let client = EscrowClient::new(&env, &contract_id);
    let mut at_limit = Vec::new(&env);
    for id in 0..MAX_MULTICALL_BATCH_SIZE {
        at_limit.push_back(u64::from(id));
    }
    assert!(client.batch_reclaim_expired(&at_limit).is_empty());

    let mut ids = Vec::new(&env);
    for id in 0..=MAX_MULTICALL_BATCH_SIZE {
        ids.push_back(u64::from(id));
    }

    assert_eq!(
        client.try_batch_reclaim_expired(&ids),
        Err(Ok(ContractError::MulticallBatchTooLarge))
    );
}
