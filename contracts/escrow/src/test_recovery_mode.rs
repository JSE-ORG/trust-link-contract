#![cfg(test)]
//! Issue #1460: recovery mode can no longer be enabled instantaneously.
//! `queue_enable_recovery_mode` → `execute_enable_recovery_mode` goes through
//! the standard admin timelock, `recovery_withdraw` additionally requires the
//! contract to be globally paused, `disable_recovery_mode` stays immediate,
//! and a drained escrow cannot be withdrawn twice.

use crate::test_helpers::{create_funded_escrow, setup_contract};
use crate::{admin::ADMIN_TIMELOCK_DELAY_SECONDS, ContractError, EscrowState};
use soroban_sdk::{
    testutils::{Address as _, Ledger as _},
    Address, Env,
};

fn register_token(env: &Env) -> Address {
    let token_admin = Address::generate(env);
    env.register_stellar_asset_contract_v2(token_admin)
        .address()
}

/// Queues and matures an enable-recovery-mode proposal without pausing.
fn enable_recovery_mode(env: &Env, client: &crate::EscrowClient, admin: &Address) {
    client.queue_enable_recovery_mode(admin);
    env.ledger()
        .with_mut(|li| li.timestamp += ADMIN_TIMELOCK_DELAY_SECONDS);
    client.execute_enable_recovery_mode(admin);
}

#[test]
fn enable_recovery_mode_requires_timelock() {
    let env = Env::default();
    env.mock_all_auths();
    let (_contract_id, client, admin, _fee_collector) = setup_contract(&env);

    client.queue_enable_recovery_mode(&admin);

    // Executing before the delay elapses must fail.
    assert_eq!(
        client.try_execute_enable_recovery_mode(&admin),
        Err(Ok(ContractError::TimelockNotElapsed))
    );
    assert!(!client.is_recovery_mode());

    env.ledger()
        .with_mut(|li| li.timestamp += ADMIN_TIMELOCK_DELAY_SECONDS);
    client.execute_enable_recovery_mode(&admin);
    assert!(client.is_recovery_mode());
}

#[test]
fn recovery_withdraw_requires_global_pause() {
    let env = Env::default();
    env.mock_all_auths();
    let token = register_token(&env);
    let (_contract_id, client, admin, _fee_collector) = setup_contract(&env);
    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);

    let escrow_id = create_funded_escrow(
        &env, &client, &seller, &buyer, &resolver, &token, 1_000, 0, 3_600,
    );

    // Recovery mode enabled through the timelock, but the contract is not
    // paused: the withdrawal must be rejected.
    enable_recovery_mode(&env, &client, &admin);
    assert_eq!(
        client.try_recovery_withdraw(&buyer, &escrow_id),
        Err(Ok(ContractError::ContractNotPaused))
    );
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Funded);

    // Once paused, the same withdrawal succeeds.
    client.pause_contract(&admin);
    client.recovery_withdraw(&buyer, &escrow_id);
    assert_eq!(client.get_escrow(&escrow_id).state, EscrowState::Refunded);
}

#[test]
fn recovery_withdraw_blocked_without_recovery_mode() {
    let env = Env::default();
    env.mock_all_auths();
    let token = register_token(&env);
    let (_contract_id, client, admin, _fee_collector) = setup_contract(&env);
    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);

    let escrow_id = create_funded_escrow(
        &env, &client, &seller, &buyer, &resolver, &token, 1_000, 0, 3_600,
    );

    // Paused but recovery mode never enabled.
    client.pause_contract(&admin);
    assert_eq!(
        client.try_recovery_withdraw(&buyer, &escrow_id),
        Err(Ok(ContractError::NotInRecoveryMode))
    );
}

#[test]
fn disable_recovery_mode_is_immediate() {
    let env = Env::default();
    env.mock_all_auths();
    let token = register_token(&env);
    let (_contract_id, client, admin, _fee_collector) = setup_contract(&env);
    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);

    let escrow_id = create_funded_escrow(
        &env, &client, &seller, &buyer, &resolver, &token, 1_000, 0, 3_600,
    );

    enable_recovery_mode(&env, &client, &admin);
    client.pause_contract(&admin);

    // Disabling stays immediate (no timelock) so the escape hatch can always
    // be closed quickly.
    client.disable_recovery_mode(&admin);
    assert!(!client.is_recovery_mode());
    assert_eq!(
        client.try_recovery_withdraw(&buyer, &escrow_id),
        Err(Ok(ContractError::NotInRecoveryMode))
    );
}

#[test]
fn recovery_withdraw_cannot_run_twice_on_same_escrow() {
    let env = Env::default();
    env.mock_all_auths();
    let token = register_token(&env);
    let (_contract_id, client, admin, _fee_collector) = setup_contract(&env);
    let seller = Address::generate(&env);
    let buyer = Address::generate(&env);
    let resolver = Address::generate(&env);

    let escrow_id = create_funded_escrow(
        &env, &client, &seller, &buyer, &resolver, &token, 1_000, 0, 3_600,
    );

    enable_recovery_mode(&env, &client, &admin);
    client.pause_contract(&admin);

    client.recovery_withdraw(&buyer, &escrow_id);
    assert_eq!(
        client.try_recovery_withdraw(&buyer, &escrow_id),
        Err(Ok(ContractError::EscrowAlreadyRefunded))
    );
}
