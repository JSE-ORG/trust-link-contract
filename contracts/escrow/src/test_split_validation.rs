#![cfg(test)]
//! Boundary validation for `ResolutionType::Split(bps)` (#1423).
//!
//! `Split` must be a strict partial split: `bps` in `1..=9_999`. `0` and
//! `10_000` duplicate `Refund` and `Release`, so every resolve entry point
//! (`resolve_dispute`, `resolve_dispute_with_reason`, `vote`,
//! `vote_with_reason`) rejects them with `InvalidSplitBps` before recording
//! any vote or mutating state, and `finalize_dispute` re-validates the stored
//! resolution so a boundary code can never reach the payout math.

use crate::{
    ContractError, DisputeStatus, Escrow, EscrowClient, EscrowState, Payee, ResolutionType,
};
use soroban_sdk::{
    testutils::{Address as _, Ledger as _},
    token, Address, Bytes, BytesN, Env, IntoVal, String, Symbol, Vec,
};

const AMOUNT: i128 = 1_000;

struct Setup {
    env: Env,
    contract_id: Address,
    resolvers: Vec<Address>,
    admin: Address,
    seller: Address,
    buyer: Address,
    resolvers: Vec<Address>,
    token: Address,
    escrow_id: u64,
}

/// Creates, funds, and disputes an escrow. `resolver_count` resolvers are
/// configured with `threshold`; the dispute is left `Active`/`Disputed`.
fn setup_disputed(threshold: u32, resolver_count: u32) -> Setup {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_timestamp(1_700_000_000);

    let admin = Address::generate(&env);
    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let token_admin = Address::generate(&env);
    let fee_collector = Address::generate(&env);

    let token = env
        .register_stellar_asset_contract_v2(token_admin)
        .address();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    let mut resolvers = Vec::new(&env);
    for _ in 0..resolver_count {
        resolvers.push_back(Address::generate(&env));
    }

    let mut payees = Vec::new(&env);
    payees.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let escrow_id = if resolver_count == 1 {
        client.create_escrow(
            &payees.into_val(&env),
            &None::<Address>,
            &resolvers.get(0).unwrap(),
            &token,
            &AMOUNT,
            &0_u32,
            &0_u32,
            &3600_u64,
            &None::<String>,
        )
    } else {
        client.create_escrow_multi(
            &seller,
            &None::<Address>,
            &resolvers,
            &threshold,
            &token,
            &AMOUNT,
            &0_u32,
            &3600_u64,
        )
    };

    token::StellarAssetClient::new(&env, &token).mint(&buyer, &AMOUNT);
    client.fund_escrow(&escrow_id, &buyer);
    client.raise_dispute(
        &buyer,
        &escrow_id,
        &Symbol::new(&env, "OTHER"),
        &Bytes::from_slice(&env, b"desc"),
        &BytesN::from_array(&env, &[0xab; 32]),
    );

    Setup {
        env,
        contract_id,
        resolvers,
        admin,
        seller,
        buyer,
        resolvers,
        token,
        escrow_id,
    }
}

/// Single-resolver disputed escrow (threshold 1).
fn setup_single() -> Setup {
    setup_disputed(1, 1)
}

/// Three-resolver disputed escrow with a 2-of-3 threshold.
fn setup_multi() -> Setup {
    setup_disputed(2, 3)
}

const INVALID_BPS: [u32; 4] = [0, 10_000, 10_001, u32::MAX];
const VALID_BPS: [u32; 2] = [1, 9_999];

#[test]
fn invalid_split_bps_rejected_by_all_resolve_entry_points() {
    for bps in INVALID_BPS {
        // Single resolver covers resolve_dispute / resolve_dispute_with_reason.
        let setup = setup_single();
        let client = EscrowClient::new(&setup.env, &setup.contract_id);
        let resolver = setup.resolvers.get(0).unwrap();
        let memo = Bytes::from_slice(&setup.env, b"memo");
        let reason = Some(Symbol::new(&setup.env, "DAMAGED"));

        for res in [
            client.try_resolve_dispute(&resolver, &setup.escrow_id, &ResolutionType::Split(bps)),
            client.try_resolve_dispute_with_reason(
                &resolver,
                &setup.escrow_id,
                &ResolutionType::Split(bps),
                &reason,
                &memo,
            ),
            client.try_vote(&resolver, &setup.escrow_id, &ResolutionType::Split(bps)),
            client.try_vote_with_reason(
                &resolver,
                &setup.escrow_id,
                &ResolutionType::Split(bps),
                &reason,
                &memo,
            ),
        ] {
            assert_eq!(res, Err(Ok(ContractError::InvalidSplitBps)), "bps={bps}");
        }
        assert_eq!(
            client.get_escrow(&setup.escrow_id).state,
            EscrowState::Disputed,
            "bps={bps} must not mutate state"
        );
        assert_eq!(client.get_resolver_votes(&setup.escrow_id).len(), 0);
    }
}

