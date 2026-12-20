#![cfg(test)]

use crate::{
    events::DisputePendingFinalization, AutoReleased, ContractError, DisputeRaised,
    DisputeResolved, Escrow, EscrowClient, EscrowCompleted, EscrowCreated, EscrowFunded,
    EscrowState, Payee, ResolutionType, ResolverSet,
};
use soroban_sdk::{
    testutils::{Address as _, Events as _, Ledger},
    token, Address, BytesN, Env, IntoVal, String as SorobanString, Symbol, TryFromVal, Val, Vec,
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

    (
        env,
        admin,
        seller,
        buyer,
        resolver,
        token_address,
        fee_collector,
    )
}

fn mint_tokens(env: &Env, token: &Address, to: &Address, amount: i128) {
    let sac = token::StellarAssetClient::new(env, token);
    sac.mint(to, &amount);
}

fn get_balance(env: &Env, token: &Address, user: &Address) -> i128 {
    let tc = token::Client::new(env, token);
    tc.balance(user)
}

fn register_alt_token(env: &Env) -> (Address, Address) {
    let admin = Address::generate(env);
    let token_address = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    (token_address, admin)
}

pub(crate) fn has_event<T, F>(env: &Env, contract_id: &Address, topic: &str, predicate: F) -> bool
where
    T: TryFromVal<Env, Val>,
    F: Fn(&T) -> bool,
{
    let expected_topic = Symbol::new(env, topic);
    env.events()
        .all()
        .filter_by_contract(contract_id)
        .events()
        .iter()
        .any(|event| match &event.body {
            soroban_sdk::xdr::ContractEventBody::V0(v0) => {
                let Some(topic) = v0.topics.iter().next() else {
                    return false;
                };
                let Ok(topic) = Symbol::try_from_val(env, topic) else {
                    return false;
                };
                if topic != expected_topic {
                    return false;
                }
                let Ok(data) = Val::try_from_val(env, &v0.data) else {
                    return false;
                };
                T::try_from_val(env, &data)
                    .map(|event| predicate(&event))
                    .unwrap_or(false)
            }
        })
}

fn single_payee(env: &Env, address: &Address) -> Val {
    let mut payees = Vec::new(env);
    payees.push_back(Payee {
        address: address.clone(),
        bps: 10_000,
    });
    payees.into_val(env)
}

#[test]
fn test_create_escrow() {
    let (env, admin, seller, _buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    let payees = single_payee(&env, &seller);

    let id = client.create_escrow(
        &payees,
        &None::<Address>,
        &resolver,
        &token,
        &100_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    assert_eq!(id, 1u64);

    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.payees.get(0).unwrap().address, seller);
    assert_eq!(escrow.resolvers, ResolverSet::Single(resolver.clone()));
    assert_eq!(escrow.token, token);
    assert_eq!(escrow.amount, 100);
    assert_eq!(escrow.fee_bps, 200);
    assert_eq!(escrow.resolver_fee_bps, 0);
    assert_eq!(escrow.shipping_window, 3600);
    assert_eq!(escrow.state, EscrowState::Pending);
    assert!(escrow.buyer.is_none());
}

#[test]
fn test_fund_escrow() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    mint_tokens(&env, &token, &buyer, 1000);

    let payees = single_payee(&env, &seller);
    let id = client.create_escrow(
        &payees,
        &None::<Address>,
        &resolver,
        &token,
        &100_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);

    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Funded);
    assert_eq!(get_balance(&env, &token, &buyer), 900);
    assert_eq!(get_balance(&env, &token, &contract_id), 100);
}

#[test]
fn test_confirm_delivery() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    mint_tokens(&env, &token, &buyer, 1000);

    let payees = single_payee(&env, &seller);
    let id = client.create_escrow(
        &payees,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);
    client.mark_shipped(
        &seller,
        &id,
        &soroban_sdk::String::from_str(&env, "TRACK-010"),
    );

    let escrow = client.get_escrow(&id);
    env.ledger().set_timestamp(escrow.dispute_deadline() + 1);
    client.confirm_delivery(&buyer, &id, &false);

    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Completed);
    assert_eq!(get_balance(&env, &token, &seller), 980);
    assert_eq!(get_balance(&env, &token, &fee_collector), 0);
    assert_eq!(get_balance(&env, &token, &contract_id), 20);
}

#[test]
fn test_raise_and_resolve_dispute_release_to_seller() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    mint_tokens(&env, &token, &buyer, 1000);

    let payees = single_payee(&env, &seller);
    let id = client.create_escrow(
        &payees,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);
    client.mark_shipped(
        &seller,
        &id,
        &soroban_sdk::String::from_str(&env, "TRACK-DISPUTE-1"),
    );
    client.raise_dispute(
        &buyer,
        &id,
        &Symbol::new(&env, "OTHER"),
        &soroban_sdk::Bytes::from_slice(&env, b"desc"),
        &BytesN::from_array(&env, &[1u8; 32]),
    );

    client.resolve_dispute(&resolver, &id, &ResolutionType::Release);
    env.ledger().set_timestamp(env.ledger().timestamp() + 86401);
    client.finalize_dispute(&resolver, &id);

    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Completed);
    assert_eq!(get_balance(&env, &token, &seller), 980);
    assert_eq!(get_balance(&env, &token, &contract_id), 20);
    assert_eq!(get_balance(&env, &token, &fee_collector), 0);
}

#[test]
fn test_raise_and_resolve_dispute_refund_buyer() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    mint_tokens(&env, &token, &buyer, 1000);

    let payees = single_payee(&env, &seller);
    let id = client.create_escrow(
        &payees,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);
    client.mark_shipped(
        &seller,
        &id,
        &soroban_sdk::String::from_str(&env, "TRACK-DISPUTE-2"),
    );
    client.raise_dispute(
        &buyer,
        &id,
        &Symbol::new(&env, "OTHER"),
        &soroban_sdk::Bytes::from_slice(&env, b"desc"),
        &BytesN::from_array(&env, &[1u8; 32]),
    );

    client.resolve_dispute(&resolver, &id, &ResolutionType::Refund);
    env.ledger().set_timestamp(env.ledger().timestamp() + 86401);
    client.finalize_dispute(&resolver, &id);

    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Refunded);
    assert_eq!(get_balance(&env, &token, &buyer), 980);
    assert_eq!(get_balance(&env, &token, &contract_id), 20);
    assert_eq!(get_balance(&env, &token, &fee_collector), 0);
}

