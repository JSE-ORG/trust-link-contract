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
    ContractInitialized, ContractPausedEvent, ContractUnpausedEvent, Escrow, EscrowClient,
    FeeUpdated, ResolverApproved, ResolverRemoved, ResolverStrictUpdated, TimelockExecuted,
    TimelockOperation, TimelockQueued, TokenAllowlistUpdated, TtlExtensionUpdated,
    EVENT_SCHEMA_VERSION,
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

#[test]
fn historical_event_emitters_use_the_current_schema_version() {
    assert_eq!(EVENT_SCHEMA_VERSION, crate::events::EVENT_SCHEMA_VERSION);
    let (env, client, contract_id, admin) = setup();

    assert!(event_emitted::<ContractInitialized, _>(
        &env,
        &contract_id,
        symbol_short!("Contract"),
        symbol_short!("Init"),
        |event| event.schema_version == EVENT_SCHEMA_VERSION && event.admin == admin,
    ));

    let token = Address::generate(&env);
    client.add_allowed_token(&admin, &token);
    assert!(event_emitted::<TokenAllowlistUpdated, _>(
        &env,
        &contract_id,
        symbol_short!("Token"),
        symbol_short!("Allowlist"),
        |event| event.schema_version == EVENT_SCHEMA_VERSION && event.added,
    ));

    env.as_contract(&contract_id, || {
        crate::events::emit_fee_updated(&env, 100, 200)
    });
    assert!(event_emitted::<FeeUpdated, _>(
        &env,
        &contract_id,
        symbol_short!("Fee"),
        symbol_short!("Updated"),
        |event| event.schema_version == EVENT_SCHEMA_VERSION
            && event.old_fee_bps == 100
            && event.new_fee_bps == 200,
    ));
}

/// Returns true if a contract event with the given two-symbol topic prefix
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

