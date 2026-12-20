#![cfg(test)]
//! Tests for the expiration-based escape hatch for multi-resolver deadlocks
//! (`resolve_deadlocked_dispute`). When resolver votes are split and no
//! threshold is reachable, funds would otherwise stay frozen in `Disputed`
//! forever.

use super::*;
use soroban_sdk::{
    symbol_short,
    testutils::{Address as _, Ledger},
    token, Address, BytesN, Env, Vec,
};

struct MultiSetup {
    client: EscrowClient<'static>,
    admin: Address,
    seller: Address,
    buyer: Address,
    resolvers: Vec<Address>,
    token: Address,
    id: u64,
}

fn setup(env: &Env, threshold: u32, resolver_count: u32) -> MultiSetup {
    env.mock_all_auths();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(env, &contract_id);

    let admin = Address::generate(env);
    let fee_collector = Address::generate(env);
    client.initialize(&admin, &fee_collector, &0_u32);

    let seller = Address::generate(env);
    let buyer = Address::generate(env);
    let token_admin = Address::generate(env);
    let token = env
        .register_stellar_asset_contract_v2(token_admin)
        .address();
    token::StellarAssetClient::new(env, &token).mint(&buyer, &1000);

    let mut resolvers = Vec::new(env);
    for _ in 0..resolver_count {
        resolvers.push_back(Address::generate(env));
    }

    let id = client.create_escrow_multi(
        &seller,
        &Some(buyer.clone()),
        &resolvers,
        &threshold,
        &token,
        &1000,
        &0,
        &3600,
    );
    client.fund_escrow(&id, &buyer);
    client.raise_dispute(
        &buyer,
        &id,
        &symbol_short!("OTHER"),
        &soroban_sdk::Bytes::from_slice(env, b"split committee"),
        &BytesN::from_array(env, &[1; 32]),
    );

    MultiSetup {
        client,
        admin,
        seller,
        buyer,
        resolvers,
        token,
        id,
    }
}

impl MultiSetup {
    fn resolver(&self, index: u32) -> Address {
        self.resolvers.get(index).unwrap()
    }
}

#[test]
fn split_majority_release_resolves_after_window() {
    let env = Env::default();
    env.ledger().set_timestamp(1_000_000);
    let s = setup(&env, 3, 3);

    // Two Release votes with a unanimous threshold of 3: no threshold, and
    // resolver C abstains.
    s.client
        .resolve_dispute(&s.resolver(0), &s.id, &ResolutionType::Release);
    s.client
        .resolve_dispute(&s.resolver(1), &s.id, &ResolutionType::Release);
    assert_eq!(s.client.get_escrow(&s.id).state, EscrowState::Disputed);

    env.ledger()
        .set_timestamp(env.ledger().timestamp() + crate::DISPUTE_DEADLOCK_WINDOW + 1);
    s.client.resolve_deadlocked_dispute(&s.id);
    assert_eq!(
        s.client.get_escrow(&s.id).state,
        EscrowState::PendingFinalization
    );

    env.ledger()
        .set_timestamp(env.ledger().timestamp() + crate::APPEAL_WINDOW + 1);
    s.client.finalize_dispute(&s.admin, &s.id);
    assert_eq!(s.client.get_escrow(&s.id).state, EscrowState::Completed);
}

#[test]
fn tied_vote_resolves_to_weighted_split_after_window() {
    let env = Env::default();
    env.ledger().set_timestamp(1_000_000);
    let s = setup(&env, 3, 3);

    s.client
        .resolve_dispute(&s.resolver(0), &s.id, &ResolutionType::Release);
    s.client
        .resolve_dispute(&s.resolver(1), &s.id, &ResolutionType::Refund);

    env.ledger()
        .set_timestamp(env.ledger().timestamp() + crate::DISPUTE_DEADLOCK_WINDOW + 1);
    s.client.resolve_deadlocked_dispute(&s.id);
    assert_eq!(
        s.client.get_escrow(&s.id).state,
        EscrowState::PendingFinalization
    );
    // Canonical deadlock marker distinguishes the fallback ruling.
    let dispute = s.client.get_dispute(&s.id).unwrap();
    assert_eq!(dispute.resolution_reason, Some(symbol_short!("DEADLOCK")));

    env.ledger()
        .set_timestamp(env.ledger().timestamp() + crate::APPEAL_WINDOW + 1);
    s.client.finalize_dispute(&s.admin, &s.id);

    // Weighted average of Release (10000) and Refund (0) is Split(5000):
    // 500 to the seller, 500 back to the buyer (fee_bps is 0 in this fixture).
    let tc = token::Client::new(&env, &s.token);
    assert_eq!(s.client.get_escrow(&s.id).state, EscrowState::Completed);
    assert_eq!(tc.balance(&s.seller), 500);
    assert_eq!(tc.balance(&s.buyer), 500);
}

#[test]
fn all_resolvers_voted_deadlock_resolves_before_window() {
    let env = Env::default();
    env.ledger().set_timestamp(1_000_000);
    let s = setup(&env, 3, 3);

    // Every committee member votes with no exact-type quorum: Release,
    // Refund, and Split(6000) can never agree on one ResolutionType.
    s.client
        .resolve_dispute(&s.resolver(0), &s.id, &ResolutionType::Release);
    s.client
        .resolve_dispute(&s.resolver(1), &s.id, &ResolutionType::Refund);
    s.client
        .resolve_dispute(&s.resolver(2), &s.id, &ResolutionType::Split(6_000));

    // votes.len() == resolvers.count(): no further vote can arrive, so the
    // deadlock fallback runs immediately without waiting out the window.
    s.client.resolve_deadlocked_dispute(&s.id);
    assert_eq!(
        s.client.get_escrow(&s.id).state,
        EscrowState::PendingFinalization
    );

    env.ledger()
        .set_timestamp(env.ledger().timestamp() + crate::APPEAL_WINDOW + 1);
    s.client.finalize_dispute(&s.admin, &s.id);

    // Weighted average: (10000 + 0 + 6000) / 3 = 5333 -> Split(5333):
    // floor(1000 * 5333 / 10000) = 533 to the seller, 467 to the buyer.
    let tc = token::Client::new(&env, &s.token);
    assert_eq!(s.client.get_escrow(&s.id).state, EscrowState::Completed);
    assert_eq!(tc.balance(&s.seller), 533);
    assert_eq!(tc.balance(&s.buyer), 467);
}