#[test]
fn test_auto_release() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &200_u32);
    client.set_protocol_fee(&admin, &200_u32);

    mint_tokens(&env, &token, &buyer, 1000);

    let payees = single_payee(&env, &seller);
    let id = client.create_escrow(
        &payees,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);
    client.mark_shipped(
        &seller,
        &id,
        &soroban_sdk::String::from_str(&env, "TRACK-AUTO-1"),
    );
    env.ledger().set_timestamp(1_700_000_000);
    crate::test_helpers::record_delivery_timelocked(&env, &client, &admin, id);

    let escrow = client.get_escrow(&id);
    env.ledger()
        .set_timestamp(escrow.delivered_at.unwrap() + 172_801);
    client.auto_release(&id);

    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Completed);
    assert_eq!(get_balance(&env, &token, &seller), 980);
    assert_eq!(get_balance(&env, &token, &fee_collector), 0);
    assert_eq!(get_balance(&env, &token, &contract_id), 20);
}

#[test]
fn test_fund_non_pending_escrow_fails() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);
    mint_tokens(&env, &token, &buyer, 1000);
    let payees = single_payee(&env, &seller);
    let id = client.create_escrow(
        &payees,
        &None::<Address>,
        &resolver,
        &token,
        &100_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);
    let res = client.try_fund_escrow(&id, &buyer);
    assert!(matches!(res, Err(Ok(ContractError::InvalidState))));
}

#[test]
fn test_auto_release_before_window_fails() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);
    mint_tokens(&env, &token, &buyer, 1000);
    let payees = single_payee(&env, &seller);
    let id = client.create_escrow(
        &payees,
        &None::<Address>,
        &resolver,
        &token,
        &100_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);
    client.mark_shipped(
        &seller,
        &id,
        &soroban_sdk::String::from_str(&env, "TRACK-AUTO-2"),
    );
    env.ledger().set_timestamp(1_700_000_000);
    crate::test_helpers::record_delivery_timelocked(&env, &client, &admin, id);
    let escrow = client.get_escrow(&id);
    env.ledger().set_timestamp(escrow.delivered_at.unwrap() + 1);
    let res = client.try_auto_release(&id);
    assert!(matches!(
        res,
        Err(Ok(ContractError::ShippingWindowNotElapsed))
    ));
}

#[test]
fn test_raise_dispute_only_once() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);
    mint_tokens(&env, &token, &buyer, 1000);
    let mut payees_66 = Vec::new(&env);
    payees_66.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_66_val = payees_66.into_val(&env);
    let id = client.create_escrow(
        &payees_66_val,
        &None::<Address>,
        &resolver,
        &token,
        &100_i128,
        &0_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);
    client.mark_shipped(
        &seller,
        &id,
        &soroban_sdk::String::from_str(&env, "TRACK-DISPUTE-3"),
    );
    client.raise_dispute(
        &buyer,
        &id,
        &Symbol::new(&env, "OTHER"),
        &soroban_sdk::Bytes::from_slice(&env, b"desc"),
        &BytesN::from_array(&env, &[1u8; 32]),
    );
    let res = client.try_raise_dispute(
        &buyer,
        &id,
        &Symbol::new(&env, "OTHER"),
        &soroban_sdk::Bytes::from_slice(&env, b"desc"),
        &BytesN::from_array(&env, &[1u8; 32]),
    );
    assert!(matches!(res, Err(Ok(ContractError::InvalidState))));
}

#[test]
fn test_multiple_escrows() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);
    mint_tokens(&env, &token, &buyer, 2000);
    let mut payees_67 = Vec::new(&env);
    payees_67.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_67_val = payees_67.into_val(&env);
    let id1 = client.create_escrow(
        &payees_67_val,
        &None::<Address>,
        &resolver,
        &token,
        &100_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    let mut payees_68 = Vec::new(&env);
    payees_68.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_68_val = payees_68.into_val(&env);
    let id2 = client.create_escrow(
        &payees_68_val,
        &None::<Address>,
        &resolver,
        &token,
        &200_i128,
        &200_u32,
        &0_u32,
        &7200_u64,
        &None::<SorobanString>,
    );
    assert_eq!(id1, 1u64);
    assert_eq!(id2, 2u64);
}

#[test]
fn test_create_escrow_with_non_usdc_token() {
    let (env, admin, seller, _buyer, resolver, _token, fee_collector) = setup_env();
    let (alt_token, _) = register_alt_token(&env);
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);
    let mut payees_69 = Vec::new(&env);
    payees_69.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_69_val = payees_69.into_val(&env);
    let id = client.create_escrow(
        &payees_69_val,
        &None::<Address>,
        &resolver,
        &alt_token,
        &500_i128,
        &0_u32,
        &0_u32,
        &7200_u64,
        &None::<SorobanString>,
    );
    assert_eq!(id, 1u64);

    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.token, alt_token);
    assert_eq!(escrow.amount, 500);
    assert_eq!(escrow.shipping_window, 7200);
    assert_eq!(escrow.state, EscrowState::Pending);
    assert!(escrow.buyer.is_none());
}

#[test]
fn test_fund_and_confirm_delivery_with_non_usdc_token() {
    let (env, admin, seller, buyer, resolver, _token, fee_collector) = setup_env();
    let (alt_token, _) = register_alt_token(&env);
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);
    mint_tokens(&env, &alt_token, &buyer, 1000);
    let mut payees_70 = Vec::new(&env);
    payees_70.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_70_val = payees_70.into_val(&env);
    let id = client.create_escrow(
        &payees_70_val,
        &None::<Address>,
        &resolver,
        &alt_token,
        &300_i128,
        &100_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);

    client.mark_shipped(
        &seller,
        &id,
        &soroban_sdk::String::from_str(&env, "TRACK-SEP41"),
    );

    let escrow = client.get_escrow(&id);
    env.ledger().set_timestamp(escrow.dispute_deadline() + 1);
    client.confirm_delivery(&buyer, &id, &false);
    assert_eq!(get_balance(&env, &alt_token, &seller), 297);
    assert_eq!(get_balance(&env, &alt_token, &fee_collector), 0);
    assert_eq!(get_balance(&env, &alt_token, &contract_id), 3);
}

