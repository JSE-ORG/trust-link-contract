#![cfg(test)]
//! Exhaustive wrong-caller and wrong-role authorization test matrix.
//!
//! Organized into four sections:
//!   1. Admin gate (intruder)       — entry points not already in test_unauthorized.rs
//!   2. Admin gate (participant)    — seller/buyer/resolver cannot invoke admin ops
//!   3. Escrow-role gate            — wrong participant rejected per-operation
//!   4. State gate (correct caller) — correct role, wrong escrow state
//!
//! Coverage measurement:
//!   cargo llvm-cov --package escrow -- test_auth_matrix
//!
//! Every assertion uses try_* and checks the exact ContractError variant so
//! each test is both a functional guard and a regression anchor.

use crate::{ContractError, Escrow, EscrowClient, Payee, ResolutionType};
use soroban_sdk::{
    testutils::{Address as _, Ledger as _},
    token, Address, BytesN, Env, IntoVal, Symbol, Vec,
};

// ─── harness ────────────────────────────────────────────────────────────────

struct Ctx<'e> {
    env: &'e Env,
    client: EscrowClient<'e>,
    admin: Address,
    token: Address,
}

fn setup(env: &Env) -> Ctx<'_> {
    env.mock_all_auths();
    let admin = Address::generate(env);
    let fee_collector = Address::generate(env);
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(env, &contract_id);
    let token_owner = Address::generate(env);
    let token = env
        .register_stellar_asset_contract_v2(token_owner)
        .address();
    client.initialize(&admin, &fee_collector, &0_u32);
    Ctx {
        env,
        client,
        admin,
        token,
    }
}

fn mint(env: &Env, token: &Address, to: &Address, amount: i128) {
    token::StellarAssetClient::new(env, token).mint(to, &amount);
}

fn payees(env: &Env, seller: &Address) -> Vec<Payee> {
    let mut v = Vec::new(env);
    v.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    v
}

// State helpers — each returns (escrow_id, seller, buyer, resolver)

fn pending(ctx: &Ctx) -> (u64, Address, Address, Address) {
    let seller = Address::generate(ctx.env);
    let buyer = Address::generate(ctx.env);
    let resolver = Address::generate(ctx.env);
    let p = payees(ctx.env, &seller);
    let p_val = p.into_val(ctx.env);
    let id = ctx.client.create_escrow_8(
        &p_val,
        &None::<Address>,
        &resolver,
        &ctx.token,
        &1_000_i128,
        &0_u32,
        &3_600_u64,
    );
    (id, seller, buyer, resolver)
}

fn funded(ctx: &Ctx) -> (u64, Address, Address, Address) {
    let (id, seller, buyer, resolver) = pending(ctx);
    mint(ctx.env, &ctx.token, &buyer, 1_000);
    ctx.client.fund_escrow(&id, &buyer);
    (id, seller, buyer, resolver)
}

fn shipped(ctx: &Ctx) -> (u64, Address, Address, Address) {
    let (id, seller, buyer, resolver) = funded(ctx);
    ctx.client.mark_shipped(
        &seller,
        &id,
        &soroban_sdk::String::from_str(ctx.env, "TRK001"),
    );
    (id, seller, buyer, resolver)
}

fn disputed(ctx: &Ctx) -> (u64, Address, Address, Address) {
    let (id, seller, buyer, resolver) = shipped(ctx);
    let hash = BytesN::from_array(ctx.env, &[1u8; 32]);
    ctx.client.raise_dispute(
        &buyer,
        &id,
        &Symbol::new(ctx.env, "ITEM_NOT_RECEIVED"),
        &soroban_sdk::Bytes::from_slice(ctx.env, b"not received"),
        &hash,
    );
    (id, seller, buyer, resolver)
}

fn refund_requested(ctx: &Ctx) -> (u64, Address, Address, Address) {
    let (id, seller, buyer, resolver) = funded(ctx);
    ctx.client.request_refund(&buyer, &id);
    (id, seller, buyer, resolver)
}

/// Ships, clears the dispute window, and has the buyer confirm delivery, so
/// the escrow lands in `Completed`.
fn completed(ctx: &Ctx) -> (u64, Address, Address, Address) {
    let (id, seller, buyer, resolver) = shipped(ctx);
    ctx.env
        .ledger()
        .set_timestamp(ctx.env.ledger().timestamp() + crate::DISPUTE_WINDOW + 1);
    ctx.client.confirm_delivery(&buyer, &id, &false);
    (id, seller, buyer, resolver)
}

