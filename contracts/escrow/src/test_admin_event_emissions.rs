#![cfg(test)]
//! Regression tests for admin state-change event emissions (#565).
//!
//! Before this fix, `set_ttl_extension`, `set_amount_limits`, `pause_action`,
//! `unpause_action`, `add_approved_resolver`, `remove_approved_resolver`, and
//! `set_resolver_strict` mutated contract state without emitting any event,
//! making these admin actions invisible to off-chain monitoring.

extern crate std;

use crate::{
    ActionPausedEvent, ActionUnpausedEvent, AdminAccepted, AdminPending, AmountLimitsUpdated,
    ContractPausedEvent, ContractUnpausedEvent, Escrow, EscrowClient, ResolverApproved,
    ResolverRemoved, ResolverStrictUpdated, TimelockExecuted, TimelockOperation, TimelockQueued,
    TtlExtensionUpdated,
};
use soroban_sdk::{
    symbol_short,
    testutils::{Address as _, Events as _, Ledger as _},
    Address, Env, Symbol, TryFromVal, Val,
};

fn setup() -> (Env, EscrowClient<'static>, Address, Address) {
    let env = Env::default();
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let fee_collector = Address::generate(&env);

    let contract_id = env.register(Escrow, ());
    let client = EscrowClient::new(&env, &contract_id);
    client.initialize(&admin, &fee_collector, &0_u32);

    (env, client, contract_id, admin)
}

/// Returns true if a contract event with the given exact two-symbol topic pair
/// was emitted whose decoded data payload satisfies `predicate`.
fn event_emitted<T, F>(
    env: &Env,
    contract_id: &Address,
    t1: Symbol,
    t2: Symbol,
    predicate: F,
) -> bool
where
    T: TryFromVal<Env, Val>,
    F: Fn(&T) -> bool,
{
    env.events()
        .all()
        .filter_by_contract(contract_id)
        .events()
        .iter()
        .any(|event| match &event.body {
            soroban_sdk::xdr::ContractEventBody::V0(v0) => {
                let mut topics = v0.topics.iter();
                let Some(topic1) = topics.next() else {
                    return false;
                };
                let Some(topic2) = topics.next() else {
                    return false;
                };
                let Ok(sym1) = Symbol::try_from_val(env, topic1) else {
                    return false;
                };
                let Ok(sym2) = Symbol::try_from_val(env, topic2) else {
                    return false;
                };
                if sym1 != t1 || sym2 != t2 || topics.next().is_some() {
                    return false;
                }
                let Ok(data) = Val::try_from_val(env, &v0.data) else {
                    return false;
                };
                T::try_from_val(env, &data)
                    .map(|ev| predicate(&ev))
                    .unwrap_or(false)
            }
        })
}

#[test]
fn set_ttl_extension_emits_event_with_caller_and_new_value() {
    let (env, client, contract_id, admin) = setup();

    client.set_ttl_extension(&admin, &2_000_u32);

    assert!(event_emitted::<TtlExtensionUpdated, _>(
        &env,
        &contract_id,
        symbol_short!("TtlExt"),
        symbol_short!("Updated"),
        |ev| ev.new_ledgers == 2_000 && ev.caller == admin,
    ));
}

#[test]
fn set_amount_limits_emits_event_with_caller_and_new_values() {
    let (env, client, contract_id, admin) = setup();

    client.set_amount_limits(&admin, &100_i128, &1_000_000_i128);

    assert!(event_emitted::<AmountLimitsUpdated, _>(
        &env,
        &contract_id,
        symbol_short!("AmtLimit"),
        symbol_short!("Updated"),
        |ev| ev.new_min_amount == 100 && ev.new_max_amount == 1_000_000 && ev.caller == admin,
    ));
}

#[test]
fn pause_action_emits_event_with_caller_and_action() {
    let (env, client, contract_id, admin) = setup();
    let action = Symbol::new(&env, "CREATE");

    client.pause_action(&admin, &action);

    assert!(event_emitted::<ActionPausedEvent, _>(
        &env,
        &contract_id,
        symbol_short!("Action"),
        symbol_short!("Paused"),
        |ev| ev.action == action && ev.caller == admin,
    ));
}

#[test]
fn unpause_action_emits_event_with_caller_and_action() {
    let (env, client, contract_id, admin) = setup();
    let action = Symbol::new(&env, "CREATE");
    client.pause_action(&admin, &action);

    client.unpause_action(&admin, &action);

    assert!(event_emitted::<ActionUnpausedEvent, _>(
        &env,
        &contract_id,
        symbol_short!("Action"),
        symbol_short!("Unpaused"),
        |ev| ev.action == action && ev.caller == admin,
    ));
}

/// `pause_contract`/`unpause_contract` are test-only helpers (`#[cfg(any(test,
/// feature = "testutils"))]`) that bypass the 24h admin timelock entirely. They
/// emit only the immediate `ContractPaused`/`ContractUnpaused` events — never
/// `TimelockQueued`/`TimelockExecuted` — unlike the production
/// `queue_pause_contract` -> `execute_pause_contract` flow below. A test that
/// calls these helpers and expects timelock topics will never see them.
#[test]
fn pause_contract_test_helper_emits_immediate_event_not_timelock_events() {
    let (env, client, contract_id, admin) = setup();

    client.pause_contract(&admin);

    assert!(event_emitted::<ContractPausedEvent, _>(
        &env,
        &contract_id,
        symbol_short!("Contract"),
        symbol_short!("Paused"),
        |ev| ev.admin == admin,
    ));
    assert!(!event_emitted::<TimelockQueued, _>(
        &env,
        &contract_id,
        symbol_short!("Timelock"),
        symbol_short!("Queued"),
        |_| true,
    ));
    assert!(!event_emitted::<TimelockExecuted, _>(
        &env,
        &contract_id,
        symbol_short!("Timelock"),
        symbol_short!("Executed"),
        |_| true,
    ));
}

