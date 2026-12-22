#![cfg(test)]
//! Dedicated coverage for the standalone `vote()` entry point (#569).
//!
//! `vote()` is the multi-resolver M-of-N voting path, distinct from the
//! single-resolver `resolve_dispute`. These tests drive it directly:
//! - threshold met (vote resolves the dispute)
//! - threshold not met (vote recorded, no resolution yet)
//! - duplicate vote from the same resolver (does not double-count)
//! - unauthorized caller (rejected)
//! - voting on a non-disputed escrow (rejected)
//! - a resolver changing their vote to flip the outcome
//!
//! Note on "duplicate vote": `vote()` is documented as "cast or change a
//! vote", so a repeat call from the same resolver *updates* that resolver's
//! single vote in place rather than returning an error. The meaningful
//! guarantee — that one resolver cannot reach an M-of-N threshold on their
//! own — is what `duplicate_vote_does_not_double_count` pins down.

use crate::{ContractError, Escrow, EscrowClient, EscrowState, ResolutionType};
use soroban_sdk::{testutils::Address as _, token, Address, BytesN, Env, Symbol, Vec};

const AMOUNT: i128 = 1_000;

/// Builds a funded, three-resolver escrow with the given voting `threshold`.
/// Returns the env, contract address, the three resolver addresses, and the
/// escrow id. The escrow is left in `Funded` (not yet disputed).
fn setup_funded_multi(threshold: u32) -> (Env, Address, Address, [Address; 3], u64) {
    let env = Env::default();
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let r0 = Address::generate(&env);
    let r1 = Address::generate(&env);
    let r2 = Address::generate(&env);
    let fee_collector = Address::generate(&env);

    let token_admin = Address::generate(&env);
    let sac = env.register_stellar_asset_contract_v2(token_admin);
    let token_address = sac.address();

    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &50_u32);

    let mut resolvers = Vec::new(&env);
    resolvers.push_back(r0.clone());
    resolvers.push_back(r1.clone());
    resolvers.push_back(r2.clone());

    let escrow_id = client.create_escrow_multi(
        &seller,
        &None::<Address>,
        &resolvers,
        &threshold,
        &token_address,
        &AMOUNT,
        &0_u32,
        &3600_u64,
    );

    let token_admin_client = token::StellarAssetClient::new(&env, &token_address);
    token_admin_client.mint(&buyer, &AMOUNT);
    client.fund_escrow(&escrow_id, &buyer);

    (env, contract_id, buyer, [r0, r1, r2], escrow_id)
}

/// As `setup_funded_multi`, but also raises a dispute so the escrow is in
/// `Disputed` and ready for `vote()`.
fn setup_disputed_multi(threshold: u32) -> (Env, Address, Address, [Address; 3], u64) {
    let (env, contract_id, buyer, resolvers, escrow_id) = setup_funded_multi(threshold);
    let client = EscrowClient::new(&env, &contract_id);

    let reason = Symbol::new(&env, "ITEM_NOT_RECEIVED");
    let description = soroban_sdk::Bytes::from_slice(&env, b"Item never arrived");
    let evidence = BytesN::from_array(&env, &[0xab; 32]);
    client.raise_dispute(&buyer, &escrow_id, &reason, &description, &evidence);

    (env, contract_id, buyer, resolvers, escrow_id)
}

fn state_of(env: &Env, contract_id: &Address, escrow_id: u64) -> EscrowState {
    let client = EscrowClient::new(env, contract_id);
    client.get_escrow(&escrow_id).state
}

#[test]
fn vote_reaching_threshold_resolves_dispute() {
    let (env, contract_id, _buyer, r, escrow_id) = setup_disputed_multi(2);
    let client = EscrowClient::new(&env, &contract_id);

    // First vote: threshold (2) not yet met, dispute stays open.
    client.vote(&r[0], &escrow_id, &ResolutionType::Release);
    assert_eq!(
        state_of(&env, &contract_id, escrow_id),
        EscrowState::Disputed
    );

    // Second matching vote reaches the threshold and transitions the escrow.
    client.vote(&r[1], &escrow_id, &ResolutionType::Release);
    assert_eq!(
        state_of(&env, &contract_id, escrow_id),
        EscrowState::PendingFinalization,
    );
}