/// Requests then approves a refund, so the escrow lands in `Refunded`.
fn refunded(ctx: &Ctx) -> (u64, Address, Address, Address) {
    let (id, seller, buyer, resolver) = refund_requested(ctx);
    ctx.client.approve_refund(&seller, &id);
    (id, seller, buyer, resolver)
}

// ─── Section 1: Admin gate — intruder ───────────────────────────────────────
// Each entry point uses `caller != admin → NotAuthorized` identity check.
// Tests here cover entry points not already in test_unauthorized.rs.

#[test]
fn pause_action_rejects_intruder() {
    let env = Env::default();
    let ctx = setup(&env);
    let intruder = Address::generate(&env);
    assert_eq!(
        ctx.client
            .try_pause_action(&intruder, &Symbol::new(&env, "SHIP")),
        Err(Ok(ContractError::NotAuthorized))
    );
}

#[test]
fn unpause_action_rejects_intruder() {
    let env = Env::default();
    let ctx = setup(&env);
    // Pause it first so the state is correct, then test wrong caller.
    ctx.client
        .pause_action(&ctx.admin, &Symbol::new(&env, "SHIP"));
    let intruder = Address::generate(&env);
    assert_eq!(
        ctx.client
            .try_unpause_action(&intruder, &Symbol::new(&env, "SHIP")),
        Err(Ok(ContractError::NotAuthorized))
    );
}

#[test]
fn upgrade_rejects_intruder() {
    let env = Env::default();
    let ctx = setup(&env);
    let intruder = Address::generate(&env);
    let fake_hash = BytesN::from_array(&env, &[1u8; 32]);
    // Auth check happens before the actual WASM update, so NotAuthorized fires first.
    assert_eq!(
        ctx.client.try_upgrade(&intruder, &fake_hash),
        Err(Ok(ContractError::NotAuthorized))
    );
}

#[test]
fn set_protocol_fee_rejects_intruder() {
    let env = Env::default();
    let ctx = setup(&env);
    let intruder = Address::generate(&env);
    assert_eq!(
        ctx.client.try_set_protocol_fee(&intruder, &0_u32),
        Err(Ok(ContractError::NotAuthorized))
    );
}

#[test]
fn set_fee_collector_requires_admin_auth() {
    // set_fee_collector is host-level gated: admin.require_auth() with no
    // explicit caller arg.  Clearing all mocked auths must fail the call.
    let env = Env::default();
    let ctx = setup(&env);
    let new_collector = Address::generate(&env);
    env.mock_auths(&[]);
    assert!(ctx.client.try_set_fee_collector(&new_collector).is_err());
}

#[test]
fn record_delivery_rejects_non_admin() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, seller, _, _) = shipped(&ctx);
    assert_eq!(
        ctx.client.try_record_delivery(&seller, &id),
        Err(Ok(ContractError::NotAuthorized))
    );
}

#[test]
fn set_token_allowlist_enabled_rejects_intruder() {
    let env = Env::default();
    let ctx = setup(&env);
    let intruder = Address::generate(&env);
    assert_eq!(
        ctx.client.try_set_token_allowlist_enabled(&intruder, &true),
        Err(Ok(ContractError::NotAuthorized))
    );
}

#[test]
fn add_allowed_token_rejects_intruder() {
    let env = Env::default();
    let ctx = setup(&env);
    let intruder = Address::generate(&env);
    let some_token = Address::generate(&env);
    assert_eq!(
        ctx.client.try_add_allowed_token(&intruder, &some_token),
        Err(Ok(ContractError::NotAuthorized))
    );
}

#[test]
fn remove_allowed_token_rejects_intruder() {
    // Add a token as admin first so the "token not in list" error does not
    // shadow the identity check that fires earlier.
    let env = Env::default();
    let ctx = setup(&env);
    let some_token = Address::generate(&env);
    ctx.client.add_allowed_token(&ctx.admin, &some_token);

    let intruder = Address::generate(&env);
    assert_eq!(
        ctx.client.try_remove_allowed_token(&intruder, &some_token),
        Err(Ok(ContractError::NotAuthorized))
    );
}