/// Decodes the payload of the first contract event published under the
/// `(Timelock, topic2)` topic tuple into `T`.
fn timelock_payload<T>(env: &Env, contract_id: &Address, topic2: Symbol) -> Option<T>
where
    T: TryFromVal<Env, Val>,
{
    env.events()
        .all()
        .filter_by_contract(contract_id)
        .events()
        .iter()
        .find_map(|event| {
            let soroban_sdk::xdr::ContractEventBody::V0(v0) = &event.body;
            let mut topics = v0.topics.iter();
            let topic1 = topics.next()?;
            let found_topic2 = topics.next()?;
            if Symbol::try_from_val(env, topic1).ok()? != symbol_short!("Timelock") {
                return None;
            }
            if Symbol::try_from_val(env, found_topic2).ok()? != topic2 {
                return None;
            }
            let data = Val::try_from_val(env, &v0.data).ok()?;
            T::try_from_val(env, &data).ok()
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
        assert_eq!(EVENT_SCHEMA_VERSION, 7, "bump schema version explicitly");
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
        "84ccdd6c1d6763099856f2e40da05c52bab8cd1ab107cacebaa0b63cc451cfa9"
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
        "84ccdd6c1d6763099856f2e40da05c52bab8cd1ab107cacebaa0b63cc451cfa9"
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
        "84ccdd6c1d6763099856f2e40da05c52bab8cd1ab107cacebaa0b63cc451cfa9"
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
        "5dcac02d8bbf7b48d7dae1796fa63c049c1a752cd695cacc5880142915e97685"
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
        "a5d003045ac0e346ae71b9d7e2205b56f644b140729945e9ea6761c8a89cdd8d"
    );
    golden_event!(
        golden_contract_unpaused_event,
        ContractUnpausedEvent,
        |env| ContractUnpausedEvent {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            admin: golden_address(env, 21),
            timestamp: GOLDEN_TIMESTAMP
        },
        "e36808c6d4a0ea50419ee104a79a3a49cd0048f6a2f3aaf412c1111ec78a43ec"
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
        "a3a8ba22058b004f3ac3c96c9b64f4732def96a19a786cefa7d7e956d40a006a"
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
        "1da35505d17c3faf11099f65f02a34fd7af2fc8e05410584befd8b1c874ab784"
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
        "ffe5e1763a7ba256b49aed6f0f598a6a9c0378178baf888bff6123f731343fa0"
    );
    golden_event!(
        golden_delivery_recorded,
        DeliveryRecorded,
        |_env| DeliveryRecorded {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            delivered_at: GOLDEN_TIMESTAMP
        },
        "95f29f28e2cf80b4e75b8ddf1793490d663b34a79c21bec416adbda9074a08c8"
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
            net_amount: 998_800,
            protocol_fee: 1_200,
            platform_fee: 0,
            release_type: soroban_sdk::symbol_short!("Manual"),
            timestamp: GOLDEN_TIMESTAMP,
            prev_state: EscrowState::Shipped,
            new_state: EscrowState::Completed
        },
        "079d7b45d39f1f8cd643a803b5abbfa93a8b89e68f6e67d55e0c3f9e8768d5e8"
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
        "ff9d1bea6c81c9bf919c07c753365045208fa999abfd5141486e07df0e33dad9"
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
        "0b2076ca2537291b0fe17524e50a0ce1260e4bd01c03d102df3b47b52e8375cb"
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
        "9c7c5e2ce88e2b678710021a319c49f41093a1c3cbb4125cd3939fec18004ee3"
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
        "64eb3cb5178adf3444d61e2cc69beca7cc6dab3e620e05d6e2f493fdc5f02803"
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
        "678ffb9053d179cd4aad81fb137a6d74e928cd2ccf4198f58f3062b910b38895"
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
        "058601fec64ac9637cfe1e631d6e40798ea2e60bef7a8702696fe2e4c0a13a78"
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
        "05bb80496957d05c9dc05c846ffc151b92cc0ac3a19cc89407095a433c697ff6"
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
        "9318bd9ddfe518e8869f973d748bea1b3211f4488c4c90652d6dc05c0a453b83"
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
        "d51f8a53b230614c691d6f6357c29d96f128b5de62b5d10836fe3603c7535c12"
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
        "926e7848167616f1588f57620cf8bdd66b5c5a33ec9a713e218b549a91a4f66c"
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
        "db8ecaf3bd9dd978414e4437a90f627458ec05be6d10fb74fd164f4b5674baa3"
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
        "a319c8925d6514cc06f95d22b38b07f4675a5d53cbe27737f19d27f7cc4ab334"
    );
    golden_event!(
        golden_allowlist_toggled,
        AllowlistToggled,
        |_env| AllowlistToggled {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            enabled: true,
            timestamp: GOLDEN_TIMESTAMP
        },
        "f3dc28a721150703f494d2f224c30e9ac69de9400177ef3386c3137b15e0b62d"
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
        "2b1ccc9b4039437faab02cd77f8257dae80a7be4284a2d7bedc9ea3915b847f1"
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
        "5334b7217ac159757e2d8b3d9d1f36e9cce5c5fc09f95022ad6d851a82433441"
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
        "84ccdd6c1d6763099856f2e40da05c52bab8cd1ab107cacebaa0b63cc451cfa9"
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
        "406278eac04e581bf3ad4e2bcca706d5f126f1ba88c3938da971c85c7942a40d"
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
        "d6cdbc6e829a56b537980f71f5f2627a6f52bb909af4a69a03c6745dcf292771"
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
        "759805eeb335f0262d2ca413de0b3237a97389d13245bad2824d6664a1765070"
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
        "28a5046030b2c2b8a5d123269db917a77ad96b0c5af6e43e956a5cc2e1bad155"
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
        "2c87882f67e87c242d78f2b2ae82c2c03f3bf2e96990ae2a97a03b18c164ebb7"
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
        "8c732d281a7f24193fa2e812f1d8f686911c41825e30fce845b7586b7b163913"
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
        "371a647a268bfbe446def9f5f47af29ff4cca9f139ea5e9671977c98e6c59ece"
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
        "2689f775499a0578c7816ec0e2cb4839ed80729e8b304a61107a4b50b4af71d6"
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
        "cc157a30bd78c0cb0130906e9835a88eb294d8075dac08678c88c57efa8b6d6f"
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
        "15ae36e08eeb3b8410f9595392ad2e4ebea7ff987522f894fa998f14ec7f4866"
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
        "59d781fbbadbddc14ed090449df9e071b4c154551558a72cf34875746c259dd5"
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
        "9496b57f98ef5ff465179b557a7e3697c0725f7d3eeb6b01253d44863ee5a410"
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
        "4902b47d82e405b050acefcd5d92cf333fea108b50144ac716eb0f60542cac68"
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
        "8db2f3ec0404b0c3d25001569fc5001f776c8a78c2345ad9f79a50c5942d2d3e"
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
        "4848b4f6d14ce4a3025c19cef248c1145238b71e0410cd440c92af6d22a67c8b"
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
        "ebdc9f0ea3341897f1b3f83f84ec67d6d21883905378860b54f98f2ed8d773ab"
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
        "75e4471ef554a867a9b9f541e665d983131418f5d895f4e120362e4bf233523a"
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
        "8ac9e990744acf638e252f5592c08374cc17f031403581e004171e96f70002ff"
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
        "cfc7dbfaa90dba0f8067fbb419aa35b7a7452093503641c47cb3a06aeabaaca3"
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
        "932dfbb4525599f9e95076084867d3074131147bb20cfcd5ea932135c244659d"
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
        "c4047777e506f8e9422edb7f09a6cd4e47aeeb1a8bc77edb48205e5e7c69d9d3"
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
        "799d96dcd8234604ed018d5534caf2e4ac4376c2f4ee7d4f75a1c92044115b16"
    );
    golden_event!(
        golden_emergency_drain_blocked,
        EmergencyDrainBlocked,
        |_env| EmergencyDrainBlocked {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            timestamp: GOLDEN_TIMESTAMP
        },
        "288163061e683ebf51da5cb35a76cae68cb3a0e4e778bae67ea97ffde35f09ac"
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
        "9963870ff56da114ed86a79a81df741a441f9cdb8c3c503b944266ad24d7955b"
    );
    golden_event!(
        golden_delivery_proposal_cancelled,
        DeliveryProposalCancelled,
        |_env| DeliveryProposalCancelled {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            timestamp: GOLDEN_TIMESTAMP
        },
        "288163061e683ebf51da5cb35a76cae68cb3a0e4e778bae67ea97ffde35f09ac"
    );
    golden_event!(
        golden_pending_expiry_clear,
        PendingExpiryClear,
        |_env| PendingExpiryClear {
            schema_version: crate::EVENT_SCHEMA_VERSION,
            escrow_id: 7_u64,
            timestamp: GOLDEN_TIMESTAMP
        },
        "288163061e683ebf51da5cb35a76cae68cb3a0e4e778bae67ea97ffde35f09ac"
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
        "8a58527cea38f6fe9c4253975861345d1ebfee8a6c37a69e99ca4d8235ec5f33"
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
        "bce6d085acafe5bf76a60890100bd4418c1adb482e483c577420b1b6d16e9b40"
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
        "f0e506a78114ab0a48117594378e3fbcc21c06da6c7d30e27ef95ac61c6f8a13"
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
        "99b39d9b4dc8acd7f13aced2e2ffd951f12097a8c795e235e25333e9bf85dcc7"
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
        "3988e63b5ba6b66b9fc5076fefc1f96bb7bfc628414e34f67a8fe074e947152b"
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
        "3988e63b5ba6b66b9fc5076fefc1f96bb7bfc628414e34f67a8fe074e947152b"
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
        "be7618852dcce78837d81d9e4b6cd11b3d8cb9cd0f380848672df7a906791f1e"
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
        "dde3899114220266781319474bacab0b2ecf4cf9f8d0fb75efa6adb7061f08d2"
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
        "84ccdd6c1d6763099856f2e40da05c52bab8cd1ab107cacebaa0b63cc451cfa9"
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
        "c9c3b50bba0b497f63100b85a11236c873c951619559662f0ae668fbce090cb5"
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
        "78b460088fb4e21b58cc9f5612df4fef547f482ec7330fdb82a7614126b73e6d"
    );
}

