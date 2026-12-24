#![cfg(test)]
//! Comprehensive coverage for `appeal_dispute` (#672).
//!
//! `test_finalize_dispute_appeal_boundary.rs` only pins the appeal-window
//! boundary ticks consumed by `finalize_dispute`. This module covers the
//! edge cases of `appeal_dispute` itself: exhausting `MAX_APPEALS`, calls by
//! a non-participant, calls after finalization has completed, and calls on
//! an escrow that was never disputed.

use crate::{
    ContractError, DisputeStatus, Escrow, EscrowClient, EscrowState, Payee, ResolutionType,
};
use soroban_sdk::{
    testutils::{Address as _, Ledger as _},
    token, Address, BytesN, Env, IntoVal, String, Symbol, Vec,
};

const AMOUNT: i128 = 1_000;

struct Setup {
    env: Env,
    admin: Address,
    fee_collector: Address,
    token: Address,
    contract_id: Address,
    buyer: Address,
    seller: Address,
    resolver: Address,
    escrow_id: u64,
}

/// Creates and funds a single-resolver escrow, ready for `raise_dispute`.
fn setup_funded_escrow() -> Setup {
    setup_funded_escrow_with_fees(50, 0)
}

/// Sets the arbitration fee before funding snapshots it, and sets the resolver fee at creation.
fn setup_funded_escrow_with_fees(arbitration_fee_bps: u32, resolver_fee_bps: u32) -> Setup {
    let env = Env::default();
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);
    let fee_collector = Address::generate(&env);

    let token_admin = Address::generate(&env);
    let sac = env.register_stellar_asset_contract_v2(token_admin);
    let token_address = sac.address();

    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &arbitration_fee_bps);

    let mut payees = Vec::new(&env);
    payees.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_val = payees.into_val(&env);
    let escrow_id = client.create_escrow(
        &payees_val,
        &None::<Address>,
        &resolver,
        &token_address,
        &AMOUNT,
        &0_u32,
        &resolver_fee_bps,
        &3600_u64,
        &None::<String>,
    );

    let token_admin_client = token::StellarAssetClient::new(&env, &token_address);
    token_admin_client.mint(&buyer, &AMOUNT);
    client.fund_escrow(&escrow_id, &buyer);

    Setup {
        env,
        admin,
        fee_collector,
        token: token_address,
        contract_id,
        buyer,
        seller,
        resolver,
        escrow_id,
    }
}

/// Raises a dispute and resolves it (single resolver ⇒ threshold 1 ⇒
/// resolves immediately), leaving the escrow in `PendingFinalization`.
fn raise_and_resolve(setup: &Setup) {
    let client = EscrowClient::new(&setup.env, &setup.contract_id);
    let reason = Symbol::new(&setup.env, "ITEM_NOT_RECEIVED");
    let description = soroban_sdk::Bytes::from_slice(&setup.env, b"Item never arrived");
    let evidence = BytesN::from_array(&setup.env, &[0xab; 32]);
    client.raise_dispute(
        &setup.buyer,
        &setup.escrow_id,
        &reason,
        &description,
        &evidence,
    );
    client.resolve_dispute(&setup.resolver, &setup.escrow_id, &ResolutionType::Release);
    assert_eq!(
        client.get_escrow(&setup.escrow_id).state,
        EscrowState::PendingFinalization,
    );
}