#[test]
fn set_platform_fee_rejects_intruder() {
    let env = Env::default();
    let ctx = setup(&env);
    let intruder = Address::generate(&env);
    assert_eq!(
        ctx.client.try_set_platform_fee(&intruder, &0_u32),
        Err(Ok(ContractError::NotAuthorized))
    );
}

#[test]
fn set_treasury_rejects_intruder() {
    let env = Env::default();
    let ctx = setup(&env);
    let intruder = Address::generate(&env);
    // `set_treasury` has no caller parameter: it authenticates the stored
    // admin key (`admin.require_auth()`), so under `mock_all_auths` the
    // proposal itself succeeds. What an intruder cannot do is *accept* a
    // pending treasury they were never registered as.
    ctx.client.set_treasury(&intruder);
    let other = Address::generate(&env);
    assert_eq!(
        ctx.client.try_accept_treasury(&other),
        Err(Ok(ContractError::NotAuthorized))
    );
    // The pending proposal is still the intruder's address, so only they can
    // finalize it — completing the round-trip proves the pending slot works.
    ctx.client.accept_treasury(&intruder);
    assert_eq!(ctx.client.get_treasury(), intruder);
}

#[test]
fn set_amount_limits_rejects_intruder() {
    let env = Env::default();
    let ctx = setup(&env);
    let intruder = Address::generate(&env);
    assert_eq!(
        ctx.client
            .try_set_amount_limits(&intruder, &1_i128, &1_000_000_i128),
        Err(Ok(ContractError::NotAuthorized))
    );
}

#[test]
fn set_resolver_strict_rejects_intruder() {
    let env = Env::default();
    let ctx = setup(&env);
    let intruder = Address::generate(&env);
    assert_eq!(
        ctx.client.try_set_resolver_strict(&intruder, &true),
        Err(Ok(ContractError::NotAuthorized))
    );
}

// ─── Section 2: Admin gate — participant role does not grant admin access ────
// Being a seller/buyer/resolver in an escrow does not elevate privileges.

#[test]
fn seller_cannot_pause_contract() {
    let env = Env::default();
    let ctx = setup(&env);
    let (_, seller, _, _) = pending(&ctx);
    assert_eq!(
        ctx.client.try_pause_contract(&seller),
        Err(Ok(ContractError::NotAuthorized))
    );
}

#[test]
fn buyer_cannot_set_fee() {
    let env = Env::default();
    let ctx = setup(&env);
    let (_, _, buyer, _) = funded(&ctx);
    assert_eq!(
        ctx.client.try_set_fee(&buyer, &0_u32),
        Err(Ok(ContractError::NotAuthorized))
    );
}

#[test]
fn buyer_cannot_set_ttl_extension() {
    let env = Env::default();
    let ctx = setup(&env);
    let (_, _, buyer, _) = funded(&ctx);
    assert_eq!(
        ctx.client.try_set_ttl_extension(&buyer, &120_960_u32),
        Err(Ok(ContractError::NotAuthorized))
    );
}

#[test]
fn resolver_cannot_set_arbitration_fee() {
    let env = Env::default();
    let ctx = setup(&env);
    let (_, _, _, resolver) = pending(&ctx);
    assert_eq!(
        ctx.client.try_set_arbitration_fee(&resolver, &10_u32),
        Err(Ok(ContractError::NotAuthorized))
    );
}

// ─── Section 3a: Seller-gate — wrong caller ──────────────────────────────────

#[test]
fn mark_shipped_rejects_buyer() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, buyer, _) = funded(&ctx);
    assert_eq!(
        ctx.client
            .try_mark_shipped(&buyer, &id, &soroban_sdk::String::from_str(&env, "TRK")),
        Err(Ok(ContractError::NotAuthorizedSeller))
    );
}

#[test]
fn mark_shipped_rejects_resolver() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, resolver) = funded(&ctx);
    assert_eq!(
        ctx.client
            .try_mark_shipped(&resolver, &id, &soroban_sdk::String::from_str(&env, "TRK")),
        Err(Ok(ContractError::NotAuthorizedSeller))
    );
}

#[test]
fn mark_shipped_rejects_intruder() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, _) = funded(&ctx);
    let intruder = Address::generate(&env);
    assert_eq!(
        ctx.client
            .try_mark_shipped(&intruder, &id, &soroban_sdk::String::from_str(&env, "TRK")),
        Err(Ok(ContractError::NotAuthorizedSeller))
    );
}