#[test]
fn vote_below_threshold_records_without_resolving() {
    let (env, contract_id, _buyer, r, escrow_id) = setup_disputed_multi(2);
    let client = EscrowClient::new(&env, &contract_id);

    client.vote(&r[0], &escrow_id, &ResolutionType::Release);

    // The vote is recorded but the dispute is not resolved.
    assert_eq!(client.get_resolver_votes(&escrow_id).len(), 1);
    assert_eq!(
        state_of(&env, &contract_id, escrow_id),
        EscrowState::Disputed
    );
}

#[test]
fn duplicate_vote_does_not_double_count() {
    let (env, contract_id, _buyer, r, escrow_id) = setup_disputed_multi(2);
    let client = EscrowClient::new(&env, &contract_id);

    // Same resolver votes the same way twice. The second call updates the
    // resolver's single vote in place rather than adding a new one, so it
    // cannot on its own satisfy a 2-of-3 threshold.
    client.vote(&r[0], &escrow_id, &ResolutionType::Release);
    client.vote(&r[0], &escrow_id, &ResolutionType::Release);

    assert_eq!(client.get_resolver_votes(&escrow_id).len(), 1);
    assert_eq!(
        state_of(&env, &contract_id, escrow_id),
        EscrowState::Disputed
    );
}

#[test]
fn unauthorized_resolver_cannot_vote() {
    let (env, contract_id, _buyer, _r, escrow_id) = setup_disputed_multi(2);
    let client = EscrowClient::new(&env, &contract_id);

    let stranger = Address::generate(&env);
    let res = client.try_vote(&stranger, &escrow_id, &ResolutionType::Release);
    assert_eq!(res, Err(Ok(ContractError::NotAuthorized)));

    // No vote should have been recorded for the rejected caller.
    assert_eq!(client.get_resolver_votes(&escrow_id).len(), 0);
}

#[test]
fn vote_on_non_disputed_escrow_is_rejected() {
    // Funded but never disputed: vote() must refuse to touch it.
    let (env, contract_id, _buyer, r, escrow_id) = setup_funded_multi(2);
    let client = EscrowClient::new(&env, &contract_id);

    let res = client.try_vote(&r[0], &escrow_id, &ResolutionType::Release);
    assert_eq!(res, Err(Ok(ContractError::InvalidState)));
}

#[test]
fn resolver_can_change_vote_to_flip_outcome() {
    let (env, contract_id, _buyer, r, escrow_id) = setup_disputed_multi(2);
    let client = EscrowClient::new(&env, &contract_id);

    // Split decision: one Release, one Refund — neither reaches threshold 2.
    client.vote(&r[0], &escrow_id, &ResolutionType::Release);
    client.vote(&r[1], &escrow_id, &ResolutionType::Refund);
    assert_eq!(
        state_of(&env, &contract_id, escrow_id),
        EscrowState::Disputed
    );

    // r0 changes their vote to Refund, giving Refund the 2 votes it needs.
    client.vote(&r[0], &escrow_id, &ResolutionType::Refund);
    assert_eq!(
        state_of(&env, &contract_id, escrow_id),
        EscrowState::PendingFinalization,
    );

    // The recorded resolution reflects the flipped outcome.
    let dispute = client.get_dispute(&escrow_id).expect("dispute exists");
    assert_eq!(dispute.get_resolution(), Some(ResolutionType::Refund));
}

// ── vote_with_reason (#1421) ────────────────────────────────────────────────