#[test]
fn test_dispute_resolved_to_seller_with_non_usdc_token() {
    let (env, admin, seller, buyer, resolver, _token, _fee_collector) = setup_env();
    let (alt_token, _) = register_alt_token(&env);
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &_fee_collector, &0_u32);

    mint_tokens(&env, &alt_token, &buyer, 1_000);

    let mut payees_71 = Vec::new(&env);
    payees_71.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_71_val = payees_71.into_val(&env);
    let id = client.create_escrow(
        &payees_71_val,
        &None::<Address>,
        &resolver,
        &alt_token,
        &400_i128,
        &0_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);
    client.mark_shipped(
        &seller,
        &id,
        &soroban_sdk::String::from_str(&env, "TRACK-SEP41-DISPUTE"),
    );
    client.raise_dispute(
        &buyer,
        &id,
        &Symbol::new(&env, "OTHER"),
        &soroban_sdk::Bytes::from_slice(&env, b"desc"),
        &BytesN::from_array(&env, &[1u8; 32]),
    );

    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Disputed);

    client.resolve_dispute(&resolver, &id, &ResolutionType::Release);
    env.ledger().set_timestamp(env.ledger().timestamp() + 86401);
    client.finalize_dispute(&resolver, &id);

    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Completed);
    assert_eq!(get_balance(&env, &alt_token, &seller), 400);
    assert_eq!(get_balance(&env, &alt_token, &contract_id), 0);
}

#[test]
fn test_dispute_refunded_to_buyer_with_non_usdc_token() {
    let (env, admin, seller, buyer, resolver, _token, _fee_collector) = setup_env();
    let (alt_token, _) = register_alt_token(&env);
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &_fee_collector, &0_u32);

    mint_tokens(&env, &alt_token, &buyer, 1_000);

    let mut payees_72 = Vec::new(&env);
    payees_72.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_72_val = payees_72.into_val(&env);
    let id = client.create_escrow(
        &payees_72_val,
        &None::<Address>,
        &resolver,
        &alt_token,
        &400_i128,
        &0_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);
    client.mark_shipped(
        &seller,
        &id,
        &soroban_sdk::String::from_str(&env, "TRACK-SEP41-REFUND"),
    );
    client.raise_dispute(
        &buyer,
        &id,
        &Symbol::new(&env, "OTHER"),
        &soroban_sdk::Bytes::from_slice(&env, b"desc"),
        &BytesN::from_array(&env, &[1u8; 32]),
    );
    client.resolve_dispute(&resolver, &id, &ResolutionType::Refund);
    env.ledger().set_timestamp(env.ledger().timestamp() + 86401);
    client.finalize_dispute(&resolver, &id);

    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Refunded);
    assert_eq!(get_balance(&env, &alt_token, &buyer), 1_000);
    assert_eq!(get_balance(&env, &alt_token, &seller), 0);
    assert_eq!(get_balance(&env, &alt_token, &contract_id), 0);
}

#[test]
fn test_auto_release_with_non_usdc_token() {
    let (env, admin, seller, buyer, resolver, _token, _fee_collector) = setup_env();
    let (alt_token, _) = register_alt_token(&env);
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &_fee_collector, &0_u32);

    mint_tokens(&env, &alt_token, &buyer, 1_000);

    let shipping_window: u64 = 86_400;
    let mut payees_73 = Vec::new(&env);
    payees_73.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_73_val = payees_73.into_val(&env);
    let id = client.create_escrow(
        &payees_73_val,
        &None::<Address>,
        &resolver,
        &alt_token,
        &250_i128,
        &0_u32,
        &0_u32,
        &shipping_window,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);
    client.mark_shipped(
        &seller,
        &id,
        &soroban_sdk::String::from_str(&env, "TRACK-SEP41-AUTO"),
    );
    env.ledger().set_timestamp(1_700_000_000);
    crate::test_helpers::record_delivery_timelocked(&env, &client, &admin, id);

    let escrow = client.get_escrow(&id);
    env.ledger()
        .set_timestamp(escrow.delivered_at.unwrap() + 172_801);

    client.auto_release(&id);

    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Completed);
    assert_eq!(get_balance(&env, &alt_token, &seller), 250);
    assert_eq!(get_balance(&env, &alt_token, &contract_id), 0);
}