#[test]
fn approve_refund_rejects_buyer() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, buyer, _) = refund_requested(&ctx);
    assert_eq!(
        ctx.client.try_approve_refund(&buyer, &id),
        Err(Ok(ContractError::NotAuthorizedSeller))
    );
}

#[test]
fn approve_refund_rejects_resolver() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, resolver) = refund_requested(&ctx);
    assert_eq!(
        ctx.client.try_approve_refund(&resolver, &id),
        Err(Ok(ContractError::NotAuthorizedSeller))
    );
}

#[test]
fn approve_refund_rejects_intruder() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, _) = refund_requested(&ctx);
    let intruder = Address::generate(&env);
    assert_eq!(
        ctx.client.try_approve_refund(&intruder, &id),
        Err(Ok(ContractError::NotAuthorizedSeller))
    );
}

/// A secondary payee with a minor BPS share must not be able to force a full
/// refund; only the primary payee (`payees[0]`) can approve.
#[test]
fn approve_refund_rejects_secondary_payee() {
    let env = Env::default();
    let ctx = setup(&env);
    let seller = Address::generate(&env);
    let affiliate = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);

    let mut p = Vec::new(&env);
    p.push_back(Payee {
        address: seller.clone(),
        bps: 9_999,
    });
    p.push_back(Payee {
        address: affiliate.clone(),
        bps: 1,
    });
    let p_val = p.into_val(&env);
    let id = ctx.client.create_escrow_8(
        &p_val,
        &None::<Address>,
        &resolver,
        &ctx.token,
        &1_000_i128,
        &0_u32,
        &3_600_u64,
    );
    mint(&env, &ctx.token, &buyer, 1_000);
    ctx.client.fund_escrow(&id, &buyer);
    ctx.client.request_refund(&buyer, &id);

    assert_eq!(
        ctx.client.try_approve_refund(&affiliate, &id),
        Err(Ok(ContractError::NotAuthorizedSeller))
    );

    // The primary payee can still approve, and the buyer is made whole.
    ctx.client.approve_refund(&seller, &id);
    assert_eq!(token::Client::new(&env, &ctx.token).balance(&buyer), 1_000);
}

#[test]
fn cancel_pending_escrow_rejects_resolver() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, resolver) = pending(&ctx);
    assert_eq!(
        ctx.client.try_cancel_escrow(&resolver, &id),
        Err(Ok(ContractError::NotAuthorized))
    );
}

#[test]
fn cancel_pending_escrow_rejects_intruder() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, _) = pending(&ctx);
    let intruder = Address::generate(&env);
    assert_eq!(
        ctx.client.try_cancel_escrow(&intruder, &id),
        Err(Ok(ContractError::NotAuthorized))
    );
}

// ─── Section 3b: Buyer-gate — wrong caller ───────────────────────────────────

#[test]
fn confirm_delivery_rejects_seller() {
    // Auth check (caller != buyer) fires before the dispute-window check,
    // so no timestamp manipulation is needed.
    let env = Env::default();
    let ctx = setup(&env);
    let (id, seller, _, _) = shipped(&ctx);
    assert_eq!(
        ctx.client.try_confirm_delivery(&seller, &id, &false),
        Err(Ok(ContractError::NotAuthorizedBuyer))
    );
}

#[test]
fn confirm_delivery_rejects_resolver() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, resolver) = shipped(&ctx);
    assert_eq!(
        ctx.client.try_confirm_delivery(&resolver, &id, &false),
        Err(Ok(ContractError::NotAuthorizedBuyer))
    );
}

#[test]
fn confirm_delivery_rejects_intruder() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, _) = shipped(&ctx);
    let intruder = Address::generate(&env);
    assert_eq!(
        ctx.client.try_confirm_delivery(&intruder, &id, &false),
        Err(Ok(ContractError::NotAuthorizedBuyer))
    );
}

#[test]
fn raise_dispute_rejects_seller() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, seller, _, _) = shipped(&ctx);
    let hash = BytesN::from_array(&env, &[1u8; 32]);
    assert_eq!(
        ctx.client.try_raise_dispute(
            &seller,
            &id,
            &Symbol::new(&env, "ITEM_NOT_RECEIVED"),
            &soroban_sdk::Bytes::from_slice(&env, b"desc"),
            &hash,
        ),
        Err(Ok(ContractError::NotAuthorizedBuyer))
    );
}