/// Asserts the topic shape of every timelock event in the current event
/// buffer: exactly `(symbol_short!("Timelock"), kind)` with `kind` from the
/// three documented values. Soroban tops out at 10-character symbols, and
/// indexers decode by this two-symbol tuple.
fn assert_timelock_topic_shape(env: &Env, contract_id: &Address, expected: &[Symbol]) {
    let all = env.events().all();
    let mut found = 0_usize;
    for event in all.filter_by_contract(contract_id).events().iter() {
        let soroban_sdk::xdr::ContractEventBody::V0(v0) = &event.body;
        let mut topics = v0.topics.iter();
        let Some(topic1) = topics.next() else {
            continue;
        };
        let Ok(sym1) = Symbol::try_from_val(env, topic1) else {
            continue;
        };
        if sym1 != symbol_short!("Timelock") {
            continue;
        }
        found += 1;

        let topic2 = topics.next().expect("timelock event has a second topic");
        assert!(
            topics.next().is_none(),
            "timelock topics must be a two-symbol tuple"
        );
        let sym2 = Symbol::try_from_val(env, topic2).expect("topic decodes as Symbol");
        assert!(
            sym2 == symbol_short!("Queued")
                || sym2 == symbol_short!("Executed")
                || sym2 == symbol_short!("Cancelled"),
            "unexpected timelock topic"
        );
        assert!(
            expected.contains(&sym2),
            "unexpected timelock event kind for this call"
        );
    }
    assert_eq!(found, expected.len(), "unexpected timelock event count");
}