#[test]
fn split_only_votes_deadlock_to_weighted_average() {
    let env = Env::default();
    env.ledger().set_timestamp(1_000_000);
    let s = setup(&env, 3, 3);

    // Three different split parameters: no exact-type quorum is reachable,
    // but the weighted average still yields a deterministic ruling.
    for (i, bps) in [4_000_u32, 5_000, 6_000].iter().enumerate() {
        s.client
            .resolve_dispute(&s.resolver(i as u32), &s.id, &ResolutionType::Split(*bps));
    }

    s.client.resolve_deadlocked_dispute(&s.id);

    env.ledger()
        .set_timestamp(env.ledger().timestamp() + crate::APPEAL_WINDOW + 1);
    s.client.finalize_dispute(&s.admin, &s.id);

    // Average of 4000/5000/6000 = 5000 -> Split(5000): 500 / 500.
    let tc = token::Client::new(&env, &s.token);
    assert_eq!(s.client.get_escrow(&s.id).state, EscrowState::Completed);
    assert_eq!(tc.balance(&s.seller), 500);
    assert_eq!(tc.balance(&s.buyer), 500);
}

#[test]
fn deadlock_before_window_is_rejected() {
    let env = Env::default();
    env.ledger().set_timestamp(1_000_000);
    let s = setup(&env, 3, 3);

    s.client
        .resolve_dispute(&s.resolver(0), &s.id, &ResolutionType::Release);
    s.client
        .resolve_dispute(&s.resolver(1), &s.id, &ResolutionType::Refund);

    env.ledger()
        .set_timestamp(env.ledger().timestamp() + crate::DISPUTE_DEADLOCK_WINDOW - 1);
    assert_eq!(
        s.client.try_resolve_deadlocked_dispute(&s.id),
        Err(Ok(ContractError::DisputeNotDeadlocked))
    );
}

#[test]
fn no_votes_is_not_a_deadlock() {
    let env = Env::default();
    env.ledger().set_timestamp(1_000_000);
    let s = setup(&env, 3, 3);

    env.ledger()
        .set_timestamp(env.ledger().timestamp() + crate::DISPUTE_DEADLOCK_WINDOW + 1);
    assert_eq!(
        s.client.try_resolve_deadlocked_dispute(&s.id),
        Err(Ok(ContractError::NoResolverVotes))
    );
}

#[test]
fn met_threshold_already_moved_to_pending_finalization() {
    let env = Env::default();
    env.ledger().set_timestamp(1_000_000);
    // Threshold 1: a single vote resolves immediately, so there is no deadlock.
    let s = setup(&env, 1, 2);

    s.client
        .resolve_dispute(&s.resolver(0), &s.id, &ResolutionType::Release);
    assert_eq!(
        s.client.get_escrow(&s.id).state,
        EscrowState::PendingFinalization
    );

    env.ledger()
        .set_timestamp(env.ledger().timestamp() + crate::DISPUTE_DEADLOCK_WINDOW + 1);
    assert_eq!(
        s.client.try_resolve_deadlocked_dispute(&s.id),
        Err(Ok(ContractError::InvalidState))
    );
}

#[test]
fn deadlock_at_exact_window_boundary_is_rejected() {
    let env = Env::default();
    env.ledger().set_timestamp(1_000_000);
    let s = setup(&env, 3, 3);

    s.client
        .resolve_dispute(&s.resolver(0), &s.id, &ResolutionType::Release);
    s.client
        .resolve_dispute(&s.resolver(1), &s.id, &ResolutionType::Refund);

    // The window must have *strictly* elapsed: now == disputed_at + window fails.
    env.ledger()
        .set_timestamp(env.ledger().timestamp() + crate::DISPUTE_DEADLOCK_WINDOW);
    assert_eq!(
        s.client.try_resolve_deadlocked_dispute(&s.id),
        Err(Ok(ContractError::DisputeNotDeadlocked))
    );
}

#[test]
fn consecutive_deadlock_resolutions_second_call_is_invalid_state() {
    let env = Env::default();
    env.ledger().set_timestamp(1_000_000);
    let s = setup(&env, 3, 3);

    s.client
        .resolve_dispute(&s.resolver(0), &s.id, &ResolutionType::Release);
    s.client
        .resolve_dispute(&s.resolver(1), &s.id, &ResolutionType::Release);

    env.ledger()
        .set_timestamp(env.ledger().timestamp() + crate::DISPUTE_DEADLOCK_WINDOW + 1);
    s.client.resolve_deadlocked_dispute(&s.id);
    assert_eq!(
        s.client.get_escrow(&s.id).state,
        EscrowState::PendingFinalization
    );
    let first_dispute = s.client.get_dispute(&s.id).unwrap();

    // Second consecutive call fails on the state check and changes nothing.
    assert_eq!(
        s.client.try_resolve_deadlocked_dispute(&s.id),
        Err(Ok(ContractError::InvalidState))
    );
    assert_eq!(
        s.client.get_escrow(&s.id).state,
        EscrowState::PendingFinalization
    );
    assert_eq!(s.client.get_dispute(&s.id).unwrap(), first_dispute);
}