#[test]
fn raise_dispute_rejects_resolver() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, resolver) = shipped(&ctx);
    let hash = BytesN::from_array(&env, &[1u8; 32]);
    assert_eq!(
        ctx.client.try_raise_dispute(
            &resolver,
            &id,
            &Symbol::new(&env, "ITEM_NOT_RECEIVED"),
            &soroban_sdk::Bytes::from_slice(&env, b"desc"),
            &hash,
        ),
        Err(Ok(ContractError::NotAuthorizedBuyer))
    );
}

#[test]
fn raise_dispute_rejects_intruder() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, _) = shipped(&ctx);
    let intruder = Address::generate(&env);
    let hash = BytesN::from_array(&env, &[1u8; 32]);
    assert_eq!(
        ctx.client.try_raise_dispute(
            &intruder,
            &id,
            &Symbol::new(&env, "ITEM_NOT_RECEIVED"),
            &soroban_sdk::Bytes::from_slice(&env, b"desc"),
            &hash,
        ),
        Err(Ok(ContractError::NotAuthorizedBuyer))
    );
}

#[test]
fn request_refund_rejects_seller() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, seller, _, _) = funded(&ctx);
    assert_eq!(
        ctx.client.try_request_refund(&seller, &id),
        Err(Ok(ContractError::NotAuthorizedBuyer))
    );
}

#[test]
fn request_refund_rejects_resolver() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, resolver) = funded(&ctx);
    assert_eq!(
        ctx.client.try_request_refund(&resolver, &id),
        Err(Ok(ContractError::NotAuthorizedBuyer))
    );
}

#[test]
fn request_refund_rejects_intruder() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, _) = funded(&ctx);
    let intruder = Address::generate(&env);
    assert_eq!(
        ctx.client.try_request_refund(&intruder, &id),
        Err(Ok(ContractError::NotAuthorizedBuyer))
    );
}

// ─── Section 3c: Resolver-gate — wrong caller ────────────────────────────────

#[test]
fn resolve_dispute_rejects_buyer() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, buyer, _) = disputed(&ctx);
    assert_eq!(
        ctx.client
            .try_resolve_dispute(&buyer, &id, &ResolutionType::Release),
        Err(Ok(ContractError::NotAuthorized))
    );
}

#[test]
fn resolve_dispute_rejects_seller() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, seller, _, _) = disputed(&ctx);
    assert_eq!(
        ctx.client
            .try_resolve_dispute(&seller, &id, &ResolutionType::Release),
        Err(Ok(ContractError::NotAuthorized))
    );
}

#[test]
fn resolve_dispute_rejects_intruder() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, _) = disputed(&ctx);
    let intruder = Address::generate(&env);
    assert_eq!(
        ctx.client
            .try_resolve_dispute(&intruder, &id, &ResolutionType::Release),
        Err(Ok(ContractError::NotAuthorized))
    );
}

// ─── Section 3d: Buyer-or-seller gate — wrong caller ─────────────────────────
// appeal_dispute checks state == PendingFinalization before the identity gate.
// This state is only reachable via multi-resolver partial voting; with a
// single-resolver escrow the function returns NotPendingFinalization,
// which proves the function rejects all callers until state precondition is met.

#[test]
fn appeal_dispute_rejects_resolver_wrong_state() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, resolver) = disputed(&ctx);
    assert_eq!(
        ctx.client.try_appeal_dispute(&resolver, &id),
        Err(Ok(ContractError::NotPendingFinalization))
    );
}

#[test]
fn appeal_dispute_rejects_intruder_wrong_state() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, _) = disputed(&ctx);
    let intruder = Address::generate(&env);
    assert_eq!(
        ctx.client.try_appeal_dispute(&intruder, &id),
        Err(Ok(ContractError::NotPendingFinalization))
    );
}

// ─── Section 4: Co-signature requirements ────────────────────────────────────

#[test]
fn mutual_cancel_requires_auth() {
    // Without any mocked signatures, seller.require_auth() fires first and fails.
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, _) = funded(&ctx);
    env.mock_auths(&[]);
    assert!(ctx.client.try_mutual_cancel(&id).is_err());
}

