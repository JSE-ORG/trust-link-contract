# Soroban Compatibility Matrix

This matrix records the Soroban SDK and environment versions this repository is
known to build and test against. Update this file in the same PR as every
Soroban SDK bump.

## Current Compatibility

| Repo revision | Rust toolchain | WASM target | `soroban-sdk` requirement | Resolved `soroban-sdk` | Resolved env crates | Status |
|---|---|---|---|---|---|---|
| `main` / Unreleased | `stable` from `rust-toolchain.toml` | `wasm32v1-none` | `30` | `30.1.0` | `soroban-env-common` `30.0.1`, `soroban-env-guest` `30.0.1`, `soroban-env-host` `30.0.1` | Requires stellar-cli `30.0.0+` |

## Related Locked Packages

| Package | Version | Source of truth |
|---|---:|---|
| `soroban-sdk` | `30.1.0` | `Cargo.lock` |
| `soroban-sdk-macros` | `30.1.0` | `Cargo.lock` |
| `soroban-env-common` | `30.0.1` | `Cargo.lock` |
| `soroban-env-guest` | `30.0.1` | `Cargo.lock` |
| `soroban-env-host` | `30.0.1` | `Cargo.lock` |
| `soroban-ledger-snapshot` | `30.1.0` | `Cargo.lock` |
| `stellar-xdr` | `30.0.0` | `Cargo.lock` |
| `stellar-strkey` | `1.0.0` | `Cargo.lock` |
| `heapless` | `0.9.4` | `Cargo.lock` |

## Update Policy

Every PR that changes `soroban-sdk` or refreshes Soroban environment crates must:

1. Update the compatibility matrix above.
2. Commit the matching `Cargo.lock` changes.
3. Run `cargo test`.
4. Run `stellar contract build` with stellar-cli v30.0.0+ when the target is
   installed locally or in CI.
5. Note any required Stellar CLI or network protocol constraints in this file.

> **Stellar CLI requirement:** soroban-sdk v30 requires contracts to be built
> with `stellar contract build` from stellar-cli v30.0.0 or newer, which sets
> `STELLAR_CLI_VERSION` and ensures contract specs are shaken correctly.

If a version bump changes event XDR, storage encoding, authorization behavior, or
host budget behavior, document the migration impact in `CHANGELOG.md` and in the
affected reference document.