#[test]
fn unpause_contract_test_helper_emits_immediate_event_not_timelock_events() {
    let (env, client, contract_id, admin) = setup();
    client.pause_contract(&admin);

    client.unpause_contract(&admin);

    assert!(event_emitted::<ContractUnpausedEvent, _>(
        &env,
        &contract_id,
        symbol_short!("Contract"),
        symbol_short!("Unpaused"),
        |ev| ev.admin == admin,
    ));
    assert!(!event_emitted::<TimelockQueued, _>(
        &env,
        &contract_id,
        symbol_short!("Timelock"),
        symbol_short!("Queued"),
        |_| true,
    ));
    assert!(!event_emitted::<TimelockExecuted, _>(
        &env,
        &contract_id,
        symbol_short!("Timelock"),
        symbol_short!("Executed"),
        |_| true,
    ));
}

/// The production path, by contrast, emits `TimelockQueued` on queue and both
/// `TimelockExecuted` and `ContractPaused` on execute.
#[test]
fn queue_and_execute_pause_contract_emits_timelock_events_then_contract_paused() {
    let (env, client, contract_id, admin) = setup();

    client.queue_pause_contract(&admin);

    assert!(event_emitted::<TimelockQueued, _>(
        &env,
        &contract_id,
        symbol_short!("Timelock"),
        symbol_short!("Queued"),
        |ev| ev.operation == TimelockOperation::PauseContract as u32 && ev.proposer == admin,
    ));

    env.ledger().with_mut(|li| {
        li.timestamp += crate::admin::ADMIN_TIMELOCK_DELAY_SECONDS;
    });

    client.execute_pause_contract(&admin);

    assert!(event_emitted::<TimelockExecuted, _>(
        &env,
        &contract_id,
        symbol_short!("Timelock"),
        symbol_short!("Executed"),
        |ev| ev.operation == TimelockOperation::PauseContract as u32 && ev.executor == admin,
    ));
    assert!(event_emitted::<ContractPausedEvent, _>(
        &env,
        &contract_id,
        symbol_short!("Contract"),
        symbol_short!("Paused"),
        |ev| ev.admin == admin,
    ));
}

#[test]
fn add_approved_resolver_emits_event_with_caller_and_resolver() {
    let (env, client, contract_id, admin) = setup();
    let resolver = Address::generate(&env);

    client.add_approved_resolver(&admin, &resolver);

    assert!(event_emitted::<ResolverApproved, _>(
        &env,
        &contract_id,
        symbol_short!("Resolver"),
        symbol_short!("Approved"),
        |ev| ev.resolver == resolver && ev.caller == admin,
    ));
}

#[test]
fn re_adding_an_already_approved_resolver_does_not_emit_a_second_event() {
    let (env, client, _contract_id, admin) = setup();
    let resolver = Address::generate(&env);
    client.add_approved_resolver(&admin, &resolver);

    // Drain the event log so a later count reflects only events emitted from
    // this point onward.
    let _before = env.events().all().events().len();

    // Re-adding the same resolver is a no-op: no state change, so this call
    // itself must not publish another ResolverApproved event.
    client.add_approved_resolver(&admin, &resolver);
    let events_from_noop_call = env.events().all().events().len();

    assert_eq!(events_from_noop_call, 0);
}

#[test]
fn remove_approved_resolver_emits_event_with_caller_and_resolver() {
    let (env, client, contract_id, admin) = setup();
    let resolver = Address::generate(&env);
    client.add_approved_resolver(&admin, &resolver);

    client.remove_approved_resolver(&admin, &resolver);

    assert!(event_emitted::<ResolverRemoved, _>(
        &env,
        &contract_id,
        symbol_short!("Resolver"),
        symbol_short!("Removed"),
        |ev| ev.resolver == resolver && ev.caller == admin,
    ));
}

#[test]
fn set_resolver_strict_emits_event_with_caller_and_new_value() {
    let (env, client, contract_id, admin) = setup();

    client.set_resolver_strict(&admin, &true);

    assert!(event_emitted::<ResolverStrictUpdated, _>(
        &env,
        &contract_id,
        symbol_short!("ResStrct"),
        symbol_short!("Updated"),
        |ev| ev.new_strict && ev.caller == admin,
    ));
}

#[test]
fn admin_rotation_emits_cancellation_and_mismatch_reason() {
    use crate::{TimelockCancellationReason, TimelockCancelled};
    let (env, client, contract_id, old_admin) = setup();
    let new_admin = Address::generate(&env);
    client.queue_set_platform_fee(&old_admin, &100);
    client.queue_set_admin(&old_admin, &new_admin);
    env.ledger()
        .with_mut(|li| li.timestamp += crate::admin::ADMIN_TIMELOCK_DELAY_SECONDS);
    client.execute_set_admin(&old_admin, &new_admin);
    let op = TimelockOperation::SetPlatformFee as u32;
    assert!(event_emitted::<TimelockCancelled, _>(
        &env,
        &contract_id,
        symbol_short!("Timelock"),
        symbol_short!("Cancelled"),
        |event| event.operation == op
            && event.proposer == old_admin
            && event.canceller == new_admin,
    ));
    assert!(event_emitted::<TimelockCancellationReason, _>(
        &env,
        &contract_id,
        symbol_short!("Timelock"),
        symbol_short!("CancelWhy"),
        |event| event.operation == op
            && event.proposer == old_admin
            && event.reason == symbol_short!("AdmChange"),
    ));
}