#[test]
fn appeal_fails_once_max_appeals_reached() {
    let setup = setup_funded_escrow();
    let client = EscrowClient::new(&setup.env, &setup.contract_id);

    raise_and_resolve(&setup);

    // Exhaust all MAX_APPEALS appeal/resolve cycles.
    for expected_count in 1..=crate::MAX_APPEALS {
        client.appeal_dispute(&setup.buyer, &setup.escrow_id);
        assert_eq!(
            client
                .get_dispute(&setup.escrow_id)
                .expect("dispute exists")
                .appeal_count,
            expected_count
        );
        assert_eq!(
            client.get_escrow(&setup.escrow_id).state,
            EscrowState::Disputed,
        );
        client.resolve_dispute(&setup.resolver, &setup.escrow_id, &ResolutionType::Release);
        assert_eq!(
            client.get_escrow(&setup.escrow_id).state,
            EscrowState::PendingFinalization,
        );
    }

    // One more appeal attempt must be rejected — the cap has been reached.
    let res = client.try_appeal_dispute(&setup.buyer, &setup.escrow_id);
    assert_eq!(res, Err(Ok(ContractError::MaxAppealsReached)));

    // State is unaffected by the rejected appeal.
    assert_eq!(
        client.get_escrow(&setup.escrow_id).state,
        EscrowState::PendingFinalization,
    );
    assert_eq!(
        client
            .get_dispute(&setup.escrow_id)
            .expect("dispute exists")
            .appeal_count,
        crate::MAX_APPEALS,
    );
}

#[test]
fn appeal_fails_for_non_participant() {
    let setup = setup_funded_escrow();
    let client = EscrowClient::new(&setup.env, &setup.contract_id);

    raise_and_resolve(&setup);

    let stranger = Address::generate(&setup.env);
    let res = client.try_appeal_dispute(&stranger, &setup.escrow_id);
    assert_eq!(res, Err(Ok(ContractError::NotAuthorized)));

    // Nothing changed — still awaiting finalization, no appeal recorded.
    assert_eq!(
        client.get_escrow(&setup.escrow_id).state,
        EscrowState::PendingFinalization,
    );
    assert_eq!(
        client
            .get_dispute(&setup.escrow_id)
            .expect("dispute exists")
            .appeal_count,
        0,
    );
}

#[test]
fn appeal_fails_after_finalization_completed() {
    let setup = setup_funded_escrow();
    let client = EscrowClient::new(&setup.env, &setup.contract_id);

    raise_and_resolve(&setup);

    let resolved_at = client
        .get_dispute(&setup.escrow_id)
        .expect("dispute exists")
        .resolved_at;
    let appeal_deadline = resolved_at + crate::APPEAL_WINDOW;

    // Let the appeal window elapse, then finalize.
    setup.env.ledger().set_timestamp(appeal_deadline);
    client.finalize_dispute(&setup.resolver, &setup.escrow_id);
    assert_eq!(
        client.get_escrow(&setup.escrow_id).state,
        EscrowState::Completed,
    );

    // Appeal is no longer possible once finalization has completed, and the
    // terminal state is reported precisely rather than as NotPendingFinalization.
    let res = client.try_appeal_dispute(&setup.buyer, &setup.escrow_id);
    assert_eq!(res, Err(Ok(ContractError::EscrowAlreadyCompleted)));
    assert_eq!(
        client.get_dispute(&setup.escrow_id).unwrap().status,
        DisputeStatus::Resolved,
    );
}

#[test]
fn appeal_fails_on_non_disputed_escrow() {
    let setup = setup_funded_escrow();
    let client = EscrowClient::new(&setup.env, &setup.contract_id);

    // Escrow is `Funded` — no dispute has ever been raised.
    assert_eq!(
        client.get_escrow(&setup.escrow_id).state,
        EscrowState::Funded,
    );

    let res = client.try_appeal_dispute(&setup.buyer, &setup.escrow_id);
    assert_eq!(res, Err(Ok(ContractError::NotPendingFinalization)));
}

#[test]
fn appeal_fails_after_appeal_window_expires() {
    let setup = setup_funded_escrow();
    let client = EscrowClient::new(&setup.env, &setup.contract_id);

    raise_and_resolve(&setup);

    let resolved_at = client
        .get_dispute(&setup.escrow_id)
        .expect("dispute exists")
        .resolved_at;
    let appeal_deadline = resolved_at + crate::APPEAL_WINDOW;

    // Exactly at the deadline the appeal window is considered closed
    // (`now >= appeal_deadline`), mirroring `finalize_dispute`'s
    // complementary `now < appeal_deadline` boundary. Issue #1415: the error
    // is `AppealWindowClosed` (85), not `DisputeWindowStillOpen` (24).
    setup.env.ledger().set_timestamp(appeal_deadline);

    let res = client.try_appeal_dispute(&setup.buyer, &setup.escrow_id);
    assert_eq!(res, Err(Ok(ContractError::AppealWindowClosed)));
    assert_eq!(
        client.get_escrow(&setup.escrow_id).state,
        EscrowState::PendingFinalization,
    );

    // One second past the deadline the same dedicated error is returned.
    setup.env.ledger().set_timestamp(appeal_deadline + 1);
    let res = client.try_appeal_dispute(&setup.buyer, &setup.escrow_id);
    assert_eq!(res, Err(Ok(ContractError::AppealWindowClosed)));
    assert_eq!(
        client.get_escrow(&setup.escrow_id).state,
        EscrowState::PendingFinalization,
    );
}