#[test]
fn test_multi_asset_concurrent_escrows_different_tokens() {
    let (env, admin, seller, buyer_a, resolver, _token, _fee_collector) = setup_env();
    let buyer_b = Address::generate(&env);
    let (token_a, _admin_a) = register_alt_token(&env);
    let (token_b, _admin_b) = register_alt_token(&env);

    assert_ne!(token_a, token_b);

    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &_fee_collector, &0_u32);

    mint_tokens(&env, &token_a, &buyer_a, 1_000);
    mint_tokens(&env, &token_b, &buyer_b, 2_000);

    let mut payees_74 = Vec::new(&env);
    payees_74.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_74_val = payees_74.into_val(&env);
    let id1 = client.create_escrow(
        &payees_74_val,
        &None::<Address>,
        &resolver,
        &token_a,
        &150_i128,
        &0_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    let mut payees_75 = Vec::new(&env);
    payees_75.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_75_val = payees_75.into_val(&env);
    let id2 = client.create_escrow(
        &payees_75_val,
        &None::<Address>,
        &resolver,
        &token_b,
        &500_i128,
        &0_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );

    assert_eq!(id1, 1u64);
    assert_eq!(id2, 2u64);

    client.fund_escrow(&id1, &buyer_a);
    client.fund_escrow(&id2, &buyer_b);

    assert_eq!(get_balance(&env, &token_a, &buyer_a), 850);
    assert_eq!(get_balance(&env, &token_b, &buyer_b), 1_500);
    assert_eq!(get_balance(&env, &token_a, &contract_id), 150);
    assert_eq!(get_balance(&env, &token_b, &contract_id), 500);

    client.mark_shipped(&seller, &id2, &soroban_sdk::String::from_str(&env, "TRK-B"));

    // Raise dispute for id2 while still within its dispute window.
    client.raise_dispute(
        &buyer_b,
        &id2,
        &Symbol::new(&env, "OTHER"),
        &soroban_sdk::Bytes::from_slice(&env, b"desc"),
        &BytesN::from_array(&env, &[1u8; 32]),
    );
    client.resolve_dispute(&resolver, &id2, &ResolutionType::Refund);
    env.ledger().set_timestamp(env.ledger().timestamp() + 86401);
    client.finalize_dispute(&resolver, &id2);

    let escrow1 = client.get_escrow(&id1);
    let escrow2 = client.get_escrow(&id2);
    assert_eq!(escrow1.state, EscrowState::Funded);
    assert_eq!(escrow2.state, EscrowState::Refunded);

    assert_eq!(get_balance(&env, &token_a, &seller), 0);
    assert_eq!(get_balance(&env, &token_a, &contract_id), 150);

    assert_eq!(get_balance(&env, &token_b, &buyer_b), 2_000);
    assert_eq!(get_balance(&env, &token_b, &seller), 0);
    assert_eq!(get_balance(&env, &token_b, &contract_id), 0);
}

#[test]
fn test_sequential_escrows_same_non_usdc_token() {
    let (env, admin, seller, buyer, resolver, _token, _fee_collector) = setup_env();
    let (alt_token, _alt_admin) = register_alt_token(&env);

    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &_fee_collector, &0_u32);

    mint_tokens(&env, &alt_token, &buyer, 5_000);

    for (i, amount) in [100_i128, 200_i128, 300_i128].iter().enumerate() {
        let expected_id = (i as u64) + 1;
        let seller_val = seller.clone().into_val(&env);
        let id = client.create_escrow(
            &seller_val,
            &None::<Address>,
            &resolver,
            &alt_token,
            amount,
            &0_u32,
            &0_u32,
            &3600_u64,
            &None::<SorobanString>,
        );
        assert_eq!(id, expected_id);

        client.fund_escrow(&id, &buyer);
        client.mark_shipped(
            &seller,
            &id,
            &soroban_sdk::String::from_str(&env, "TRACK-SEQ"),
        );
        let escrow = client.get_escrow(&id);
        env.ledger().set_timestamp(escrow.dispute_deadline() + 1);
        client.confirm_delivery(&buyer, &id, &false);

        let escrow = client.get_escrow(&id);
        assert_eq!(escrow.state, EscrowState::Completed);
        assert_eq!(escrow.token, alt_token);
    }

    assert_eq!(get_balance(&env, &alt_token, &seller), 600);
    assert_eq!(get_balance(&env, &alt_token, &buyer), 4_400);
    assert_eq!(get_balance(&env, &alt_token, &contract_id), 0);
}

#[test]
fn test_zero_fee_no_collector_transfer() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);
    mint_tokens(&env, &token, &buyer, 1000);
    let mut payees_76 = Vec::new(&env);
    payees_76.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_76_val = payees_76.into_val(&env);
    let id = client.create_escrow(
        &payees_76_val,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &0_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);

    client.mark_shipped(
        &seller,
        &id,
        &soroban_sdk::String::from_str(&env, "TRACK-ZERO"),
    );

    let escrow = client.get_escrow(&id);
    env.ledger().set_timestamp(escrow.dispute_deadline() + 1);
    client.confirm_delivery(&buyer, &id, &false);
    assert_eq!(get_balance(&env, &token, &seller), 1000);
    assert_eq!(get_balance(&env, &token, &fee_collector), 0);
    assert_eq!(get_balance(&env, &token, &contract_id), 0);
}

#[test]
fn test_get_fee_config() {
    let (env, _, _, _, _, _, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    let admin = Address::generate(&env);
    client.initialize(&admin, &fee_collector, &0_u32);
    let config = client.get_fee_config();
    assert_eq!(config.protocol_fee_bps, 0);
    assert_eq!(config.arbitration_fee_bps, 0);
}

#[test]
fn test_fee_exceeds_max_bps_fails() {
    let (env, _, seller, _, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    let admin = Address::generate(&env);
    client.initialize(&admin, &fee_collector, &0_u32);
    let seller_val = seller.clone().into_val(&env);
    let res = client.try_create_escrow(
        &seller_val,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &301_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    assert!(matches!(res, Err(Ok(ContractError::FeeExceedsMax))));
}

#[test]
fn test_dispute_after_shipping_succeeds() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    mint_tokens(&env, &token, &buyer, 1000);

    let mut payees_77 = Vec::new(&env);
    payees_77.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_77_val = payees_77.into_val(&env);
    let id = client.create_escrow(
        &payees_77_val,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);
    client.mark_shipped(
        &seller,
        &id,
        &soroban_sdk::String::from_str(&env, "TRACK-DISPUTE-4"),
    );

    client.raise_dispute(
        &buyer,
        &id,
        &Symbol::new(&env, "OTHER"),
        &soroban_sdk::Bytes::from_slice(&env, b"desc"),
        &BytesN::from_array(&env, &[1u8; 32]),
    );

    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Disputed);
}

#[test]
fn test_dispute_requires_shipped_state() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    mint_tokens(&env, &token, &buyer, 1000);

    let mut payees_78 = Vec::new(&env);
    payees_78.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_78_val = payees_78.into_val(&env);
    let id = client.create_escrow(
        &payees_78_val,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);

    // After issue #200 fix, disputes can now be raised from Funded state
    let res = client.try_raise_dispute(
        &buyer,
        &id,
        &Symbol::new(&env, "OTHER"),
        &soroban_sdk::Bytes::from_slice(&env, b"desc"),
        &BytesN::from_array(&env, &[1u8; 32]),
    );
    // Should succeed now that Funded -> Disputed transition is allowed
    assert!(res.is_ok());

    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Disputed);
}