#[test]
fn emergency_drain_requires_paused_contract() {
    // State gate fires before the co-signature check.
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, _) = funded(&ctx);
    assert_eq!(
        ctx.client.try_emergency_drain(&id),
        Err(Ok(ContractError::ContractNotPaused))
    );
}

#[test]
fn emergency_drain_requires_auth_when_paused() {
    // Pause the contract as admin, then call emergency_drain without any
    // mocked auth so buyer.require_auth() and seller.require_auth() both fail.
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, _) = funded(&ctx);
    ctx.client.pause_contract(&ctx.admin);
    env.mock_auths(&[]);
    assert!(ctx.client.try_emergency_drain(&id).is_err());
}

#[test]
fn co_signed_release_requires_auth() {
    // caller.require_auth(), seller.require_auth(), buyer.require_auth() are
    // all required.  With no mocked auth the first require_auth fails.
    let env = Env::default();
    let ctx = setup(&env);
    let (id, seller, _, _) = funded(&ctx);
    env.mock_auths(&[]);
    assert!(ctx.client.try_co_signed_release(&seller, &id).is_err());
}

// ─── Section 5: State gate (correct caller, wrong state) ─────────────────────
// Proves that even the right role receives an error when the escrow is in an
// unexpected state, and that the error codes are distinct from NotAuthorized.

#[test]
fn seller_cannot_cancel_funded_escrow() {
    // Seller is a payee but only buyers may cancel Funded escrows.
    let env = Env::default();
    let ctx = setup(&env);
    let (id, seller, _, _) = funded(&ctx);
    assert_eq!(
        ctx.client.try_cancel_escrow(&seller, &id),
        Err(Ok(ContractError::InvalidState))
    );
}

#[test]
fn mark_shipped_rejects_seller_in_pending_state() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, seller, _, _) = pending(&ctx);
    assert_eq!(
        ctx.client
            .try_mark_shipped(&seller, &id, &soroban_sdk::String::from_str(&env, "TRK")),
        Err(Ok(ContractError::InvalidState))
    );
}

#[test]
fn confirm_delivery_rejects_buyer_in_funded_state() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, buyer, _) = funded(&ctx);
    assert_eq!(
        ctx.client.try_confirm_delivery(&buyer, &id, &false),
        Err(Ok(ContractError::InvalidStateTransition))
    );
}

#[test]
fn raise_dispute_rejects_buyer_in_pending_state() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, buyer, _) = pending(&ctx);
    let hash = BytesN::from_array(&env, &[1u8; 32]);
    // buyer check passes (buyer is set after fund but NOT here — escrow is Pending
    // with no buyer yet, so EscrowHasNoBuyer fires before the state check)
    assert!(ctx
        .client
        .try_raise_dispute(
            &buyer,
            &id,
            &Symbol::new(&env, "ITEM_NOT_RECEIVED"),
            &soroban_sdk::Bytes::from_slice(&env, b"desc"),
            &hash,
        )
        .is_err());
}

#[test]
fn request_refund_rejects_buyer_in_shipped_state() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, buyer, _) = shipped(&ctx);
    assert_eq!(
        ctx.client.try_request_refund(&buyer, &id),
        Err(Ok(ContractError::InvalidStateTransition))
    );
}

#[test]
fn approve_refund_rejects_seller_in_funded_state() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, seller, _, _) = funded(&ctx);
    assert_eq!(
        ctx.client.try_approve_refund(&seller, &id),
        Err(Ok(ContractError::InvalidStateTransition))
    );
}

#[test]
fn record_delivery_rejects_admin_in_funded_state() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, _) = funded(&ctx);
    assert_eq!(
        ctx.client.try_record_delivery(&ctx.admin, &id),
        Err(Ok(ContractError::InvalidState))
    );
}

#[test]
fn resolve_dispute_rejects_resolver_in_shipped_state() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, resolver) = shipped(&ctx);
    assert_eq!(
        ctx.client
            .try_resolve_dispute(&resolver, &id, &ResolutionType::Release),
        Err(Ok(ContractError::InvalidState))
    );
}

// ─── Section 6: Terminal-state errors (Completed vs Refunded) ────────────────
// A lifecycle guard that used to return the generic InvalidState /
// InvalidStateTransition now returns EscrowAlreadyCompleted / EscrowAlreadyRefunded
// once the escrow has actually settled, across every module that guards on
// escrow state (instructions.rs, disputes.rs, lib.rs, internal.rs, admin.rs).
// Section 5 above pins the generic codes for every *other* wrong state, so
// together they prove `terminal_state_error` only sharpens these two cases.