/// Issue #1244: indexers key off `schema_version` in timelock payloads. Every
/// timelock event emitted by the contract must stamp the current
/// `EVENT_SCHEMA_VERSION` and survive an XDR round-trip in that shape.
#[test]
fn timelock_events_stamp_current_schema_version_and_standard_topics() {
    use crate::{TimelockCancelled, EVENT_SCHEMA_VERSION};
    use soroban_sdk::xdr::{FromXdr, ToXdr};

    let (env, client, contract_id, admin) = setup();

    client.queue_set_platform_fee(&admin, &50_u32);
    assert_timelock_topic_shape(&env, &contract_id, &[symbol_short!("Queued")]);
    let queued = timelock_payload::<TimelockQueued>(&env, &contract_id, symbol_short!("Queued"))
        .expect("TimelockQueued decodes from its emitted payload");
    assert_eq!(queued.schema_version, EVENT_SCHEMA_VERSION);
    assert_eq!(queued.operation, TimelockOperation::SetPlatformFee as u32);
    let queued_bytes = queued.clone().to_xdr(&env);
    assert_eq!(
        TimelockQueued::from_xdr(&env, &queued_bytes).expect("TimelockQueued XDR round-trip"),
        queued
    );

    env.ledger()
        .with_mut(|li| li.timestamp += crate::admin::ADMIN_TIMELOCK_DELAY_SECONDS);
    client.execute_set_platform_fee(&admin, &50_u32);
    assert_timelock_topic_shape(&env, &contract_id, &[symbol_short!("Executed")]);
    let executed =
        timelock_payload::<TimelockExecuted>(&env, &contract_id, symbol_short!("Executed"))
            .expect("TimelockExecuted decodes from its emitted payload");
    assert_eq!(executed.schema_version, EVENT_SCHEMA_VERSION);
    let executed_bytes = executed.clone().to_xdr(&env);
    assert_eq!(
        TimelockExecuted::from_xdr(&env, &executed_bytes).expect("TimelockExecuted XDR round-trip"),
        executed
    );

    client.queue_set_ttl_extension(&admin, &2_000_u32);
    client.cancel_timelock_op(&admin, &(TimelockOperation::SetTtlExtension as u32));
    assert_timelock_topic_shape(&env, &contract_id, &[symbol_short!("Cancelled")]);
    let cancelled =
        timelock_payload::<TimelockCancelled>(&env, &contract_id, symbol_short!("Cancelled"))
            .expect("TimelockCancelled decodes from its emitted payload");
    assert_eq!(cancelled.schema_version, EVENT_SCHEMA_VERSION);
    let cancelled_bytes = cancelled.clone().to_xdr(&env);
    assert_eq!(
        TimelockCancelled::from_xdr(&env, &cancelled_bytes)
            .expect("TimelockCancelled XDR round-trip"),
        cancelled
    );
}