#[test]
fn vote_with_reason_stores_rationale_on_quorum() {
    let (env, contract_id, _buyer, r, escrow_id) = setup_disputed_multi(2);
    let client = EscrowClient::new(&env, &contract_id);

    let reason = Some(Symbol::new(&env, "NON_DELIVERY"));
    let memo = soroban_sdk::Bytes::from_slice(&env, b"never shipped");

    // Below threshold: the vote is recorded but the rationale is not yet
    // persisted anywhere.
    client.vote_with_reason(&r[0], &escrow_id, &ResolutionType::Release, &reason, &memo);
    assert_eq!(
        state_of(&env, &contract_id, escrow_id),
        EscrowState::Disputed
    );
    let dispute = client.get_dispute(&escrow_id).expect("dispute exists");
    assert_eq!(dispute.resolution_reason, None);
    assert_eq!(dispute.resolution_memo.len(), 0);

    // The quorum-completing vote's rationale is what gets stored.
    let deciding_reason = Some(Symbol::new(&env, "MUTUAL"));
    let deciding_memo = soroban_sdk::Bytes::from_slice(&env, b"agreed split");
    client.vote_with_reason(
        &r[1],
        &escrow_id,
        &ResolutionType::Release,
        &deciding_reason,
        &deciding_memo,
    );
    assert_eq!(
        state_of(&env, &contract_id, escrow_id),
        EscrowState::PendingFinalization
    );
    let dispute = client.get_dispute(&escrow_id).expect("dispute exists");
    assert_eq!(dispute.resolution_reason, deciding_reason);
    assert_eq!(dispute.resolution_memo, deciding_memo);
}

#[test]
fn vote_with_reason_single_resolver_resolves_immediately() {
    let env = Env::default();
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);
    let fee_collector = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(Address::generate(&env))
        .address();

    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    let mut resolvers = Vec::new(&env);
    resolvers.push_back(resolver.clone());
    let escrow_id = client.create_escrow_multi(
        &seller,
        &None::<Address>,
        &resolvers,
        &1,
        &token,
        &AMOUNT,
        &0_u32,
        &3600_u64,
    );
    token::StellarAssetClient::new(&env, &token).mint(&buyer, &AMOUNT);
    client.fund_escrow(&escrow_id, &buyer);
    client.raise_dispute(
        &buyer,
        &escrow_id,
        &Symbol::new(&env, "OTHER"),
        &soroban_sdk::Bytes::from_slice(&env, b"desc"),
        &BytesN::from_array(&env, &[0xab; 32]),
    );

    client.vote_with_reason(
        &resolver,
        &escrow_id,
        &ResolutionType::Refund,
        &Some(Symbol::new(&env, "FRAUD")),
        &soroban_sdk::Bytes::from_slice(&env, b"counterfeit goods"),
    );
    assert_eq!(
        state_of(&env, &contract_id, escrow_id),
        EscrowState::PendingFinalization
    );
    let dispute = client.get_dispute(&escrow_id).expect("dispute exists");
    assert_eq!(dispute.get_resolution(), Some(ResolutionType::Refund));
    assert_eq!(dispute.resolution_reason, Some(Symbol::new(&env, "FRAUD")));
    assert_eq!(
        dispute.resolution_memo,
        soroban_sdk::Bytes::from_slice(&env, b"counterfeit goods")
    );
}

#[test]
fn vote_with_reason_rejects_oversized_memo_before_recording() {
    let (env, contract_id, _buyer, r, escrow_id) = setup_disputed_multi(2);
    let client = EscrowClient::new(&env, &contract_id);

    // MAX_DESCRIPTION_LEN is 256; one byte over must be rejected.
    let oversized = soroban_sdk::Bytes::from_slice(&env, &[b'x'; 257]);
    let res = client.try_vote_with_reason(
        &r[0],
        &escrow_id,
        &ResolutionType::Release,
        &Some(Symbol::new(&env, "DAMAGED")),
        &oversized,
    );
    assert_eq!(res, Err(Ok(ContractError::InputTooLong)));

    // The rejected call must not have recorded a vote or touched state.
    assert_eq!(client.get_resolver_votes(&escrow_id).len(), 0);
    assert_eq!(
        state_of(&env, &contract_id, escrow_id),
        EscrowState::Disputed
    );
}