#[test]
fn test_auto_release_after_dispute_deadline() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &200_u32);
    client.set_protocol_fee(&admin, &200_u32);

    mint_tokens(&env, &token, &buyer, 1000);

    let mut payees_79 = Vec::new(&env);
    payees_79.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_79_val = payees_79.into_val(&env);
    let id = client.create_escrow(
        &payees_79_val,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);
    client.mark_shipped(
        &seller,
        &id,
        &soroban_sdk::String::from_str(&env, "TRACK-AUTO-3"),
    );
    env.ledger().set_timestamp(1_700_000_000);
    crate::test_helpers::record_delivery_timelocked(&env, &client, &admin, id);

    let escrow = client.get_escrow(&id);
    let delivered_at = escrow.delivered_at.unwrap();

    env.ledger().set_timestamp(delivered_at + 172_801);

    client.auto_release(&id);

    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Completed);
    assert_eq!(get_balance(&env, &token, &seller), 980);
    assert_eq!(get_balance(&env, &token, &fee_collector), 0);
    assert_eq!(get_balance(&env, &token, &contract_id), 20);
}

#[test]
fn test_fee_change_does_not_affect_funded_escrow() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    mint_tokens(&env, &token, &buyer, 1_000_000);

    let escrow_amount = 1_000_000_i128;
    let mut payees_80 = Vec::new(&env);
    payees_80.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_80_val = payees_80.into_val(&env);
    let escrow_id = client.create_escrow(
        &payees_80_val,
        &None::<Address>,
        &resolver,
        &token,
        &escrow_amount,
        &100_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&escrow_id, &buyer);

    client.mark_shipped(
        &seller,
        &escrow_id,
        &soroban_sdk::String::from_str(&env, "TRACK-FEE-SNAP"),
    );
    let escrow = client.get_escrow(&escrow_id);
    env.ledger().set_timestamp(escrow.dispute_deadline() + 1);
    client.confirm_delivery(&buyer, &escrow_id, &false);

    let escrow_state = client.get_escrow(&escrow_id);
    assert_eq!(escrow_state.fee_bps, 100);
    assert_eq!(get_balance(&env, &token, &seller), 990_000);
}

// ============================================================================
// Event Data Integrity Tests — Issue #91
// ============================================================================
//
// Capture emitted events, decode them, and verify every field to
// ensure zero data corruption across the event-logging pipeline.

#[test]
fn test_event_integrity_escrow_created() {
    let (env, admin, seller, _buyer, resolver, token, fee_collector) = setup_env();
    let cid = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &cid);
    client.initialize(&admin, &fee_collector, &0_u32);

    let mut payees_81 = Vec::new(&env);
    payees_81.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_81_val = payees_81.into_val(&env);
    let escrow_id = client.create_escrow(
        &payees_81_val,
        &None::<Address>,
        &resolver,
        &token,
        &500_i128,
        &150_u32,
        &0_u32,
        &7200_u64,
        &None::<SorobanString>,
    );

    assert!(has_event::<EscrowCreated, _>(&env, &cid, "Escrow", |ev| {
        ev.escrow_id == escrow_id
            && ev.seller == seller
            && ev.resolver == resolver
            && ev.token == token
            && ev.amount == 500
            && ev.fee_bps == 150
            && ev.shipping_window == 7200
    }));
}

#[test]
fn test_event_integrity_escrow_funded() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let cid = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &cid);
    client.initialize(&admin, &fee_collector, &0_u32);
    mint_tokens(&env, &token, &buyer, 1000);

    let mut payees_82 = Vec::new(&env);
    payees_82.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_82_val = payees_82.into_val(&env);
    let escrow_id = client.create_escrow(
        &payees_82_val,
        &None::<Address>,
        &resolver,
        &token,
        &500_i128,
        &150_u32,
        &0_u32,
        &7200_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&escrow_id, &buyer);

    assert!(has_event::<EscrowFunded, _>(&env, &cid, "Escrow", |ev| {
        ev.escrow_id == escrow_id && ev.buyer == buyer && ev.amount == 500
    }));
}

#[test]
fn test_event_integrity_escrow_completed_via_confirm_delivery() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let cid = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &cid);
    client.initialize(&admin, &fee_collector, &0_u32);
    mint_tokens(&env, &token, &buyer, 1000);

    let mut payees_83 = Vec::new(&env);
    payees_83.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_83_val = payees_83.into_val(&env);
    let escrow_id = client.create_escrow(
        &payees_83_val,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&escrow_id, &buyer);
    client.mark_shipped(
        &seller,
        &escrow_id,
        &soroban_sdk::String::from_str(&env, "TRK-EVT-CD"),
    );

    let escrow = client.get_escrow(&escrow_id);
    env.ledger().set_timestamp(escrow.dispute_deadline() + 1);
    client.confirm_delivery(&buyer, &escrow_id, &false);

    assert!(has_event::<EscrowCompleted, _>(
        &env,
        &cid,
        "Escrow",
        |ev| {
            ev.escrow_id == escrow_id
                && ev.recipient == seller
                && ev.amount > 0
                && ev.fee_bps == 200
        }
    ));
}