#[test]
fn two_step_admin_transfer_emits_pending_then_accepted_and_rotated() {
    let (env, client, contract_id, old_admin) = setup();
    let new_admin = Address::generate(&env);

    client.set_pending_admin(&old_admin, &new_admin);
    assert!(event_emitted::<AdminPending, _>(
        &env,
        &contract_id,
        symbol_short!("Admin"),
        symbol_short!("Pending"),
        |event| event.old_admin == old_admin && event.pending_admin == new_admin,
    ));
    // Ownership has not moved yet.
    assert!(!event_emitted::<crate::AdminRotated, _>(
        &env,
        &contract_id,
        symbol_short!("Admin"),
        symbol_short!("Rotated"),
        |_| true,
    ));

    client.accept_admin(&new_admin);
    assert!(event_emitted::<AdminAccepted, _>(
        &env,
        &contract_id,
        symbol_short!("Admin"),
        symbol_short!("Accepted"),
        |event| event.old_admin == old_admin && event.new_admin == new_admin,
    ));
    assert!(event_emitted::<crate::AdminRotated, _>(
        &env,
        &contract_id,
        symbol_short!("Admin"),
        symbol_short!("Rotated"),
        |event| event.old_admin == old_admin && event.new_admin == new_admin,
    ));
}

mod golden_xdr {
    //! Golden XDR snapshots for every event payload. Each fixture serializes
    //! to ScVal XDR and must decode back to the identical struct. The digest
    //! pins the byte-level ABI: adding, removing, renaming, or reordering a
    //! field changes the digest and fails CI.
    //!
    //! Maintenance: when an event shape legitimately changes, bump
    //! `EVENT_SCHEMA_VERSION`, update the fixture fields and the digest in the
    //! same PR, and call out the indexer migration. Regenerate digests only
    //! after reviewing the decoded XDR diff — never to silence a failure.
    extern crate std;
    use crate::{events::*, EscrowState, ResolutionType, EVENT_SCHEMA_VERSION};
    use soroban_sdk::{
        testutils::Ledger as _,
        xdr::{FromXdr, ToXdr},
        Address, Bytes, BytesN, Env, IntoVal, String as SorobanString, Symbol, Val, Vec,
    };
    use std::fmt::Write as _;

    const GOLDEN_TIMESTAMP: u64 = 1_700_000_000;

    fn golden_env() -> Env {
        let env = Env::default();
        env.ledger().set_timestamp(GOLDEN_TIMESTAMP);
        env
    }

    fn golden_address(env: &Env, seed: u8) -> Address {
        let key = match seed {
            1 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAD2KM",
            2 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAFCT4",
            3 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAHK3M",
            5 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAK3IM",
            7 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAOLZM",
            16 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABB6KO",
            18 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABFO3O",
            21 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABKXA6",
            24 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABR4OP",
            25 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABTUG7",
            26 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABVM7P",
            31 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAB6FV7",
            34 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACF2CY",
            37 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACKDZI",
            40 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACRIXZ",
            44 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACYJVZ",
            46 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAC4ZEZ",
            47 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAC6RMJ",
            50 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAADFWKK",
            53 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAADKPR2",
            60 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAADYF5L",
            62 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAD4VML",
            64 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAEADAU",
            65 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAECLIE",
            71 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAEP23E",
            81 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAFCHAW",
            83 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAFGXRW",
            84 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAFJOKG",
            86 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAFN63G",
            88 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAFQNMH",
            92 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAFZMOH",
            96 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAGA3RQ",
            99 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAGGDIA",
            101 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAGLS3A",
            102 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAGNKCQ",
            107 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAGWBMB",
            110 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAG5IGR",
            120 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAHQV5D",
            122 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAHUFMD",
            127 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAH7MGT",
            128 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAIAQGN",
            129 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAICYO5",
            132 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAIJREN",
            136 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAIQSCM",
            141 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAI33I4",
            144 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAJA4O7",
            153 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAJSWCO",
            154 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAJUO36",
            156 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAJZ7I6",
            159 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAJ7HRO",
            161 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAKCA7Z",
            164 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAKJJVJ",
            167 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAKPRMZ",
            171 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAKWSKY",
            174 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAK53AI",
            175 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAK7TIY",
            176 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAALAE73",
            187 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAALW6CK",
            188 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAALZHZ2",
            196 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAMIAGF",
            198 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAMMQXF",
            199 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAMOY7V",
            201 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAMTLIU",
            202 => "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAMVTRE",
            _ => panic!("missing golden address seed"),
        };
        Address::from_str(env, key)
    }

    fn golden_basket(env: &Env) -> Vec<(Address, i128)> {
        let mut tokens = Vec::new(env);
        tokens.push_back((golden_address(env, 201), 1_000_i128));
        tokens.push_back((golden_address(env, 202), 2_000_i128));
        tokens
    }

    fn golden_params(env: &Env) -> Vec<Val> {
        let mut params = Vec::new(env);
        params.push_back(7_u32.into_val(env));
        params.push_back(Symbol::new(env, "golden").into_val(env));
        params
    }

    fn digest_hex(env: &Env, bytes: &Bytes) -> std::string::String {
        let digest = env.crypto().sha256(bytes);
        let mut out = std::string::String::new();
        for byte in digest.to_array() {
            write!(&mut out, "{byte:02x}").unwrap();
        }
        out
    }

    macro_rules! golden_event {
        ($test:ident, $ty:ty, $value:expr, $digest:expr) => {
            #[test]
            fn $test() {
                let env = golden_env();
                let event: $ty = $value(&env);
                assert_eq!(event.schema_version, EVENT_SCHEMA_VERSION);
                let bytes = event.clone().to_xdr(&env);
                let actual = digest_hex(&env, &bytes);
                assert_eq!(actual.as_str(), $digest, "golden XDR shape changed");
                let decoded = <$ty>::from_xdr(&env, &bytes).expect("golden XDR must decode");
                assert_eq!(&decoded, &event);
            }
        };
    }