#[test]
fn appeal_succeeds_by_seller_and_reopens_dispute() {
    let setup = setup_funded_escrow();
    let client = EscrowClient::new(&setup.env, &setup.contract_id);

    raise_and_resolve(&setup);

    // The seller (not just the buyer) is a valid appellant.
    client.appeal_dispute(&setup.seller, &setup.escrow_id);

    assert_eq!(
        client.get_escrow(&setup.escrow_id).state,
        EscrowState::Disputed,
    );
    let dispute = client
        .get_dispute(&setup.escrow_id)
        .expect("dispute exists");
    assert_eq!(dispute.appeal_count, 1);
    assert_eq!(dispute.status, DisputeStatus::Active);
    assert_eq!(dispute.resolution, 0);
}

// ── Issue #1205: appeal fee escalation ──────────────────────────────────────

/// The original funded principal for the pending dispute: the (provisionally
/// reduced) escrow amount plus the recorded arbitration and resolver fees.
fn fee_basis(setup: &Setup) -> i128 {
    let client = EscrowClient::new(&setup.env, &setup.contract_id);
    let dispute = client.get_dispute(&setup.escrow_id).unwrap();
    client.get_escrow(&setup.escrow_id).amount + dispute.arbitration_fee + dispute.resolver_fee
}

/// Event helper: true if a `DisputeAppealed` event with the given fee/round
/// was emitted by the most recent invocation.
fn appealed_event_matches(setup: &Setup, fee: i128, round: u32) -> bool {
    use soroban_sdk::{testutils::Events as _, TryFromVal, Val};
    let expected_topic = Symbol::new(&setup.env, "Dispute");
    setup
        .env
        .events()
        .all()
        .filter_by_contract(&setup.contract_id)
        .events()
        .iter()
        .any(|event| match &event.body {
            soroban_sdk::xdr::ContractEventBody::V0(v0) => {
                let Some(topic) = v0.topics.iter().next() else {
                    return false;
                };
                if Symbol::try_from_val(&setup.env, topic).ok() != Some(expected_topic.clone()) {
                    return false;
                }
                let Ok(data) = Val::try_from_val(&setup.env, &v0.data) else {
                    return false;
                };
                crate::events::DisputeAppealed::try_from_val(&setup.env, &data)
                    .map(|ev| ev.appeal_fee_charged == fee && ev.appeal_round == round)
                    .unwrap_or(false)
            }
        })
}

#[test]
fn appeal_fee_escalates_linearly_per_round() {
    let setup = setup_funded_escrow();
    let client = EscrowClient::new(&setup.env, &setup.contract_id);
    let token_client = token::Client::new(&setup.env, &setup.token);
    token::StellarAssetClient::new(&setup.env, &setup.token).mint(&setup.buyer, &10_000);

    const BASE_BPS: u32 = 100;
    client.set_appeal_fee(&setup.admin, &BASE_BPS);

    raise_and_resolve(&setup);

    let mut previous_fee = 0_i128;
    for round in 1..=crate::MAX_APPEALS {
        let amount = fee_basis(&setup);
        let expected = crate::helpers::payout::calculate_fee(amount, BASE_BPS * round).unwrap();
        let collector_before = token_client.balance(&setup.fee_collector);
        let buyer_before = token_client.balance(&setup.buyer);

        client.appeal_dispute(&setup.buyer, &setup.escrow_id);
        // Must run before any further contract call, which resets the buffer.
        assert!(appealed_event_matches(&setup, expected, round));

        let charged = token_client.balance(&setup.fee_collector) - collector_before;
        assert_eq!(charged, expected, "round {round} fee");
        assert_eq!(buyer_before - token_client.balance(&setup.buyer), expected);
        assert!(charged > previous_fee, "fee must ascend each round");
        previous_fee = charged;

        client.resolve_dispute(&setup.resolver, &setup.escrow_id, &ResolutionType::Release);
    }
}