#[test]
fn invalid_split_bps_rejected_by_multi_resolver_vote_paths() {
    for bps in INVALID_BPS {
        let setup = setup_multi();
        let client = EscrowClient::new(&setup.env, &setup.contract_id);
        let r0 = setup.resolvers.get(0).unwrap();
        let memo = Bytes::from_slice(&setup.env, b"memo");
        let reason = Some(Symbol::new(&setup.env, "DAMAGED"));

        for res in [
            client.try_vote(&r0, &setup.escrow_id, &ResolutionType::Split(bps)),
            client.try_vote_with_reason(
                &r0,
                &setup.escrow_id,
                &ResolutionType::Split(bps),
                &reason,
                &memo,
            ),
        ] {
            assert_eq!(res, Err(Ok(ContractError::InvalidSplitBps)), "bps={bps}");
        }
        assert_eq!(client.get_resolver_votes(&setup.escrow_id).len(), 0);
        assert_eq!(
            client.get_escrow(&setup.escrow_id).state,
            EscrowState::Disputed
        );
    }
}

#[test]
fn boundary_valid_split_bps_accepted() {
    for bps in VALID_BPS {
        let setup = setup_single();
        let client = EscrowClient::new(&setup.env, &setup.contract_id);
        let resolver = setup.resolvers.get(0).unwrap();

        client.resolve_dispute(&resolver, &setup.escrow_id, &ResolutionType::Split(bps));
        assert_eq!(
            client.get_escrow(&setup.escrow_id).state,
            EscrowState::PendingFinalization,
            "bps={bps}"
        );
        assert_eq!(
            client
                .get_dispute(&setup.escrow_id)
                .unwrap()
                .get_resolution(),
            Some(ResolutionType::Split(bps)),
            "bps={bps}"
        );
    }
}

#[test]
fn boundary_valid_split_bps_reach_quorum_in_multi_resolver() {
    for bps in VALID_BPS {
        let setup = setup_multi();
        let client = EscrowClient::new(&setup.env, &setup.contract_id);
        let r0 = setup.resolvers.get(0).unwrap();
        let r1 = setup.resolvers.get(1).unwrap();

        client.vote_with_reason(
            &r0,
            &setup.escrow_id,
            &ResolutionType::Split(bps),
            &Some(Symbol::new(&setup.env, "DAMAGED")),
            &Bytes::from_slice(&setup.env, b"first"),
        );
        assert_eq!(
            client.get_escrow(&setup.escrow_id).state,
            EscrowState::Disputed
        );

        // r1's vote completes the 2-of-3 quorum, so *its* rationale is the
        // one persisted on `DisputeData`.
        client.vote_with_reason(
            &r1,
            &setup.escrow_id,
            &ResolutionType::Split(bps),
            &Some(Symbol::new(&setup.env, "MUTUAL")),
            &Bytes::from_slice(&setup.env, b"deciding memo"),
        );
        assert_eq!(
            client.get_escrow(&setup.escrow_id).state,
            EscrowState::PendingFinalization,
            "bps={bps}"
        );
        let dispute = client.get_dispute(&setup.escrow_id).unwrap();
        assert_eq!(dispute.get_resolution(), Some(ResolutionType::Split(bps)));
        assert_eq!(
            dispute.resolution_reason,
            Some(Symbol::new(&setup.env, "MUTUAL"))
        );
        assert_eq!(
            dispute.resolution_memo,
            Bytes::from_slice(&setup.env, b"deciding memo")
        );
    }
}

/// A `Split` resolution stored under a boundary code (`Split(0)` → code 3 or
/// `Split(10_000)` → code 10_003, decodable for storage compatibility) must be
/// rejected by `finalize_dispute` rather than reaching `split_net`.
#[test]
fn finalize_dispute_rejects_stored_boundary_split_codes() {
    for code in [3_u32, 10_003] {
        let setup = setup_single();
        let client = EscrowClient::new(&setup.env, &setup.contract_id);
        let resolver = setup.resolvers.get(0).unwrap();

        client.resolve_dispute(&resolver, &setup.escrow_id, &ResolutionType::Release);
        assert_eq!(
            client.get_escrow(&setup.escrow_id).state,
            EscrowState::PendingFinalization
        );

        // Rewrite the stored resolution code to the boundary split, as a
        // pre-upgrade deployment or direct storage write could leave behind.
        let mut dispute = client.get_dispute(&setup.escrow_id).unwrap();
        dispute.resolution = code;
        dispute.status = DisputeStatus::Active;
        setup.env.as_contract(&setup.contract_id, || {
            crate::internal::save_dispute(&setup.env, setup.escrow_id, &dispute);
        });

        // Move past the appeal window so only validation can reject the call.
        let resolved_at = dispute.resolved_at;
        setup
            .env
            .ledger()
            .set_timestamp(resolved_at + crate::APPEAL_WINDOW + 1);

        assert_eq!(
            client.try_finalize_dispute(&resolver, &setup.escrow_id),
            Err(Ok(ContractError::InvalidSplitBps)),
            "code={code}"
        );
        assert_eq!(
            client.get_escrow(&setup.escrow_id).state,
            EscrowState::PendingFinalization
        );
    }
}

/// `ResolutionType::validate` itself: the strict `1..=9_999` range.
#[test]
fn resolution_type_validate_boundaries() {
    for bps in INVALID_BPS {
        assert_eq!(
            ResolutionType::Split(bps).validate(),
            Err(ContractError::InvalidSplitBps),
            "bps={bps}"
        );
    }
    for bps in VALID_BPS {
        assert_eq!(ResolutionType::Split(bps).validate(), Ok(()), "bps={bps}");
    }
    assert_eq!(ResolutionType::Release.validate(), Ok(()));
    assert_eq!(ResolutionType::Refund.validate(), Ok(()));
}