#[test]
fn vote_with_reason_validates_split_bps() {
    let (env, contract_id, _buyer, r, escrow_id) = setup_disputed_multi(2);
    let client = EscrowClient::new(&env, &contract_id);

    let res = client.try_vote_with_reason(
        &r[0],
        &escrow_id,
        &ResolutionType::Split(0),
        &None::<Symbol>,
        &soroban_sdk::Bytes::new(&env),
    );
    assert_eq!(res, Err(Ok(ContractError::InvalidSplitBps)));
    assert_eq!(client.get_resolver_votes(&escrow_id).len(), 0);
}

// ── Pre-quorum rationale persistence (#1413) ────────────────────────────────

#[test]
fn pre_quorum_vote_rationale_is_persisted_on_the_vote() {
    let (env, contract_id, _buyer, r, escrow_id) = setup_disputed_multi(2);
    let client = EscrowClient::new(&env, &contract_id);

    let reason = Some(Symbol::new(&env, "NON_DELIVERY"));
    let memo = soroban_sdk::Bytes::from_slice(&env, b"tracking shows no scan");
    client.vote_with_reason(&r[0], &escrow_id, &ResolutionType::Release, &reason, &memo);

    // Below quorum the rationale lives on the recorded vote itself.
    let votes = client.get_resolver_votes(&escrow_id);
    assert_eq!(votes.len(), 1);
    let vote = votes.get(0).unwrap();
    assert_eq!(vote.resolver, r[0]);
    assert_eq!(vote.reason, reason);
    assert_eq!(vote.memo, Some(memo.clone()));
}

#[test]
fn quorum_falls_back_to_earliest_matching_vote_rationale() {
    let (env, contract_id, _buyer, r, escrow_id) = setup_disputed_multi(2);
    let client = EscrowClient::new(&env, &contract_id);

    // Voter 1 supplies the rationale but does not complete the quorum.
    let reason = Some(Symbol::new(&env, "DAMAGED"));
    let memo = soroban_sdk::Bytes::from_slice(&env, b"photos attached");
    client.vote_with_reason(&r[0], &escrow_id, &ResolutionType::Release, &reason, &memo);

    // Voter 2 completes the quorum with the plain `vote()` entry point —
    // no reason/memo of their own.
    client.vote(&r[1], &escrow_id, &ResolutionType::Release);
    assert_eq!(
        state_of(&env, &contract_id, escrow_id),
        EscrowState::PendingFinalization
    );

    // The persisted resolution carries voter 1's rationale.
    let dispute = client.get_dispute(&escrow_id).expect("dispute exists");
    assert_eq!(dispute.resolution_reason, reason);
    assert_eq!(dispute.resolution_memo, memo);

    // Every vote's rationale remains queryable after resolution.
    let votes = client.get_resolver_votes(&escrow_id);
    assert_eq!(votes.len(), 2);
    assert_eq!(votes.get(0).unwrap().reason, reason);
    assert_eq!(votes.get(1).unwrap().reason, None);
    assert_eq!(votes.get(1).unwrap().memo, None);
}

#[test]
fn quorum_completion_prefers_deciding_voters_own_rationale() {
    let (env, contract_id, _buyer, r, escrow_id) = setup_disputed_multi(2);
    let client = EscrowClient::new(&env, &contract_id);

    let early_reason = Some(Symbol::new(&env, "DAMAGED"));
    client.vote_with_reason(
        &r[0],
        &escrow_id,
        &ResolutionType::Release,
        &early_reason,
        &soroban_sdk::Bytes::new(&env),
    );

    // The quorum-completing voter supplies their own rationale — it wins
    // over the earlier vote's.
    let deciding_reason = Some(Symbol::new(&env, "FRAUD"));
    let deciding_memo = soroban_sdk::Bytes::from_slice(&env, b"fake tracking");
    client.vote_with_reason(
        &r[1],
        &escrow_id,
        &ResolutionType::Release,
        &deciding_reason,
        &deciding_memo,
    );

    let dispute = client.get_dispute(&escrow_id).expect("dispute exists");
    assert_eq!(dispute.resolution_reason, deciding_reason);
    assert_eq!(dispute.resolution_memo, deciding_memo);
}