#[test]
fn appeal_fails_when_balance_covers_only_the_base_fee() {
    let setup = setup_funded_escrow();
    let client = EscrowClient::new(&setup.env, &setup.contract_id);
    let token_client = token::Client::new(&setup.env, &setup.token);

    const BASE_BPS: u32 = 500;
    client.set_appeal_fee(&setup.admin, &BASE_BPS);
    raise_and_resolve(&setup);

    let amount = fee_basis(&setup);
    let round1 = crate::helpers::payout::calculate_fee(amount, BASE_BPS).unwrap();
    let round2 = crate::helpers::payout::calculate_fee(amount, BASE_BPS * 2).unwrap();
    assert!(round2 > round1);

    // Enough for round 1 (and one stroop short of round 2 afterwards).
    token::StellarAssetClient::new(&setup.env, &setup.token)
        .mint(&setup.buyer, &(round1 + round2 - 1));
    assert_eq!(token_client.balance(&setup.buyer), round1 + round2 - 1);

    client.appeal_dispute(&setup.buyer, &setup.escrow_id);
    client.resolve_dispute(&setup.resolver, &setup.escrow_id, &ResolutionType::Release);

    // Round 2 charges 2x, which the remaining balance cannot cover.
    assert_eq!(token_client.balance(&setup.buyer), round2 - 1);
    let res = client.try_appeal_dispute(&setup.buyer, &setup.escrow_id);
    assert!(res.is_err());
    assert_eq!(
        client.get_escrow(&setup.escrow_id).state,
        EscrowState::PendingFinalization
    );
}

// ── Issue #1202: appeal fee basis reconstruction ────────────────────────────

/// Returns the `fee_basis` of the `DisputeAppealed` event emitted by the most
/// recent invocation, if any.
fn appealed_event_fee_basis(setup: &Setup) -> Option<i128> {
    use soroban_sdk::{testutils::Events as _, TryFromVal, Val};
    let expected_topic = Symbol::new(&setup.env, "Dispute");
    setup
        .env
        .events()
        .all()
        .filter_by_contract(&setup.contract_id)
        .events()
        .iter()
        .find_map(|event| match &event.body {
            soroban_sdk::xdr::ContractEventBody::V0(v0) => {
                let topic = v0.topics.iter().next()?;
                if Symbol::try_from_val(&setup.env, topic).ok() != Some(expected_topic.clone()) {
                    return None;
                }
                let data = Val::try_from_val(&setup.env, &v0.data).ok()?;
                crate::events::DisputeAppealed::try_from_val(&setup.env, &data)
                    .ok()
                    .map(|ev| ev.fee_basis)
            }
        })
}

/// With non-zero arbitration and resolver fees the escrow amount is
/// provisionally reduced at resolution time, but the appeal fee must still be
/// charged on the initial principal.
#[test]
fn appeal_fee_is_charged_on_reconstructed_principal() {
    let setup = setup_funded_escrow_with_fees(500, 200); // 5% arbitration, 2% resolver
    let client = EscrowClient::new(&setup.env, &setup.contract_id);
    let token_client = token::Client::new(&setup.env, &setup.token);
    token::StellarAssetClient::new(&setup.env, &setup.token).mint(&setup.buyer, &1_000);

    client.set_appeal_fee(&setup.admin, &500_u32); // 5%
    raise_and_resolve(&setup);

    // 1_000 principal - 50 arbitration - 20 resolver = 930 remaining.
    assert_eq!(client.get_escrow(&setup.escrow_id).amount, 930);
    let dispute = client.get_dispute(&setup.escrow_id).unwrap();
    assert_eq!(dispute.arbitration_fee, 50);
    assert_eq!(dispute.resolver_fee, 20);

    let collector_before = token_client.balance(&setup.fee_collector);
    client.appeal_dispute(&setup.buyer, &setup.escrow_id);
    // Must run before any further contract call, which resets the buffer.
    assert_eq!(appealed_event_fee_basis(&setup), Some(1_000));

    // 5% of the initial 1_000 principal = 50 (not 5% of 930 = 46).
    assert_eq!(
        token_client.balance(&setup.fee_collector) - collector_before,
        50
    );
    assert_eq!(token_client.balance(&setup.buyer), 1_000 - 50);
    // The provisional deductions are dropped; the full principal is custodied.
    assert_eq!(client.get_escrow(&setup.escrow_id).amount, 1_000);
}

