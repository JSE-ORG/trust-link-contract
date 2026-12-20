#![cfg(test)]
#![allow(dead_code)]

use crate::{Escrow, EscrowClient, Payee};
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token, Address, Env, IntoVal, Vec,
};

pub fn setup_contract(env: &Env) -> (Address, EscrowClient<'_>, Address, Address) {
    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(env, &contract_id);
    let admin = Address::generate(env);
    let fee_collector = Address::generate(env);
    client.initialize(&admin, &fee_collector, &0_u32);
    (contract_id, client, admin, fee_collector)
}

/// SDK test asset with minting, balances, and account transfer authorization.
pub struct MockToken {
    pub address: Address,
    pub admin: token::StellarAssetClient<'static>,
    pub token: token::TokenClient<'static>,
}

pub fn create_mock_token(env: &Env, admin: &Address) -> MockToken {
    let address = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    MockToken {
        admin: token::StellarAssetClient::new(env, &address),
        token: token::TokenClient::new(env, &address),
        address,
    }
}

pub fn mint_token(env: &Env, token: &Address, to: &Address, amount: i128) {
    token::StellarAssetClient::new(env, token).mint(to, &amount);
}

pub fn advance_time(env: &Env, seconds: u64) {
    env.ledger()
        .set_timestamp(env.ledger().timestamp() + seconds);
}

pub fn create_funded_escrow(
    env: &Env,
    client: &EscrowClient,
    seller: &Address,
    buyer: &Address,
    resolver: &Address,
    token: &Address,
    amount: i128,
    fee_bps: u32,
    shipping_window: u64,
) -> u64 {
    mint_token(env, token, buyer, amount);
    let mut payees = Vec::new(env);
    payees.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let payees_val = payees.into_val(env);
    let id = client.create_escrow_8(
        &payees_val,
        &None::<Address>,
        resolver,
        token,
        &amount,
        &fee_bps,
        &shipping_window,
    );
    client.fund_escrow(&id, buyer);
    id
}

pub fn record_delivery_timelocked(
    env: &Env,
    client: &EscrowClient,
    admin: &Address,
    escrow_id: u64,
) {
    client.propose_record_delivery(admin, &escrow_id);
    advance_time(env, crate::DELIVERY_TIMELOCK);
    client.record_delivery(admin, &escrow_id);
}