#[test]
fn changing_vote_replaces_recorded_rationale() {
    let (env, contract_id, _buyer, r, escrow_id) = setup_disputed_multi(2);
    let client = EscrowClient::new(&env, &contract_id);

    client.vote_with_reason(
        &r[0],
        &escrow_id,
        &ResolutionType::Release,
        &Some(Symbol::new(&env, "DAMAGED")),
        &soroban_sdk::Bytes::from_slice(&env, b"first rationale"),
    );
    // Same resolver re-votes with a different resolution and no rationale.
    client.vote(&r[0], &escrow_id, &ResolutionType::Refund);

    let votes = client.get_resolver_votes(&escrow_id);
    assert_eq!(votes.len(), 1);
    let vote = votes.get(0).unwrap();
    assert_eq!(vote.resolution, ResolutionType::Refund);
    assert_eq!(vote.reason, None);
    assert_eq!(vote.memo, None);
}

#[test]
fn appeal_clears_recorded_vote_rationales() {
    let (env, contract_id, buyer, r, escrow_id) = setup_disputed_multi(1);
    let client = EscrowClient::new(&env, &contract_id);

    client.vote_with_reason(
        &r[0],
        &escrow_id,
        &ResolutionType::Release,
        &Some(Symbol::new(&env, "DAMAGED")),
        &soroban_sdk::Bytes::from_slice(&env, b"rationale"),
    );
    assert_eq!(client.get_resolver_votes(&escrow_id).len(), 1);

    // Threshold 1 resolves immediately; appealing reopens the dispute and
    // wipes the recorded votes (and their rationales).
    client.appeal_dispute(&buyer, &escrow_id);

    assert!(client.get_resolver_votes(&escrow_id).is_empty());
    let dispute = client.get_dispute(&escrow_id).expect("dispute exists");
    assert_eq!(dispute.appeal_count, 1);
    assert_eq!(dispute.resolution_reason, None);
    assert_eq!(dispute.resolution_memo.len(), 0);
}

/// Issue #1413: votes persisted before `reason`/`memo` existed decode with
/// the new fields back-filled as `None`, and tallying still works on them.
#[test]
fn legacy_stored_votes_without_rationale_still_decode() {
    use soroban_sdk::{Map, Val};

    let (env, contract_id, _buyer, r, escrow_id) = setup_disputed_multi(2);
    let client = EscrowClient::new(&env, &contract_id);

    client.vote_with_reason(
        &r[0],
        &escrow_id,
        &ResolutionType::Release,
        &Some(Symbol::new(&env, "DAMAGED")),
        &soroban_sdk::Bytes::from_slice(&env, b"rationale"),
    );

    // Rewrite the stored votes in the pre-#1413 shape: strip the
    // `reason`/`memo` keys from every vote's field map.
    env.as_contract(&contract_id, || {
        let key = crate::DataKey::ResolverVotes(escrow_id);
        let mut raw: Vec<Map<Symbol, Val>> = env.storage().persistent().get(&key).unwrap();
        for i in 0..raw.len() {
            if let Some(mut vote) = raw.get(i) {
                vote.remove(Symbol::new(&env, "reason"));
                vote.remove(Symbol::new(&env, "memo"));
                raw.set(i, vote);
            }
        }
        env.storage().persistent().set(&key, &raw);
    });

    let votes = client.get_resolver_votes(&escrow_id);
    assert_eq!(votes.len(), 1);
    let vote = votes.get(0).unwrap();
    assert_eq!(vote.resolver, r[0]);
    assert_eq!(vote.resolution, ResolutionType::Release);
    assert_eq!(vote.reason, None);
    assert_eq!(vote.memo, None);

    // Tallying and quorum completion still work on the legacy entry.
    client.vote(&r[1], &escrow_id, &ResolutionType::Release);
    assert_eq!(
        state_of(&env, &contract_id, escrow_id),
        EscrowState::PendingFinalization
    );
    // No matching vote carried a rationale, so none is persisted.
    let dispute = client.get_dispute(&escrow_id).expect("dispute exists");
    assert_eq!(dispute.resolution_reason, None);
    assert_eq!(dispute.resolution_memo.len(), 0);
}