    #[test]
    fn golden_schema_version_is_pinned() {
        assert_eq!(EVENT_SCHEMA_VERSION, 6, "bump schema version explicitly");
    }

    golden_event!(
        golden_fee_updated,
        FeeUpdated,
        |_env| FeeUpdated {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            old_fee_bps: 7_u32,
            new_fee_bps: 12_u32,
            timestamp: GOLDEN_TIMESTAMP
        },
        "c3766afb39438a5ca4645b9f3a9225dbcaa1c250dbbac33be40956c61a97e3d4"
    );
    golden_event!(
        golden_protocol_fee_updated,
        ProtocolFeeUpdated,
        |_env| ProtocolFeeUpdated {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            old_fee_bps: 7_u32,
            new_fee_bps: 12_u32,
            timestamp: GOLDEN_TIMESTAMP
        },
        "c3766afb39438a5ca4645b9f3a9225dbcaa1c250dbbac33be40956c61a97e3d4"
    );
    golden_event!(
        golden_arbitration_fee_updated,
        ArbitrationFeeUpdated,
        |_env| ArbitrationFeeUpdated {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            old_fee_bps: 7_u32,
            new_fee_bps: 12_u32,
            timestamp: GOLDEN_TIMESTAMP
        },
        "c3766afb39438a5ca4645b9f3a9225dbcaa1c250dbbac33be40956c61a97e3d4"
    );
    golden_event!(
        golden_admin_rotated,
        AdminRotated,
        |env| AdminRotated {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            old_admin: golden_address(env, 92),
            new_admin: golden_address(env, 161),
            timestamp: GOLDEN_TIMESTAMP
        },
        "8b8ca29a837af9002869fd0f1bd1b9caf3fa3285d84162c546f1612064e19df3"
    );
    golden_event!(
        golden_admin_pending,
        AdminPending,
        |env| AdminPending {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            old_admin: golden_address(env, 92),
            pending_admin: golden_address(env, 161),
            timestamp: GOLDEN_TIMESTAMP
        },
        "2847dafa160b43f048c68b12ab91d959ea02cd70b0181a882410ef13e1f059c4"
    );
    golden_event!(
        golden_admin_accepted,
        AdminAccepted,
        |env| AdminAccepted {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            old_admin: golden_address(env, 92),
            new_admin: golden_address(env, 161),
            timestamp: GOLDEN_TIMESTAMP
        },
        "be9227d2dc531badb2fd92c00db62937eff74454b0af1ab16ad46a6f5adb938e"
    );
    golden_event!(
        golden_contract_paused_event,
        ContractPausedEvent,
        |env| ContractPausedEvent {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            admin: golden_address(env, 60),
            timestamp: GOLDEN_TIMESTAMP
        },
        "18657c6a1ea03f1ee5a3d752f4168fd726ae48feb02b01e82c8825d015bde1e5"
    );
    golden_event!(
        golden_contract_unpaused_event,
        ContractUnpausedEvent,
        |env| ContractUnpausedEvent {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            admin: golden_address(env, 21),
            timestamp: GOLDEN_TIMESTAMP
        },
        "07bec940ad21bbfab0dfe92a0f1f4cd58e139eed0742d595fa3a104192ea29bb"
    );
    golden_event!(
        golden_escrow_created,
        EscrowCreated,
        |env| EscrowCreated {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            transition_index: 2,
            seller: golden_address(env, 102),
            resolver: golden_address(env, 127),
            token: golden_address(env, 31),
            amount: 1_000_000_i128,
            fee_bps: 12_u32,
            resolver_fee_bps: 3_u32,
            shipping_window: 604_800_u64,
            expires_at: Some(1_800_000_000_u64),
            timestamp: GOLDEN_TIMESTAMP,
            new_state: EscrowState::Completed
        },
        "f8317078d491c5865b891a2a8b8a1054c85172416e3d449c25914134cb2de3e7"
    );
    golden_event!(
        golden_escrow_funded,
        EscrowFunded,
        |env| EscrowFunded {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            transition_index: 2,
            buyer: golden_address(env, 46),
            amount: 1_000_000_i128,
            timestamp: GOLDEN_TIMESTAMP,
            prev_state: EscrowState::Shipped,
            new_state: EscrowState::Completed,
            basket_tokens: Some(golden_basket(env))
        },
        "608d6ef98b7f1704337beec42ea4996df7c5f7c77b26900caaec19c17b3ae972"
    );
    golden_event!(
        golden_escrow_shipped,
        EscrowShipped,
        |env| EscrowShipped {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            transition_index: 2,
            seller: golden_address(env, 174),
            tracking_id: SorobanString::from_str(env, "golden"),
            timestamp: GOLDEN_TIMESTAMP,
            prev_state: EscrowState::Shipped,
            new_state: EscrowState::Completed
        },
        "22b410201eff58fbd5316aa7a46c5e436fe64c63d72400702fa2f546a0593d87"
    );
    golden_event!(
        golden_delivery_recorded,
        DeliveryRecorded,
        |_env| DeliveryRecorded {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            delivered_at: GOLDEN_TIMESTAMP
        },
        "dcd8dc9edf219c2029b4d055dce1582848beb3b59056f1c419819e9e9a97c18e"
    );
    golden_event!(
        golden_escrow_completed,
        EscrowCompleted,
        |env| EscrowCompleted {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            transition_index: 2,
            recipient: golden_address(env, 175),
            amount: 1_000_000_i128,
            fee_bps: 12_u32,
            co_signed_payees: 0_u32,
            timestamp: GOLDEN_TIMESTAMP,
            prev_state: EscrowState::Shipped,
            new_state: EscrowState::Completed
        },
        "a8f0294fac26973a92fb4aec7b4a0da48e7031e4fa798e668519e7f489ba625e"
    );
    golden_event!(
        golden_dispute_raised,
        DisputeRaised,
        |env| DisputeRaised {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            transition_index: 2,
            buyer: golden_address(env, 83),
            reason: Symbol::new(env, "golden_reason"),
            description: Bytes::from_slice(env, b"golden"),
            evidence_hash: BytesN::from_array(env, &[7_u8; 32]),
            timestamp: GOLDEN_TIMESTAMP,
            prev_state: EscrowState::Shipped,
            new_state: EscrowState::Completed
        },
        "9a64344b921f23c026d6fa64865020ccb37878c7e1e9dd8762f367a31796d1a1"
    );
    golden_event!(
        golden_dispute_resolved,
        DisputeResolved,
        |env| DisputeResolved {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            transition_index: 2,
            resolver: golden_address(env, 7),
            resolution: ResolutionType::Release,
            recipient: golden_address(env, 40),
            amount: 1_000_000_i128,
            arbitration_fee: 10_000_i128,
            resolver_fee: 10_000_i128,
            platform_fee: 10_000_i128,
            timestamp: GOLDEN_TIMESTAMP,
            prev_state: EscrowState::Shipped,
            new_state: EscrowState::Completed
        },
        "954d77c1febda2f352e3e257beeff23825bbfc07581eabaad71fd3a3dae55419"
    );
    golden_event!(
        golden_resolver_vote_recorded,
        ResolverVoteRecorded,
        |env| ResolverVoteRecorded {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            resolver: golden_address(env, 110),
            resolution: ResolutionType::Release,
            vote_count: 3_u32,
            threshold: 5_u32,
            voted_at: GOLDEN_TIMESTAMP
        },
        "18681f6a67e7f7c8ae83aa84c43e26b0d82d2f298437d0be36731244929a827a"
    );
    golden_event!(
        golden_auto_released,
        AutoReleased,
        |env| AutoReleased {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            transition_index: 2,
            seller: golden_address(env, 141),
            amount: 1_000_000_i128,
            fee_bps: 12_u32,
            timestamp: GOLDEN_TIMESTAMP,
            prev_state: EscrowState::Shipped,
            new_state: EscrowState::Completed
        },
        "b17317016967a2cae5117f265280d803af7501f839c1410f275804ab477105dd"
    );
    golden_event!(
        golden_escrow_canceled,
        EscrowCanceled,
        |env| EscrowCanceled {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            transition_index: 2,
            seller: golden_address(env, 34),
            cancelled_by: golden_address(env, 154),
            timestamp: GOLDEN_TIMESTAMP,
            prev_state: EscrowState::Shipped,
            new_state: EscrowState::Completed
        },
        "007876fae9b9e219f04af7ec78edac9901202c640d680c82cf25a4d90b7ffe3b"
    );
    golden_event!(
        golden_escrow_expired,
        EscrowExpired,
        |env| EscrowExpired {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            transition_index: 2,
            buyer: golden_address(env, 62),
            amount: 1_000_000_i128,
            timestamp: GOLDEN_TIMESTAMP,
            prev_state: EscrowState::Shipped,
            new_state: EscrowState::Completed
        },
        "fba9d7364b32199b43fdb3c9a9eb16533c663683bdc2caccaed06575bf60821d"
    );
    golden_event!(
        golden_escrow_auto_canceled,
        EscrowAutoCanceled,
        |_env| EscrowAutoCanceled {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            transition_index: 2,
            timestamp: GOLDEN_TIMESTAMP
        },
        "a25f8e7ef088f76484b915031479a1a74cafbc810692ac7e8c09794c9f0dc3a1"
    );
    golden_event!(
        golden_contract_initialized,
        ContractInitialized,
        |env| ContractInitialized {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            admin: golden_address(env, 175),
            fee_collector: golden_address(env, 101),
            arbitration_fee_bps: 11_u32,
            timestamp: GOLDEN_TIMESTAMP
        },
        "0a1617682025d5ab79b5a57196d62116d393c8ffb515f068d4cf9f5f799f707c"
    );
    golden_event!(
        golden_resolver_rotated,
        ResolverRotated,
        |env| ResolverRotated {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            old_resolver: golden_address(env, 144),
            new_resolver: golden_address(env, 127),
            rotated_at: GOLDEN_TIMESTAMP
        },
        "77cccd72bbd3024e362e27356b7672c99540f1e296a0c79706f239ef7d06e3c4"
    );
    golden_event!(
        golden_dispute_evidence_submitted,
        DisputeEvidenceSubmitted,
        |env| DisputeEvidenceSubmitted {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            submitter: golden_address(env, 53),
            evidence_hash: BytesN::from_array(env, &[7_u8; 32]),
            description: Bytes::from_slice(env, b"golden"),
            entry_count: 2_u32,
            timestamp: GOLDEN_TIMESTAMP
        },
        "25ad53b18e5357764d3c5d2e7dff10fd2e2a7452eac71e157b8df2f69e9f9ac2"
    );
    golden_event!(
        golden_resolver_sanctioned,
        ResolverSanctioned,
        |env| ResolverSanctioned {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            old_resolver: golden_address(env, 196),
            replacement_resolver: golden_address(env, 176),
            sanctioned_by: golden_address(env, 167),
            sanctioned_at: GOLDEN_TIMESTAMP
        },
        "a3bddf67f8beb48ca8cfc36cc00f3e07ffc312069467c51e0e2675cd577a04f6"
    );
    golden_event!(
        golden_token_allowlist_updated,
        TokenAllowlistUpdated,
        |env| TokenAllowlistUpdated {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            token: golden_address(env, 81),
            added: true,
            timestamp: GOLDEN_TIMESTAMP
        },
        "21035bfa980b3fc1197618331311e66a0db30e7208563a10e586de7bf126dd25"
    );
    golden_event!(
        golden_allowlist_toggled,
        AllowlistToggled,
        |_env| AllowlistToggled {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            enabled: true,
            timestamp: GOLDEN_TIMESTAMP
        },
        "c9442cae58a883a7eef1029277692a029c230d61ed7979b29ba66ca277d18ff2"
    );
    golden_event!(
        golden_dispute_pending_finalization,
        DisputePendingFinalization,
        |env| DisputePendingFinalization {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            transition_index: 2,
            resolver: golden_address(env, 25),
            resolution: ResolutionType::Release,
            amount: 1_000_000_i128,
            appeal_deadline: 1_700_030_000_u64,
            pending_at: GOLDEN_TIMESTAMP,
            resolution_reason: Some(Symbol::new(env, "other"))
        },
        "c6c1029a73fb0847b932fc46d6b724df2126c9e0a88e8c93b9330e7f1bb47e28"
    );
    golden_event!(
        golden_dispute_appealed,
        DisputeAppealed,
        |env| DisputeAppealed {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            transition_index: 2,
            appellant: golden_address(env, 34),
            timestamp: GOLDEN_TIMESTAMP,
            appeal_fee_charged: 10_000_i128,
            appeal_round: 1_u32,
            fee_basis: 10_000_i128
        },
        "18a47544d34866b66dec007cbf80a076f5fd8d6bb08a4e30788706ede5711925"
    );
    golden_event!(
        golden_platform_fee_updated,
        PlatformFeeUpdated,
        |_env| PlatformFeeUpdated {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            old_fee_bps: 7_u32,
            new_fee_bps: 12_u32,
            timestamp: GOLDEN_TIMESTAMP
        },
        "c3766afb39438a5ca4645b9f3a9225dbcaa1c250dbbac33be40956c61a97e3d4"
    );
    golden_event!(
        golden_treasury_updated,
        TreasuryUpdated,
        |env| TreasuryUpdated {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            old_treasury: golden_address(env, 159),
            new_treasury: golden_address(env, 96),
            timestamp: GOLDEN_TIMESTAMP
        },
        "754faf1db513ff6a61c77528e3c56b622826c8d95657a488b3a87a9c0a838604"
    );
    golden_event!(
        golden_platform_fee_collected,
        PlatformFeeCollected,
        |env| PlatformFeeCollected {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            token: golden_address(env, 84),
            treasury: golden_address(env, 164),
            fee_amount: 10_000_i128,
            timestamp: GOLDEN_TIMESTAMP
        },
        "fbd8001e09e78290aa60b9dfb1f371e942b09e7c45ae17914a3c16fc2e99aa67"
    );
    golden_event!(
        golden_basket_escrow_created,
        BasketEscrowCreated,
        |env| BasketEscrowCreated {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            transition_index: 2,
            seller: golden_address(env, 199),
            token_count: 2_u32,
            timestamp: GOLDEN_TIMESTAMP
        },
        "f88756292e2b6cec017b1752522aabd46682e4bd3820c0cec1030ab52ccacbae"
    );
    golden_event!(
        golden_basket_token_payout,
        BasketTokenPayout,
        |env| BasketTokenPayout {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            token: golden_address(env, 2),
            recipient: golden_address(env, 88),
            net_amount: 990_000_i128,
            fee: 10_000_i128,
            timestamp: GOLDEN_TIMESTAMP
        },
        "a255890e037416139313347cf2133e05369db54674de8ceee8dd37e240c39f8c"
    );
    golden_event!(
        golden_message_posted,
        MessagePosted,
        |env| MessagePosted {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            sender: golden_address(env, 18),
            timestamp: GOLDEN_TIMESTAMP
        },
        "fd6918066fc939397d7b738c509c7bdf1f4238e60b466d1cb9e5fe741ef7729a"
    );
    golden_event!(
        golden_refund_requested_event,
        RefundRequestedEvent,
        |env| RefundRequestedEvent {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            transition_index: 2,
            buyer: golden_address(env, 156),
            timestamp: GOLDEN_TIMESTAMP,
            prev_state: EscrowState::Shipped,
            new_state: EscrowState::Completed,
            basket_tokens: Some(golden_basket(env))
        },
        "6ddc66ceb328beef43ff1763d31a7fcf6044358ead4881eae24d7be2026a4009"
    );
    golden_event!(
        golden_refund_approved_event,
        RefundApprovedEvent,
        |env| RefundApprovedEvent {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            transition_index: 2,
            seller: golden_address(env, 120),
            timestamp: GOLDEN_TIMESTAMP,
            prev_state: EscrowState::Shipped,
            new_state: EscrowState::Completed
        },
        "510c9d0c5b34bb24a26fc4eb91b44abeecb81d515d49b272c5fc01c7393656f4"
    );
    golden_event!(
        golden_contract_upgraded_event,
        ContractUpgradedEvent,
        |env| ContractUpgradedEvent {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            admin: golden_address(env, 120),
            new_wasm_hash: BytesN::from_array(env, &[7_u8; 32]),
            timestamp: GOLDEN_TIMESTAMP
        },
        "09cd859ee47d2918c6c5b752c15dc8cf3c1959e0344eeb6a4b9e70bce6cea401"
    );
    golden_event!(
        golden_storage_migrated_event,
        StorageMigratedEvent,
        |env| StorageMigratedEvent {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            admin: golden_address(env, 99),
            from_version: 2_u32,
            to_version: 4_u32,
            timestamp: GOLDEN_TIMESTAMP
        },
        "ae2e18eaee51e99e5052126633caa91fa8cba051d7332c419efb6a9aced24d86"
    );
    golden_event!(
        golden_ttl_extension_updated,
        TtlExtensionUpdated,
        |env| TtlExtensionUpdated {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            old_ledgers: 100_u32,
            new_ledgers: 200_u32,
            caller: golden_address(env, 122),
            timestamp: GOLDEN_TIMESTAMP
        },
        "d4595b7a44810fafd29f0ae29747a98fec65d8279f80f952b683c0b0e3e38d67"
    );
    golden_event!(
        golden_amount_limits_updated,
        AmountLimitsUpdated,
        |env| AmountLimitsUpdated {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            old_min_amount: 100_i128,
            new_min_amount: 200_i128,
            old_max_amount: 1_000_000_i128,
            new_max_amount: 2_000_000_i128,
            caller: golden_address(env, 24),
            timestamp: GOLDEN_TIMESTAMP
        },
        "90b409a822dec4903f3df786ead64d2ccedd53f22c53cdefee9038f423def5f6"
    );
    golden_event!(
        golden_action_paused_event,
        ActionPausedEvent,
        |env| ActionPausedEvent {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            action: Symbol::new(env, "golden_reason"),
            caller: golden_address(env, 188),
            timestamp: GOLDEN_TIMESTAMP
        },
        "5f3e0049617e0306839639b8ea54d827cdd8bf93cb23c30b5cf3164fcc59f9d6"
    );
    golden_event!(
        golden_action_unpaused_event,
        ActionUnpausedEvent,
        |env| ActionUnpausedEvent {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            action: Symbol::new(env, "golden_reason"),
            caller: golden_address(env, 3),
            timestamp: GOLDEN_TIMESTAMP
        },
        "c640b62f59db815b5999a5af5753be3b5d5a16644a485d8a1de27b72da90d9dc"
    );
    golden_event!(
        golden_resolver_approved,
        ResolverApproved,
        |env| ResolverApproved {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            resolver: golden_address(env, 65),
            caller: golden_address(env, 1),
            timestamp: GOLDEN_TIMESTAMP
        },
        "6c0a2076ca2392910f4eecab15494ef17cd714bb5c5771ab829a21fcc257b511"
    );
    golden_event!(
        golden_resolver_removed,
        ResolverRemoved,
        |env| ResolverRemoved {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            resolver: golden_address(env, 159),
            caller: golden_address(env, 187),
            timestamp: GOLDEN_TIMESTAMP
        },
        "2a87c87610868e33255f38ce53aa141de46d2c5f313af41f75322fc17fbe6532"
    );
    golden_event!(
        golden_resolver_strict_updated,
        ResolverStrictUpdated,
        |env| ResolverStrictUpdated {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            old_strict: false,
            new_strict: true,
            caller: golden_address(env, 198),
            timestamp: GOLDEN_TIMESTAMP
        },
        "7f10317fad6133a84621c68cd9d949a109751a71a96b7e4492e9b0ba2566e75f"
    );
    golden_event!(
        golden_fee_collector_updated,
        FeeCollectorUpdated,
        |env| FeeCollectorUpdated {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            old_collector: golden_address(env, 132),
            new_collector: golden_address(env, 81),
            timestamp: GOLDEN_TIMESTAMP
        },
        "f8b76a1c3eb7e4825aedd8c331c04f57d72be63a17dd9b6814487bd679992d42"
    );
    golden_event!(
        golden_fee_collector_pending,
        FeeCollectorPending,
        |env| FeeCollectorPending {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            old_collector: golden_address(env, 5),
            pending_collector: golden_address(env, 64),
            timestamp: GOLDEN_TIMESTAMP
        },
        "767fdc3b9884a173fd15847a0296be8241120066331677af4e200b28432a8360"
    );
    golden_event!(
        golden_fee_collector_accepted,
        FeeCollectorAccepted,
        |env| FeeCollectorAccepted {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            old_collector: golden_address(env, 47),
            new_collector: golden_address(env, 81),
            timestamp: GOLDEN_TIMESTAMP
        },
        "f3f9f42908d9e42ee4cd70d349ac37ff700e411682918592445368a65fa88b2f"
    );
    golden_event!(
        golden_treasury_pending,
        TreasuryPending,
        |env| TreasuryPending {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            old_treasury: golden_address(env, 129),
            pending_treasury: golden_address(env, 107),
            timestamp: GOLDEN_TIMESTAMP
        },
        "2b49ea10b24fa9c56ed48a9ef48981898e3733957c702a1f7b8abf3ae58273b9"
    );
    golden_event!(
        golden_treasury_accepted,
        TreasuryAccepted,
        |env| TreasuryAccepted {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            old_treasury: golden_address(env, 50),
            new_treasury: golden_address(env, 1),
            timestamp: GOLDEN_TIMESTAMP
        },
        "f80bc049c55e80d0e41fe659f55e06c33d7c1f0735a4d933fc7d179b72f296b5"
    );
    golden_event!(
        golden_emergency_drain,
        EmergencyDrain,
        |env| EmergencyDrain {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            transition_index: 2,
            token: golden_address(env, 62),
            amount: 1_000_000_i128,
            timestamp: GOLDEN_TIMESTAMP
        },
        "ac1fa59cc54097a24b8891a437310c4b7ebaf6ce05f9557a771084ea77d8bf90"
    );
    golden_event!(
        golden_emergency_drain_blocked,
        EmergencyDrainBlocked,
        |_env| EmergencyDrainBlocked {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            timestamp: GOLDEN_TIMESTAMP
        },
        "1da2b6316f5225768d7ceabb08034827e9f5cb366cd8f2942de3468273ec0c54"
    );
    golden_event!(
        golden_delivery_proposed,
        DeliveryProposed,
        |_env| DeliveryProposed {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            proposed_at: 1_700_005_000_u64,
            unlock_at: 1_700_010_000_u64
        },
        "f593283bcd9e1686f8b67b28f9e7a5294e4873fe23f918a7d2854c17bf77c973"
    );
    golden_event!(
        golden_delivery_proposal_cancelled,
        DeliveryProposalCancelled,
        |_env| DeliveryProposalCancelled {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            timestamp: GOLDEN_TIMESTAMP
        },
        "1da2b6316f5225768d7ceabb08034827e9f5cb366cd8f2942de3468273ec0c54"
    );
    golden_event!(
        golden_pending_expiry_clear,
        PendingExpiryClear,
        |_env| PendingExpiryClear {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            timestamp: GOLDEN_TIMESTAMP
        },
        "1da2b6316f5225768d7ceabb08034827e9f5cb366cd8f2942de3468273ec0c54"
    );
    golden_event!(
        golden_timelock_queued,
        TimelockQueued,
        |env| TimelockQueued {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            operation: 3_u32,
            proposer: golden_address(env, 171),
            queued_at: 1_700_005_000_u64,
            ready_at: 1_700_020_000_u64
        },
        "9406155028551bc673dd1c2fd620cd9974529efc6a2316371d45f1713ffbdcfd"
    );
    golden_event!(
        golden_timelock_executed,
        TimelockExecuted,
        |env| TimelockExecuted {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            operation: 3_u32,
            proposer: golden_address(env, 71),
            executor: golden_address(env, 128),
            params: golden_params(env),
            executed_at: GOLDEN_TIMESTAMP
        },
        "9b4bc1b559582cb0fb6013cc492676cc907079bbae4bf7f24973d51908fe4430"
    );
    golden_event!(
        golden_timelock_cancelled,
        TimelockCancelled,
        |env| TimelockCancelled {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            operation: 3_u32,
            proposer: golden_address(env, 86),
            canceller: golden_address(env, 37),
            cancelled_at: GOLDEN_TIMESTAMP
        },
        "9f474291c0acda794b6fbe9db95c247777ef61f340901aeb28067ee1347c185d"
    );
    golden_event!(
        golden_timelock_cancellation_reason,
        TimelockCancellationReason,
        |env| TimelockCancellationReason {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            operation: 3_u32,
            proposer: golden_address(env, 16),
            reason: Symbol::new(env, "golden_reason"),
            cancelled_at: GOLDEN_TIMESTAMP
        },
        "a4ffcf6f7e34692435753e3f9bceca8d1b33a6b8fe53e4046a2b6f79a0d2991c"
    );
    golden_event!(
        golden_max_appeals_updated,
        MaxAppealsUpdated,
        |_env| MaxAppealsUpdated {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            old_max: 4_u32,
            new_max: 9_u32,
            timestamp: GOLDEN_TIMESTAMP
        },
        "bf6ed6dd29b40fb14e31c6d90a035ab74c0441b6c12160c226911cb5cf381c17"
    );
    golden_event!(
        golden_max_basket_size_updated,
        MaxBasketSizeUpdated,
        |_env| MaxBasketSizeUpdated {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            old_max: 4_u32,
            new_max: 9_u32,
            timestamp: GOLDEN_TIMESTAMP
        },
        "bf6ed6dd29b40fb14e31c6d90a035ab74c0441b6c12160c226911cb5cf381c17"
    );
    golden_event!(
        golden_recovery_withdraw,
        RecoveryWithdraw,
        |env| RecoveryWithdraw {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            transition_index: 2,
            buyer: golden_address(env, 46),
            amount: 1_000_000_i128,
            timestamp: GOLDEN_TIMESTAMP
        },
        "362d283bb963403534294af393dcd788356fb5a10e591dc6fc0f14749bc90c9d"
    );
    golden_event!(
        golden_timelock_delay_updated,
        TimelockDelayUpdated,
        |env| TimelockDelayUpdated {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            old_delay: 300_u64,
            new_delay: 600_u64,
            caller: golden_address(env, 153),
            timestamp: GOLDEN_TIMESTAMP
        },
        "f1351704eb972d88bdd8a031b71d438a7d5b2f3ac69d0fc0a428e02d153a9bdd"
    );
    golden_event!(
        golden_appeal_fee_updated,
        AppealFeeUpdated,
        |_env| AppealFeeUpdated {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            old_fee_bps: 7_u32,
            new_fee_bps: 12_u32,
            timestamp: GOLDEN_TIMESTAMP
        },
        "c3766afb39438a5ca4645b9f3a9225dbcaa1c250dbbac33be40956c61a97e3d4"
    );
    golden_event!(
        golden_recovery_mode_updated,
        RecoveryModeUpdated,
        |env| RecoveryModeUpdated {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            enabled: true,
            caller: golden_address(env, 26),
            timestamp: GOLDEN_TIMESTAMP
        },
        "c4771f83a4a56a798eeeed00254ba7b8bb4616087a532575adc941d53cf846d0"
    );
    golden_event!(
        golden_accumulated_fees_claimed,
        AccumulatedFeesClaimed,
        |env| AccumulatedFeesClaimed {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            collector: golden_address(env, 136),
            token: golden_address(env, 44),
            amount: 1_000_000_i128,
            timestamp: GOLDEN_TIMESTAMP
        },
        "70e72bf3d739a08a61b255421990ca6ba8449e844744bb899296dd491359f95b"
    );
}