/// Issue #1064: `EscrowCompleted.amount` is the pre-fee gross amount, so the
/// event must not be interpreted as the recipient's net payout.
#[test]
fn test_escrow_completed_event_amount_is_gross_of_protocol_fee() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let cid = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &cid);
    client.initialize(&admin, &fee_collector, &0_u32);
    mint_tokens(&env, &token, &buyer, 1_000);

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
        &token,
        &1_000_i128,
        &300_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&escrow_id, &buyer);
    client.mark_shipped(
        &seller,
        &escrow_id,
        &soroban_sdk::String::from_str(&env, "TRK-EVT-GROSS"),
    );

    let escrow = client.get_escrow(&escrow_id);
    env.ledger().set_timestamp(escrow.dispute_deadline() + 1);
    client.confirm_delivery(&buyer, &escrow_id, &false);

    let (fee, net) = crate::helpers::payout::calculate_protocol_fee(1_000, 300).unwrap();
    assert_eq!((fee, net), (30, 970));

    assert!(has_event::<EscrowCompleted, _>(
        &env,
        &cid,
        "Escrow",
        |ev| {
            // `amount` remains the gross principal; `fee_bps` lets consumers
            // derive the same net that was actually transferred.
            ev.escrow_id == escrow_id
                && ev.amount == 1_000
                && ev.fee_bps == 300
                && crate::helpers::payout::calculate_protocol_fee(ev.amount, ev.fee_bps).unwrap()
                    == (fee, net)
        }
    ));

    assert_eq!(get_balance(&env, &token, &seller), net);
    // The protocol fee is credited to the accumulated-fee ledger and stays in
    // the contract until the fee collector claims it.
    assert_eq!(get_balance(&env, &token, &fee_collector), 0);
    assert_eq!(get_balance(&env, &token, &cid), fee);
    assert_eq!(client.get_accumulated_fees(&token), fee);
}

/// Issue #1064: `DisputeResolved.amount` is gross of the platform and protocol
/// fees settled at finalization, and gross of the arbitration/resolver fees
/// already paid at resolution time.
#[test]
fn test_dispute_resolved_event_amount_is_gross_of_final_fees() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let cid = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &cid);
    // 5% arbitration fee so the resolved event carries a non-zero component.
    client.initialize(&admin, &fee_collector, &500_u32);
    mint_tokens(&env, &token, &buyer, 1_000);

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
        &token,
        &1_000_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&escrow_id, &buyer);
    client.mark_shipped(
        &seller,
        &escrow_id,
        &soroban_sdk::String::from_str(&env, "TRK-EVT-DISPUTE-GROSS"),
    );
    client.raise_dispute(
        &buyer,
        &escrow_id,
        &Symbol::new(&env, "OTHER"),
        &soroban_sdk::Bytes::from_slice(&env, b"desc"),
        &BytesN::from_array(&env, &[1u8; 32]),
    );
    client.resolve_dispute(&resolver, &escrow_id, &ResolutionType::Release);
    env.ledger().set_timestamp(env.ledger().timestamp() + 86401);
    client.finalize_dispute(&resolver, &escrow_id);

    assert!(has_event::<DisputeResolved, _>(
        &env,
        &cid,
        "Dispute",
        |ev| {
            ev.escrow_id == escrow_id
                // 1_000 - 50 arbitration fee = 950, before platform/protocol fees.
                && ev.amount == 950
                && ev.arbitration_fee == 50
                && ev.resolver_fee == 0
                && ev.platform_fee == 0
        }
    ));

    // Recipient receives 950 - 20 protocol fee; the collector receives the
    // 50 arbitration fee plus the 20 protocol fee.
    assert_eq!(get_balance(&env, &token, &seller), 930);
    assert_eq!(get_balance(&env, &token, &fee_collector), 50);
    assert_eq!(get_balance(&env, &token, &cid), 20);
}

#[test]
fn test_event_integrity_dispute_raised() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let cid = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &cid);
    client.initialize(&admin, &fee_collector, &0_u32);
    mint_tokens(&env, &token, &buyer, 1000);

    let mut payees_84 = Vec::new(&env);
    payees_84.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_84_val = payees_84.into_val(&env);
    let escrow_id = client.create_escrow(
        &payees_84_val,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&escrow_id, &buyer);
    client.mark_shipped(
        &seller,
        &escrow_id,
        &soroban_sdk::String::from_str(&env, "TRK-EVT-DR"),
    );

    let evidence = BytesN::from_array(&env, &[42u8; 32]);
    client.raise_dispute(
        &buyer,
        &escrow_id,
        &Symbol::new(&env, "ITEM_NOT_RECEIVED"),
        &soroban_sdk::Bytes::from_slice(&env, b"Item never arrived"),
        &evidence,
    );

    assert!(has_event::<DisputeRaised, _>(&env, &cid, "Dispute", |ev| {
        ev.escrow_id == escrow_id && ev.buyer == buyer && ev.evidence_hash == evidence
    }));
}

#[test]
fn test_event_integrity_dispute_resolved_release_to_seller() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let cid = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &cid);
    // Non-zero arbitration fee (5%) so the resolved event must carry it.
    client.initialize(&admin, &fee_collector, &500_u32);
    mint_tokens(&env, &token, &buyer, 1000);

    let mut payees_85 = Vec::new(&env);
    payees_85.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_85_val = payees_85.into_val(&env);
    let escrow_id = client.create_escrow(
        &payees_85_val,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &200_u32,
        &300_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&escrow_id, &buyer);
    client.mark_shipped(
        &seller,
        &escrow_id,
        &soroban_sdk::String::from_str(&env, "TRK-EVT-RES"),
    );
    client.raise_dispute(
        &buyer,
        &escrow_id,
        &Symbol::new(&env, "OTHER"),
        &soroban_sdk::Bytes::from_slice(&env, b"desc"),
        &BytesN::from_array(&env, &[1u8; 32]),
    );
    client.resolve_dispute(&resolver, &escrow_id, &ResolutionType::Release);
    env.ledger().set_timestamp(env.ledger().timestamp() + 86401);
    client.finalize_dispute(&resolver, &escrow_id);

    // arbitration_fee = 5% of 1000 = 50, resolver_fee = 3% of 1000 = 30.
    assert!(has_event::<DisputeResolved, _>(
        &env,
        &cid,
        "Dispute",
        |ev| {
            ev.escrow_id == escrow_id
                && ev.resolution == ResolutionType::Release
                && ev.arbitration_fee == 50
                && ev.resolver_fee == 30
        }
    ));
}