/// A disabled appeal fee (`appeal_fee_bps == 0`) skips the transfer.
#[test]
fn appeal_fee_disabled_skips_fee_transfer() {
    let setup = setup_funded_escrow_with_fees(50, 200);
    let client = EscrowClient::new(&setup.env, &setup.contract_id);
    let token_client = token::Client::new(&setup.env, &setup.token);

    client.set_appeal_fee(&setup.admin, &0_u32);
    raise_and_resolve(&setup);

    let collector_before = token_client.balance(&setup.fee_collector);
    client.appeal_dispute(&setup.buyer, &setup.escrow_id);
    assert!(appealed_event_matches(&setup, 0, 1));

    assert_eq!(token_client.balance(&setup.fee_collector), collector_before);
    assert_eq!(
        client.get_escrow(&setup.escrow_id).state,
        EscrowState::Disputed
    );
}

/// `execute_resolution_transition` performs no token transfer: the contract
/// balance is constant from resolution through appeal until finalization, and
/// the resolver fee goes to the resolver of the final round.
#[test]
fn resolve_appeal_reresolve_with_new_resolver_defers_and_pays_final_resolver() {
    let setup = setup_funded_escrow_with_fees(500, 200);
    let client = EscrowClient::new(&setup.env, &setup.contract_id);
    let token_client = token::Client::new(&setup.env, &setup.token);

    client.set_appeal_fee(&setup.admin, &0_u32);
    assert_eq!(token_client.balance(&setup.contract_id), AMOUNT);

    raise_and_resolve(&setup);
    // Resolution into PendingFinalization moves no tokens.
    assert_eq!(token_client.balance(&setup.contract_id), AMOUNT);
    assert_eq!(token_client.balance(&setup.fee_collector), 0);
    assert_eq!(token_client.balance(&setup.resolver), 0);
    let dispute = client.get_dispute(&setup.escrow_id).unwrap();
    assert!(!dispute.fees_charged);
    assert_eq!(dispute.resolved_by, Some(setup.resolver.clone()));

    // Appeal clears the provisional allocations without moving tokens.
    client.appeal_dispute(&setup.buyer, &setup.escrow_id);
    assert_eq!(token_client.balance(&setup.contract_id), AMOUNT);
    let dispute = client.get_dispute(&setup.escrow_id).unwrap();
    assert_eq!(dispute.arbitration_fee, 0);
    assert_eq!(dispute.resolver_fee, 0);
    assert_eq!(dispute.resolved_by, None);
    assert_eq!(dispute.compensated_resolvers.len(), 0);
    assert_eq!(client.get_escrow(&setup.escrow_id).amount, AMOUNT);

    // Re-resolve with a different resolver. Mid-dispute `rotate_resolver` is
    // forbidden (issue #1411), so the admin uses `sanction_resolver` — the
    // dedicated emergency replacement path.
    let new_resolver = Address::generate(&setup.env);
    client.add_approved_resolver(&setup.admin, &new_resolver);
    client.sanction_resolver(&setup.admin, &setup.escrow_id, &new_resolver);
    client.resolve_dispute(&new_resolver, &setup.escrow_id, &ResolutionType::Release);
    assert_eq!(token_client.balance(&setup.contract_id), AMOUNT);
    let dispute = client.get_dispute(&setup.escrow_id).unwrap();
    assert_eq!(dispute.resolved_by, Some(new_resolver.clone()));
    assert_eq!(dispute.arbitration_fee, 50);
    assert_eq!(dispute.resolver_fee, 20);

    setup
        .env
        .ledger()
        .set_timestamp(setup.env.ledger().timestamp() + 86_401);
    client.finalize_dispute(&new_resolver, &setup.escrow_id);

    // Arbitration fee, resolver fee and the net payout (this escrow has no
    // protocol fee) are all settled together at finalization.
    assert_eq!(token_client.balance(&new_resolver), 20);
    assert_eq!(token_client.balance(&setup.resolver), 0);
    assert_eq!(token_client.balance(&setup.fee_collector), 50);
    assert_eq!(token_client.balance(&setup.seller), 1_000 - 50 - 20);
    assert_eq!(token_client.balance(&setup.contract_id), 0);
    assert!(client.get_dispute(&setup.escrow_id).unwrap().fees_charged);
}

