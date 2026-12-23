#![cfg(test)]

use crate::{ContractError, Escrow, EscrowClient, EscrowState, Payee};
use soroban_sdk::{
    testutils::{Address as _, Events as _, Ledger as _},
    token, Address, Env, IntoVal, String as SorobanString, Symbol, TryFromVal, Val,
};

fn setup(env: &Env) -> (EscrowClient<'static>, Address, Address, Address, Address) {
    let admin = Address::generate(env);
    let seller = Address::generate(env);
    let resolver = Address::generate(env);
    let token = env
        .register_stellar_asset_contract_v2(Address::generate(env))
        .address();
    let fee_collector = Address::generate(env);

    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    (client, seller, resolver, token, admin)
}

fn single_payee(env: &Env, address: &Address) -> soroban_sdk::Vec<Payee> {
    let mut payees = soroban_sdk::Vec::new(env);
    payees.push_back(Payee {
        address: address.clone(),
        bps: 10_000,
    });
    payees
}

#[test]
fn state_history_records_refund_transitions_with_timestamps() {
    let env = Env::default();
    env.mock_all_auths();
    let (client, seller, resolver, token, _admin) = setup(&env);
    let buyer = Address::generate(&env);
    let amount = 1_000_i128;
    token::StellarAssetClient::new(&env, &token).mint(&buyer, &amount);

    env.ledger().set_timestamp(100);
    let payees = single_payee(&env, &seller);
    let payees_val = payees.into_val(&env);
    let escrow_id = client.create_escrow_8(
        &payees_val,
        &Some(buyer.clone()),
        &resolver,
        &token,
        &amount,
        &0_u32,
        &3_600_u64,
    );

    env.ledger().set_timestamp(200);
    client.fund_escrow(&escrow_id, &buyer);

    env.ledger().set_timestamp(300);
    client.request_refund(&buyer, &escrow_id);

    env.ledger().set_timestamp(400);
    client.approve_refund(&seller, &escrow_id);

    let history = client.get_state_history(&escrow_id);
    assert_eq!(history.len(), 4);
    assert_eq!(history.get(0).unwrap(), (EscrowState::Pending, 100));
    assert_eq!(history.get(1).unwrap(), (EscrowState::Funded, 200));
    assert_eq!(history.get(2).unwrap(), (EscrowState::RefundRequested, 300));
    assert_eq!(history.get(3).unwrap(), (EscrowState::Refunded, 400));
}

#[test]
fn state_history_ignores_non_state_updates() {
    let env = Env::default();
    env.mock_all_auths();
    let (client, seller, resolver, token, admin) = setup(&env);
    let buyer = Address::generate(&env);
    let amount = 1_000_i128;
    token::StellarAssetClient::new(&env, &token).mint(&buyer, &amount);

    env.ledger().set_timestamp(1_000);
    let payees = single_payee(&env, &seller);
    let payees_val = payees.into_val(&env);
    let escrow_id = client.create_escrow_8(
        &payees_val,
        &Some(buyer.clone()),
        &resolver,
        &token,
        &amount,
        &0_u32,
        &3_600_u64,
    );

    env.ledger().set_timestamp(1_100);
    client.fund_escrow(&escrow_id, &buyer);

    env.ledger().set_timestamp(1_200);
    client.mark_shipped(
        &seller,
        &escrow_id,
        &SorobanString::from_str(&env, "TRACK-HISTORY-002"),
    );

    env.ledger().set_timestamp(1_300);
    crate::test_helpers::record_delivery_timelocked(&env, &client, &admin, escrow_id);

    let history = client.get_state_history(&escrow_id);
    assert_eq!(history.len(), 3);
    assert_eq!(history.get(0).unwrap(), (EscrowState::Pending, 1_000));
    assert_eq!(history.get(1).unwrap(), (EscrowState::Funded, 1_100));
    assert_eq!(history.get(2).unwrap(), (EscrowState::Shipped, 1_200));
}

#[test]
fn state_history_rejects_unknown_escrow() {
    let env = Env::default();
    env.mock_all_auths();
    let (client, _seller, _resolver, _token, _admin) = setup(&env);

    assert_eq!(
        client.try_get_state_history(&99_u64),
        Err(Ok(ContractError::EscrowNotFound))
    );
}