#[test]
fn test_event_integrity_dispute_resolved_refund_buyer() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let cid = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &cid);
    // Non-zero arbitration fee (5%) so the resolved event must carry it.
    client.initialize(&admin, &fee_collector, &500_u32);
    mint_tokens(&env, &token, &buyer, 1000);

    let mut payees_86 = Vec::new(&env);
    payees_86.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_86_val = payees_86.into_val(&env);
    let escrow_id = client.create_escrow(
        &payees_86_val,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &200_u32,
        &300_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&escrow_id, &buyer);
    client.mark_shipped(
        &seller,
        &escrow_id,
        &soroban_sdk::String::from_str(&env, "TRK-EVT-REF"),
    );
    client.raise_dispute(
        &buyer,
        &escrow_id,
        &Symbol::new(&env, "OTHER"),
        &soroban_sdk::Bytes::from_slice(&env, b"desc"),
        &BytesN::from_array(&env, &[1u8; 32]),
    );
    client.resolve_dispute(&resolver, &escrow_id, &ResolutionType::Refund);
    env.ledger().set_timestamp(env.ledger().timestamp() + 86401);
    client.finalize_dispute(&resolver, &escrow_id);

    // arbitration_fee = 5% of 1000 = 50, resolver_fee = 3% of 1000 = 30.
    assert!(has_event::<DisputeResolved, _>(
        &env,
        &cid,
        "Dispute",
        |ev| {
            ev.escrow_id == escrow_id
                && ev.resolution == ResolutionType::Refund
                && ev.arbitration_fee == 50
                && ev.resolver_fee == 30
        }
    ));
}

#[test]
fn test_event_integrity_auto_released() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let cid = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &cid);
    client.initialize(&admin, &fee_collector, &0_u32);
    mint_tokens(&env, &token, &buyer, 1000);

    let mut payees_87 = Vec::new(&env);
    payees_87.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_87_val = payees_87.into_val(&env);
    let escrow_id = client.create_escrow(
        &payees_87_val,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&escrow_id, &buyer);
    client.mark_shipped(
        &seller,
        &escrow_id,
        &soroban_sdk::String::from_str(&env, "TRK-EVT-AR"),
    );
    env.ledger().set_timestamp(1_700_000_000);
    crate::test_helpers::record_delivery_timelocked(&env, &client, &admin, escrow_id);

    let escrow = client.get_escrow(&escrow_id);
    env.ledger()
        .set_timestamp(escrow.delivered_at.unwrap() + 172_801);
    client.auto_release(&escrow_id);

    assert!(has_event::<AutoReleased, _>(&env, &cid, "Escrow", |ev| {
        ev.escrow_id == escrow_id && ev.seller == seller && ev.amount == 1000 && ev.fee_bps == 200
    }));
}

#[test]
fn test_event_integrity_full_lifecycle_all_events_decoded() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let cid = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &cid);
    client.initialize(&admin, &fee_collector, &0_u32);
    mint_tokens(&env, &token, &buyer, 2000);

    let mut payees_88 = Vec::new(&env);
    payees_88.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_88_val = payees_88.into_val(&env);
    let id1 = client.create_escrow(
        &payees_88_val,
        &None::<Address>,
        &resolver,
        &token,
        &500_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    assert!(has_event::<EscrowCreated, _>(&env, &cid, "Escrow", |ev| {
        ev.escrow_id == id1 && ev.seller == seller
    }));

    let mut payees_89 = Vec::new(&env);
    payees_89.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_89_val = payees_89.into_val(&env);
    let id2 = client.create_escrow(
        &payees_89_val,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &200_u32,
        &0_u32,
        &7200_u64,
        &None::<SorobanString>,
    );
    assert!(has_event::<EscrowCreated, _>(&env, &cid, "Escrow", |ev| {
        ev.escrow_id == id2
    }));

    client.fund_escrow(&id1, &buyer);
    assert!(has_event::<EscrowFunded, _>(&env, &cid, "Escrow", |ev| {
        ev.escrow_id == id1 && ev.buyer == buyer
    }));

    client.mark_shipped(
        &seller,
        &id1,
        &soroban_sdk::String::from_str(&env, "TRK-LIFE-1"),
    );
    let escrow1 = client.get_escrow(&id1);
    env.ledger().set_timestamp(escrow1.dispute_deadline() + 1);
    client.confirm_delivery(&buyer, &id1, &false);
    assert!(has_event::<EscrowCompleted, _>(
        &env,
        &cid,
        "Escrow",
        |ev| { ev.escrow_id == id1 }
    ));

    client.fund_escrow(&id2, &buyer);
    assert!(has_event::<EscrowFunded, _>(&env, &cid, "Escrow", |ev| {
        ev.escrow_id == id2
    }));

    client.mark_shipped(
        &seller,
        &id2,
        &soroban_sdk::String::from_str(&env, "TRK-LIFE-2"),
    );
    client.raise_dispute(
        &buyer,
        &id2,
        &Symbol::new(&env, "OTHER"),
        &soroban_sdk::Bytes::from_slice(&env, b"desc"),
        &BytesN::from_array(&env, &[1u8; 32]),
    );
    assert!(has_event::<DisputeRaised, _>(&env, &cid, "Dispute", |ev| {
        ev.escrow_id == id2
    }));

    client.resolve_dispute(&resolver, &id2, &ResolutionType::Refund);
    assert!(has_event::<DisputePendingFinalization, _>(
        &env,
        &cid,
        "Dispute",
        |ev| { ev.escrow_id == id2 }
    ));
    env.ledger().set_timestamp(env.ledger().timestamp() + 86401);
    client.finalize_dispute(&resolver, &id2);
    assert!(has_event::<DisputeResolved, _>(
        &env,
        &cid,
        "Dispute",
        |ev| { ev.escrow_id == id2 && ev.resolution == ResolutionType::Refund }
    ));
}

// ---------------------------------------------------------------------------
// cancel_escrow tests — Issue #89
// ---------------------------------------------------------------------------

#[test]
fn test_cancel_escrow_by_buyer_refunds_full_amount() {
    let (env, admin, seller, buyer, resolver, token, fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    mint_tokens(&env, &token, &buyer, 1000);

    let mut payees_90 = Vec::new(&env);
    payees_90.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_90_val = payees_90.into_val(&env);
    let id = client.create_escrow(
        &payees_90_val,
        &None::<Address>,
        &resolver,
        &token,
        &500_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);

    assert_eq!(get_balance(&env, &token, &buyer), 500);
    assert_eq!(get_balance(&env, &token, &contract_id), 500);

    client.cancel_escrow(&buyer, &id);

    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Refunded);

    assert_eq!(get_balance(&env, &token, &buyer), 1000);
    assert_eq!(get_balance(&env, &token, &contract_id), 0);
    assert_eq!(get_balance(&env, &token, &seller), 0);
    assert_eq!(get_balance(&env, &token, &fee_collector), 0);
}