// ── Dispute / appeal counter invariants ─────────────────────────────────────

#[test]
fn stats_total_disputed_stays_unique_while_total_appeals_increments() {
    let setup = setup_funded_escrow();
    let client = EscrowClient::new(&setup.env, &setup.contract_id);

    // Before any dispute.
    let stats = client.get_stats();
    assert_eq!(stats.total_disputed, 0);
    assert_eq!(stats.total_appeals, 0);

    // Raise + resolve: one unique disputed escrow, no appeals yet.
    raise_and_resolve(&setup);
    let stats = client.get_stats();
    assert_eq!(stats.total_disputed, 1);
    assert_eq!(stats.total_appeals, 0);

    // Appeal 1 (buyer): the escrow re-enters Disputed, but is not a new
    // disputed escrow.
    client.appeal_dispute(&setup.buyer, &setup.escrow_id);
    let stats = client.get_stats();
    assert_eq!(stats.total_disputed, 1, "appeal must not inflate disputed");
    assert_eq!(stats.total_appeals, 1);

    // Appeal 2 (seller) after re-resolving.
    client.resolve_dispute(&setup.resolver, &setup.escrow_id, &ResolutionType::Release);
    client.appeal_dispute(&setup.seller, &setup.escrow_id);
    let stats = client.get_stats();
    assert_eq!(stats.total_disputed, 1);
    assert_eq!(stats.total_appeals, 2);

    // Appeal 3.
    client.resolve_dispute(&setup.resolver, &setup.escrow_id, &ResolutionType::Refund);
    client.appeal_dispute(&setup.buyer, &setup.escrow_id);
    let stats = client.get_stats();
    assert_eq!(stats.total_disputed, 1);
    assert_eq!(stats.total_appeals, 3);
    assert_eq!(
        client
            .get_dispute(&setup.escrow_id)
            .expect("dispute exists")
            .appeal_count,
        3,
        "per-escrow appeal_count agrees with the global counter"
    );
}

#[test]
fn stats_rejected_appeal_does_not_increment_total_appeals() {
    let setup = setup_funded_escrow();
    let client = EscrowClient::new(&setup.env, &setup.contract_id);

    raise_and_resolve(&setup);

    // A non-participant's appeal is rejected and must leave the counter alone.
    let stranger = Address::generate(&setup.env);
    assert_eq!(
        client.try_appeal_dispute(&stranger, &setup.escrow_id),
        Err(Ok(ContractError::NotAuthorized))
    );
    let stats = client.get_stats();
    assert_eq!(stats.total_disputed, 1);
    assert_eq!(stats.total_appeals, 0);
}

// ── Issue #1420: appeal fee basis consistency + preview query ────────────────