#[test]
fn fresh_escrow_history_is_non_empty_and_starts_with_pending() {
    let env = Env::default();
    env.mock_all_auths();
    let (client, seller, resolver, token, _admin) = setup(&env);

    env.ledger().set_timestamp(500);
    let payees = single_payee(&env, &seller);
    let payees_val = payees.into_val(&env);
    let escrow_id = client.create_escrow_8(
        &payees_val,
        &None::<Address>,
        &resolver,
        &token,
        &1_000_i128,
        &0_u32,
        &3_600_u64,
    );

    // Missing escrow is an error, never an empty history.
    assert_eq!(
        client.try_get_state_history(&(escrow_id + 1)),
        Err(Ok(ContractError::EscrowNotFound))
    );

    // Existing escrow always has at least the initial Pending entry.
    let history = client.get_state_history(&escrow_id);
    assert!(!history.is_empty());
    assert_eq!(history.len(), 1);
    assert_eq!(history.get(0).unwrap(), (EscrowState::Pending, 500));
}

#[test]
fn state_history_prunes_oldest_entries_beyond_cap() {
    let env = Env::default();
    env.mock_all_auths();
    let (client, seller, resolver, token, _admin) = setup(&env);
    let buyer = Address::generate(&env);
    let amount = 1_000_i128;
    token::StellarAssetClient::new(&env, &token).mint(&buyer, &amount);

    let payees = single_payee(&env, &seller);
    let payees_val = payees.into_val(&env);
    let escrow_id = client.create_escrow_8(
        &payees_val,
        &Some(buyer.clone()),
        &resolver,
        &token,
        &amount,
        &0_u32,
        &3_600_u64,
    );

    // Push far more than MAX_STATE_HISTORY_ENTRIES (50) transitions directly,
    // alternating between two states, to simulate a high-churn escrow.
    env.as_contract(&client.address, || {
        for i in 0..80u32 {
            let state = if i % 2 == 0 {
                EscrowState::Disputed
            } else {
                EscrowState::PendingFinalization
            };
            assert_eq!(
                crate::internal::append_state_history(&env, escrow_id, &state),
                i + 1
            );
        }
    });

    let history = client.get_state_history(&escrow_id);
    // 1 (creation) + 80 appended, capped at MAX_STATE_HISTORY_ENTRIES.
    assert_eq!(history.len(), crate::MAX_STATE_HISTORY_ENTRIES);
    // Oldest entries (including the initial Pending) must have been pruned.
    let oldest = history.get(0).unwrap();
    assert_ne!(oldest.0, EscrowState::Pending);
    // The most recent entry reflects the final appended transition.
    let newest = history.get(history.len() - 1).unwrap();
    assert_eq!(newest.0, EscrowState::PendingFinalization);
}

pub(crate) fn event_payload<T: TryFromVal<Env, Val>>(
    env: &Env,
    contract_id: &Address,
    category: Symbol,
    action: Symbol,
) -> T {
    let emitted = env.events().all().filter_by_contract(contract_id);
    emitted
        .events()
        .iter()
        .find_map(|event| {
            let soroban_sdk::xdr::ContractEventBody::V0(body) = &event.body;
            let [first, second] = body.topics.as_slice() else {
                return None;
            };
            if Symbol::try_from_val(env, first).ok()? != category
                || Symbol::try_from_val(env, second).ok()? != action
            {
                return None;
            }
            let data = Val::try_from_val(env, &body.data).ok()?;
            T::try_from_val(env, &data).ok()
        })
        .expect("matching event was published")
}

pub(crate) fn transition_index(
    env: &Env,
    contract_id: &Address,
    category: Symbol,
    action: Symbol,
) -> u32 {
    let payload: soroban_sdk::Map<Symbol, Val> = event_payload(env, contract_id, category, action);
    let index = payload.get(Symbol::new(env, "transition_index")).unwrap();
    u32::try_from_val(env, &index).unwrap()
}