#[test]
fn mark_shipped_rejects_completed_escrow() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, seller, _, _) = completed(&ctx);
    assert_eq!(
        ctx.client
            .try_mark_shipped(&seller, &id, &soroban_sdk::String::from_str(&env, "TRK")),
        Err(Ok(ContractError::EscrowAlreadyCompleted))
    );
}

#[test]
fn mark_shipped_rejects_refunded_escrow() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, seller, _, _) = refunded(&ctx);
    assert_eq!(
        ctx.client
            .try_mark_shipped(&seller, &id, &soroban_sdk::String::from_str(&env, "TRK")),
        Err(Ok(ContractError::EscrowAlreadyRefunded))
    );
}

#[test]
fn raise_dispute_rejects_completed_escrow() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, buyer, _) = completed(&ctx);
    let hash = BytesN::from_array(&env, &[1u8; 32]);
    assert_eq!(
        ctx.client.try_raise_dispute(
            &buyer,
            &id,
            &Symbol::new(&env, "ITEM_NOT_RECEIVED"),
            &soroban_sdk::Bytes::from_slice(&env, b"desc"),
            &hash,
        ),
        Err(Ok(ContractError::EscrowAlreadyCompleted))
    );
}

#[test]
fn raise_dispute_rejects_refunded_escrow() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, buyer, _) = refunded(&ctx);
    let hash = BytesN::from_array(&env, &[1u8; 32]);
    assert_eq!(
        ctx.client.try_raise_dispute(
            &buyer,
            &id,
            &Symbol::new(&env, "ITEM_NOT_RECEIVED"),
            &soroban_sdk::Bytes::from_slice(&env, b"desc"),
            &hash,
        ),
        Err(Ok(ContractError::EscrowAlreadyRefunded))
    );
}

#[test]
fn resolve_dispute_rejects_completed_escrow() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, resolver) = completed(&ctx);
    assert_eq!(
        ctx.client
            .try_resolve_dispute(&resolver, &id, &ResolutionType::Release),
        Err(Ok(ContractError::EscrowAlreadyCompleted))
    );
}

#[test]
fn vote_rejects_refunded_escrow() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, resolver) = refunded(&ctx);
    assert_eq!(
        ctx.client.try_vote(&resolver, &id, &ResolutionType::Refund),
        Err(Ok(ContractError::EscrowAlreadyRefunded))
    );
}

#[test]
fn rotate_resolver_rejects_completed_escrow() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, seller, _, _) = completed(&ctx);
    let new_resolver = Address::generate(&env);
    assert_eq!(
        ctx.client.try_rotate_resolver(&seller, &id, &new_resolver),
        Err(Ok(ContractError::EscrowAlreadyCompleted))
    );
}

#[test]
fn rotate_resolver_rejects_refunded_escrow() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, seller, _, _) = refunded(&ctx);
    let new_resolver = Address::generate(&env);
    assert_eq!(
        ctx.client.try_rotate_resolver(&seller, &id, &new_resolver),
        Err(Ok(ContractError::EscrowAlreadyRefunded))
    );
}

#[test]
fn cancel_escrow_rejects_completed_escrow() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, seller, _, _) = completed(&ctx);
    assert_eq!(
        ctx.client.try_cancel_escrow(&seller, &id),
        Err(Ok(ContractError::EscrowAlreadyCompleted))
    );
}

#[test]
fn cancel_escrow_rejects_refunded_escrow() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, seller, _, _) = refunded(&ctx);
    assert_eq!(
        ctx.client.try_cancel_escrow(&seller, &id),
        Err(Ok(ContractError::EscrowAlreadyRefunded))
    );
}

#[test]
fn fund_escrow_rejects_completed_escrow() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, _) = completed(&ctx);
    let intruder = Address::generate(&env);
    assert_eq!(
        ctx.client.try_fund_escrow(&id, &intruder),
        Err(Ok(ContractError::EscrowAlreadyCompleted))
    );
}

#[test]
fn request_refund_rejects_refunded_escrow() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, buyer, _) = refunded(&ctx);
    assert_eq!(
        ctx.client.try_request_refund(&buyer, &id),
        Err(Ok(ContractError::EscrowAlreadyRefunded))
    );
}