/// Multi-round appeal: the escrowed principal is never touched by appeal fees
/// (they are pulled from the appellant's own balance to the fee collector),
/// `escrow.amount` is restored to the exact funded amount each round, and the
/// read-only `calculate_appeal_fee` preview matches what is actually charged.
#[test]
fn multi_round_appeals_charge_caller_only_and_preview_matches() {
    let setup = setup_funded_escrow_with_fees(500, 200); // 5% arbitration, 2% resolver
    let client = EscrowClient::new(&setup.env, &setup.contract_id);
    let token_client = token::Client::new(&setup.env, &setup.token);
    token::StellarAssetClient::new(&setup.env, &setup.token).mint(&setup.buyer, &100_000);

    const BASE_BPS: u32 = 100; // 1%
    client.set_appeal_fee(&setup.admin, &BASE_BPS);
    raise_and_resolve(&setup);

    // Funded principal is 1_000; escrow.amount is provisionally reduced to 930.
    assert_eq!(client.get_escrow(&setup.escrow_id).amount, 930);

    let mut buyer_fees_paid = 0_i128;
    let mut collector_fees = 0_i128;
    for round in 1..=2_u32 {
        // Preview before signing must equal the enforced charge.
        let preview = client.calculate_appeal_fee(&setup.escrow_id);
        let expected_bps = (BASE_BPS * round).min(crate::BASIS_POINTS);
        let expected = crate::helpers::payout::calculate_fee(1_000, expected_bps).unwrap();
        assert_eq!(preview, expected, "round {round} preview");

        let collector_before = token_client.balance(&setup.fee_collector);
        let buyer_before = token_client.balance(&setup.buyer);
        let contract_before = token_client.balance(&setup.contract_id);

        client.appeal_dispute(&setup.buyer, &setup.escrow_id);

        let charged = token_client.balance(&setup.fee_collector) - collector_before;
        assert_eq!(charged, expected, "round {round} charged fee");
        assert_eq!(buyer_before - token_client.balance(&setup.buyer), charged);
        // The contract's custodied balance is unchanged by the appeal: the
        // fee comes out of the appellant's pocket, never the escrow.
        assert_eq!(token_client.balance(&setup.contract_id), contract_before);
        // escrow.amount is restored to the exact funded principal each round.
        assert_eq!(client.get_escrow(&setup.escrow_id).amount, 1_000);

        buyer_fees_paid += charged;
        collector_fees += charged;

        client.resolve_dispute(&setup.resolver, &setup.escrow_id, &ResolutionType::Release);
        // After re-resolution the provisional fees reduce escrow.amount again.
        assert_eq!(client.get_escrow(&setup.escrow_id).amount, 930);
    }

    assert_eq!(collector_fees, buyer_fees_paid);
    // Round fees escalate: round 2 charged exactly double round 1.
    let round1 = crate::helpers::payout::calculate_fee(1_000, BASE_BPS).unwrap();
    let round2 = crate::helpers::payout::calculate_fee(1_000, BASE_BPS * 2).unwrap();
    assert_eq!(buyer_fees_paid, round1 + round2);
}

/// `calculate_appeal_fee` is a pure preview: it works for anyone, returns 0
/// when the fee is disabled, and errors once appeals are exhausted.
#[test]
fn calculate_appeal_fee_preview_edges() {
    let setup = setup_funded_escrow();
    let client = EscrowClient::new(&setup.env, &setup.contract_id);

    // No dispute yet -> DisputeNotFound.
    assert_eq!(
        client.try_calculate_appeal_fee(&setup.escrow_id),
        Err(Ok(ContractError::DisputeNotFound))
    );

    client.set_appeal_fee(&setup.admin, &200_u32);
    raise_and_resolve(&setup);

    // Fee disabled path is covered by setup_funded_escrow default (0 bps);
    // with 200 bps on a 1_000 principal the round-1 fee is 20.
    assert_eq!(client.calculate_appeal_fee(&setup.escrow_id), 20);

    // Unknown escrow -> EscrowNotFound.
    assert_eq!(
        client.try_calculate_appeal_fee(&999_999),
        Err(Ok(ContractError::EscrowNotFound))
    );
}

/// With the appeal fee disabled the preview returns 0.
#[test]
fn calculate_appeal_fee_returns_zero_when_disabled() {
    let setup = setup_funded_escrow();
    let client = EscrowClient::new(&setup.env, &setup.contract_id);

    raise_and_resolve(&setup);
    assert_eq!(client.calculate_appeal_fee(&setup.escrow_id), 0);
}
