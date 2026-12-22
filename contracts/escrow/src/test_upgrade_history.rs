#![cfg(test)]
//! Issue #1458: `DataKey::UpgradeHistory` is a bounded ring buffer of
//! `MAX_UPGRADE_HISTORY_RECORDS` entries. Appends evict the oldest record so
//! the single persistent entry can never grow past Soroban's per-entry
//! serialization budget, and a monotonic `UpgradeCount` keeps `version`
//! increasing even after eviction.

use crate::test_helpers::setup_contract;
use crate::{DataKey, UpgradeRecord, MAX_UPGRADE_HISTORY_RECORDS};
use soroban_sdk::{Address, BytesN, Env, Vec};

fn sample_record(env: &Env, version: u32, by: &Address) -> UpgradeRecord {
    UpgradeRecord {
        wasm_hash: BytesN::from_array(env, &[version as u8; 32]),
        upgraded_at: 1_700_000_000 + u64::from(version),
        upgraded_by: by.clone(),
        version,
    }
}

fn append_n(env: &Env, contract_id: &Address, admin: &Address, n: u32) {
    env.as_contract(contract_id, || {
        for i in 0..n {
            let hash = BytesN::from_array(env, &[i as u8; 32]);
            crate::storage::append_upgrade_record(env, &hash, admin);
        }
    });
}

fn stored_history(env: &Env, contract_id: &Address) -> Vec<UpgradeRecord> {
    env.as_contract(contract_id, || {
        env.storage()
            .persistent()
            .get::<DataKey, Vec<UpgradeRecord>>(&DataKey::UpgradeHistory)
            .unwrap_or(Vec::new(env))
    })
}

#[test]
fn upgrade_history_evicts_oldest_beyond_bound() {
    let env = Env::default();
    env.mock_all_auths();
    let (contract_id, _client, admin, _fee_collector) = setup_contract(&env);

    let total = MAX_UPGRADE_HISTORY_RECORDS + 10;
    append_n(&env, &contract_id, &admin, total);

    let history = stored_history(&env, &contract_id);
    assert_eq!(history.len(), MAX_UPGRADE_HISTORY_RECORDS);

    // Oldest retained record is version 11 (first 10 evicted); versions are
    // contiguous and monotonic via `UpgradeCount`, not the vector length.
    let first = history.get(0).expect("non-empty history");
    let last = history
        .get(MAX_UPGRADE_HISTORY_RECORDS - 1)
        .expect("last record");
    assert_eq!(first.version, 11);
    assert_eq!(last.version, total);
    for i in 1..MAX_UPGRADE_HISTORY_RECORDS {
        let prev = history.get(i - 1).unwrap();
        let cur = history.get(i).unwrap();
        assert_eq!(cur.version, prev.version + 1);
    }
}

#[test]
fn get_upgrade_history_returns_bounded_recent_records() {
    let env = Env::default();
    env.mock_all_auths();
    let (contract_id, client, admin, _fee_collector) = setup_contract(&env);

    append_n(&env, &contract_id, &admin, MAX_UPGRADE_HISTORY_RECORDS + 5);

    let history = client.get_upgrade_history();
    assert_eq!(history.len(), MAX_UPGRADE_HISTORY_RECORDS);
    assert_eq!(
        history.get(0).unwrap().version,
        6,
        "oldest five records must have been evicted"
    );
    assert_eq!(
        history
            .get(MAX_UPGRADE_HISTORY_RECORDS - 1)
            .unwrap()
            .version,
        55
    );
}

#[test]
fn migrate_trims_oversized_legacy_history_and_seeds_version_counter() {
    let env = Env::default();
    env.mock_all_auths();
    let (contract_id, client, admin, _fee_collector) = setup_contract(&env);

    // Simulate a pre-#1458 deployment: an unbounded history written before the
    // ring buffer existed, still at storage version 2.
    env.as_contract(&contract_id, || {
        let mut legacy = Vec::new(&env);
        for i in 1..=70_u32 {
            legacy.push_back(sample_record(&env, i, &admin));
        }
        env.storage()
            .persistent()
            .set(&DataKey::UpgradeHistory, &legacy);
        env.storage()
            .instance()
            .set(&DataKey::StorageVersion, &2_u32);
    });

    client.migrate(&admin);
    assert_eq!(client.get_storage_version(), crate::STORAGE_VERSION);

    let history = client.get_upgrade_history();
    assert_eq!(history.len(), MAX_UPGRADE_HISTORY_RECORDS);
    assert_eq!(history.get(0).unwrap().version, 21);
    assert_eq!(
        history
            .get(MAX_UPGRADE_HISTORY_RECORDS - 1)
            .unwrap()
            .version,
        70
    );

    // `UpgradeCount` was seeded from the pre-trim length (70), so the next
    // appended record continues the sequence at 71 rather than restarting.
    env.as_contract(&contract_id, || {
        let hash = BytesN::from_array(&env, &[0xAB; 32]);
        let version = crate::storage::append_upgrade_record(&env, &hash, &admin);
        assert_eq!(version, 71);
    });
    let history = client.get_upgrade_history();
    assert_eq!(history.len(), MAX_UPGRADE_HISTORY_RECORDS);
    assert_eq!(history.get(0).unwrap().version, 22);
    assert_eq!(
        history
            .get(MAX_UPGRADE_HISTORY_RECORDS - 1)
            .unwrap()
            .version,
        71
    );
}