#[test]
fn lifecycle_event_indexes_order_transitions_at_the_same_timestamp() {
    use soroban_sdk::symbol_short;

    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_timestamp(1_000);
    let (client, seller, resolver, token, _) = setup(&env);
    let buyer = Address::generate(&env);
    let amount = 1_000_i128;
    token::StellarAssetClient::new(&env, &token).mint(&buyer, &amount);

    let id = client.create_escrow_8(
        &single_payee(&env, &seller).into_val(&env),
        &Some(buyer.clone()),
        &resolver,
        &token,
        &amount,
        &0,
        &3_600,
    );
    let index = |action| transition_index(&env, &client.address, symbol_short!("Escrow"), action);
    assert_eq!(index(symbol_short!("Created")), 0);
    client.fund_escrow(&id, &buyer);
    assert_eq!(index(symbol_short!("Funded")), 1);
    client.mark_shipped(&seller, &id, &SorobanString::from_str(&env, "TRACK-INDEX"));
    assert_eq!(index(symbol_short!("Shipped")), 2);
    client.confirm_delivery(&buyer, &id, &true);
    assert_eq!(index(symbol_short!("Completed")), 3);

    let history = client.get_state_history(&id);
    assert_eq!(history.len(), 4);
    for (_, timestamp) in history {
        assert_eq!(timestamp, 1_000);
    }
}

#[test]
fn state_history_page_slices_accurately_and_respects_bound() {
    let env = Env::default();
    env.mock_all_auths();
    let (client, seller, resolver, token, _admin) = setup(&env);
    let buyer = Address::generate(&env);
    let amount = 1_000_i128;
    token::StellarAssetClient::new(&env, &token).mint(&buyer, &amount);

    env.ledger().set_timestamp(100);
    let escrow_id = client.create_escrow_8(
        &single_payee(&env, &seller).into_val(&env),
        &Some(buyer.clone()),
        &resolver,
        &token,
        &amount,
        &0_u32,
        &3_600_u64,
    );

    // Execute 20 additional appeal/sanction-style transitions.
    env.as_contract(&client.address, || {
        for i in 1..=20u64 {
            env.ledger().set_timestamp(100 + i * 10);
            let state = if i % 2 == 1 {
                EscrowState::Disputed
            } else {
                EscrowState::PendingFinalization
            };
            crate::internal::append_state_history(&env, escrow_id, &state);
        }
    });

    let full = client.get_state_history(&escrow_id);
    assert_eq!(full.len(), 21);

    let p0 = client.get_state_history_page(&escrow_id, &0, &5);
    assert_eq!(p0.len(), 5);
    for i in 0..5 {
        assert_eq!(p0.get(i).unwrap(), full.get(i).unwrap());
    }

    let p1 = client.get_state_history_page(&escrow_id, &5, &10);
    assert_eq!(p1.len(), 10);
    for i in 0..10 {
        assert_eq!(p1.get(i).unwrap(), full.get(5 + i).unwrap());
    }

    let p2 = client.get_state_history_page(&escrow_id, &15, &20);
    assert_eq!(p2.len(), 6);
    for i in 0..6 {
        assert_eq!(p2.get(i).unwrap(), full.get(15 + i).unwrap());
    }

    // Out-of-range start and zero limit return empty pages.
    assert_eq!(client.get_state_history_page(&escrow_id, &99, &10).len(), 0);
    assert_eq!(client.get_state_history_page(&escrow_id, &0, &0).len(), 0);

    // Missing escrow returns EscrowNotFound.
    assert_eq!(
        client.try_get_state_history_page(&(escrow_id + 1), &0, &10),
        Err(Ok(ContractError::EscrowNotFound))
    );

    // Push past MAX_STATE_HISTORY_ENTRIES and verify clamping + bounded storage.
    env.as_contract(&client.address, || {
        for i in 0..50u64 {
            env.ledger().set_timestamp(500 + i * 10);
            crate::internal::append_state_history(&env, escrow_id, &EscrowState::Disputed);
        }
    });
    let capped = client.get_state_history(&escrow_id);
    assert_eq!(capped.len(), crate::MAX_STATE_HISTORY_ENTRIES);
    let page_all = client.get_state_history_page(&escrow_id, &0, &200);
    assert_eq!(page_all.len(), crate::MAX_STATE_HISTORY_ENTRIES);
    assert_eq!(page_all, capped);
}