#[test]
fn test_cancel_escrow_state_transitions_correctly() {
    let (env, admin, seller, buyer, resolver, token, _fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &_fee_collector, &0_u32);

    mint_tokens(&env, &token, &buyer, 1000);

    let mut payees_91 = Vec::new(&env);
    payees_91.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_91_val = payees_91.into_val(&env);
    let id = client.create_escrow(
        &payees_91_val,
        &None::<Address>,
        &resolver,
        &token,
        &300_i128,
        &100_u32,
        &0_u32,
        &7200_u64,
        &None::<SorobanString>,
    );
    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Pending);
    assert!(escrow.buyer.is_none());

    client.fund_escrow(&id, &buyer);
    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Funded);
    assert_eq!(escrow.buyer, Some(buyer.clone()));

    client.cancel_escrow(&buyer, &id);
    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Refunded);
    assert_eq!(escrow.buyer, Some(buyer));
}

#[test]
fn test_cancel_escrow_pending_escrow_by_seller_succeeds() {
    let (env, admin, seller, _buyer, resolver, token, _fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &_fee_collector, &0_u32);

    let mut payees_92 = Vec::new(&env);
    payees_92.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_92_val = payees_92.into_val(&env);
    let id = client.create_escrow(
        &payees_92_val,
        &None::<Address>,
        &resolver,
        &token,
        &500_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.cancel_escrow(&seller, &id);
    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.state, EscrowState::Canceled);
}

#[test]
fn test_cancel_escrow_completed_escrow_fails() {
    let (env, admin, seller, buyer, resolver, token, _fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &_fee_collector, &0_u32);

    mint_tokens(&env, &token, &buyer, 1000);

    let mut payees_93 = Vec::new(&env);
    payees_93.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_93_val = payees_93.into_val(&env);
    let id = client.create_escrow(
        &payees_93_val,
        &None::<Address>,
        &resolver,
        &token,
        &1000_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);
    client.mark_shipped(&seller, &id, &SorobanString::from_str(&env, "TRK-CANCEL"));
    let escrow = client.get_escrow(&id);
    env.ledger().set_timestamp(escrow.dispute_deadline() + 1);
    client.confirm_delivery(&buyer, &id, &false);

    // Cancelling a Completed escrow now gets the dedicated code (was InvalidState).
    let res = client.try_cancel_escrow(&buyer, &id);
    assert!(matches!(
        res,
        Err(Ok(ContractError::EscrowAlreadyCompleted))
    ));
}

#[test]
fn test_cancel_escrow_already_cancelled_fails() {
    let (env, admin, seller, buyer, resolver, token, _fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &_fee_collector, &0_u32);

    mint_tokens(&env, &token, &buyer, 1000);

    let mut payees_94 = Vec::new(&env);
    payees_94.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_94_val = payees_94.into_val(&env);
    let id = client.create_escrow(
        &payees_94_val,
        &None::<Address>,
        &resolver,
        &token,
        &500_i128,
        &200_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);
    client.cancel_escrow(&buyer, &id);

    // Buyer-cancelling a Funded escrow refunds it, so the second cancel now
    // sees a Refunded escrow and gets the dedicated code (was InvalidState).
    let res = client.try_cancel_escrow(&buyer, &id);
    assert!(matches!(res, Err(Ok(ContractError::EscrowAlreadyRefunded))));
}

#[test]
fn test_cancel_escrow_with_zero_fee() {
    let (env, admin, seller, buyer, resolver, token, _fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &_fee_collector, &0_u32);

    mint_tokens(&env, &token, &buyer, 500);

    let mut payees_95 = Vec::new(&env);
    payees_95.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_95_val = payees_95.into_val(&env);
    let id = client.create_escrow(
        &payees_95_val,
        &None::<Address>,
        &resolver,
        &token,
        &500_i128,
        &0_u32,
        &0_u32,
        &3600_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);
    client.cancel_escrow(&buyer, &id);

    let escrow = client.get_escrow(&id);
    // Buyer cancellation always results in Refunded, even with zero fee_bps.
    assert_eq!(escrow.state, EscrowState::Refunded);

    assert_eq!(get_balance(&env, &token, &buyer), 500);
    assert_eq!(get_balance(&env, &token, &contract_id), 0);
}

#[test]
fn test_cancel_escrow_preserves_escrow_metadata() {
    let (env, admin, seller, buyer, resolver, token, _fee_collector) = setup_env();
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &_fee_collector, &0_u32);

    mint_tokens(&env, &token, &buyer, 2000);

    let mut payees_96 = Vec::new(&env);
    payees_96.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_96_val = payees_96.into_val(&env);
    let id = client.create_escrow(
        &payees_96_val,
        &None::<Address>,
        &resolver,
        &token,
        &1500_i128,
        &250_u32,
        &0_u32,
        &86400_u64,
        &None::<SorobanString>,
    );
    client.fund_escrow(&id, &buyer);
    // Buyer cancels the funded escrow; seller can no longer cancel once funded.
    client.cancel_escrow(&buyer, &id);

    let escrow = client.get_escrow(&id);
    assert_eq!(escrow.payees.get(0).unwrap().address, seller);
    assert_eq!(escrow.buyer, Some(buyer));
    assert_eq!(escrow.resolvers, ResolverSet::Single(resolver.clone()));
    assert_eq!(escrow.token, token);
    assert_eq!(escrow.amount, 1500);
    assert_eq!(escrow.fee_bps, 250);
    assert_eq!(escrow.shipping_window, 86400);
    // Buyer cancellation of a funded escrow always results in Refunded state.
    assert_eq!(escrow.state, EscrowState::Refunded);
}