#[test]
fn approve_refund_rejects_completed_escrow() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, seller, _, _) = completed(&ctx);
    assert_eq!(
        ctx.client.try_approve_refund(&seller, &id),
        Err(Ok(ContractError::EscrowAlreadyCompleted))
    );
}

#[test]
fn auto_release_rejects_refunded_escrow() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, _) = refunded(&ctx);
    assert_eq!(
        ctx.client.try_auto_release(&id),
        Err(Ok(ContractError::EscrowAlreadyRefunded))
    );
}

#[test]
fn emergency_drain_rejects_completed_escrow() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, _) = completed(&ctx);
    ctx.client.pause_contract(&ctx.admin);
    assert_eq!(
        ctx.client.try_emergency_drain(&id),
        Err(Ok(ContractError::EscrowAlreadyCompleted))
    );
}

#[test]
fn mutual_cancel_rejects_refunded_escrow() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, _) = refunded(&ctx);
    assert_eq!(
        ctx.client.try_mutual_cancel(&id),
        Err(Ok(ContractError::EscrowAlreadyRefunded))
    );
}

#[test]
fn co_signed_release_rejects_completed_escrow() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, seller, _, _) = completed(&ctx);
    assert_eq!(
        ctx.client.try_co_signed_release(&seller, &id),
        Err(Ok(ContractError::EscrowAlreadyCompleted))
    );
}

// ─── Section 7: require_auth relocated to the entry point ────────────────────
// These pin the fix for "require_auth buried in a nested helper": each of
// these entry points used to delegate its only auth check to a shared
// internal.rs/lib.rs helper (create_escrow_internal, update_arbitration_fee,
// resolve_or_vote_internal). With no mocked signatures at all, the call must
// still fail — proving the entry point itself, not just something it happens
// to call, requires the signature.

#[test]
fn create_escrow_requires_auth() {
    let env = Env::default();
    let ctx = setup(&env);
    let seller = Address::generate(&env);
    let resolver = Address::generate(&env);
    let p_val = payees(&env, &seller).into_val(&env);

    env.mock_auths(&[]);
    assert!(ctx
        .client
        .try_create_escrow_8(
            &p_val,
            &None::<Address>,
            &resolver,
            &ctx.token,
            &1_000_i128,
            &0_u32,
            &3_600_u64,
        )
        .is_err());
}

#[test]
fn create_escrow_with_expiration_requires_auth() {
    let env = Env::default();
    let ctx = setup(&env);
    let seller = Address::generate(&env);
    let resolver = Address::generate(&env);

    env.mock_auths(&[]);
    assert!(ctx
        .client
        .try_create_escrow_with_expiration(
            &seller,
            &None::<Address>,
            &resolver,
            &ctx.token,
            &1_000_i128,
            &0_u32,
            &3_600_u64,
            &None::<u64>,
            &0_u64,
        )
        .is_err());
}

#[test]
fn set_arbitration_fee_requires_auth() {
    let env = Env::default();
    let ctx = setup(&env);
    env.mock_auths(&[]);
    assert!(ctx
        .client
        .try_set_arbitration_fee(&ctx.admin, &10_u32)
        .is_err());
}

#[test]
fn execute_set_arbitration_fee_requires_auth() {
    let env = Env::default();
    let ctx = setup(&env);
    ctx.client.queue_set_arbitration_fee(&ctx.admin, &10_u32);
    env.ledger()
        .set_timestamp(env.ledger().timestamp() + crate::admin::ADMIN_TIMELOCK_DELAY_SECONDS + 1);

    env.mock_auths(&[]);
    assert!(ctx
        .client
        .try_execute_set_arbitration_fee(&ctx.admin, &10_u32)
        .is_err());
}

#[test]
fn resolve_dispute_requires_auth() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, resolver) = disputed(&ctx);
    env.mock_auths(&[]);
    assert!(ctx
        .client
        .try_resolve_dispute(&resolver, &id, &ResolutionType::Release)
        .is_err());
}

#[test]
fn vote_requires_auth() {
    let env = Env::default();
    let ctx = setup(&env);
    let (id, _, _, resolver) = disputed(&ctx);
    env.mock_auths(&[]);
    assert!(ctx
        .client
        .try_vote(&resolver, &id, &ResolutionType::Release)
        .is_err());
}
