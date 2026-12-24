# TrustLink ? Soroban Escrow Contract
# TrustLink Contract (Soroban Escrow)

> Trustless escrow for social commerce on Stellar: funds move only when the contract can prove the requested lifecycle event has happened.

[![CI](https://img.shields.io/github/actions/workflow/status/JSE-ORG/trust-link-contract/ci.yml?branch=main&style=flat-square&logo=githubactions&logoColor=white&label=CI)](https://github.com/JSE-ORG/trust-link-contract/actions/workflows/ci.yml)
[![Tests](https://img.shields.io/badge/tests-334%20passing-success?style=flat-square&logo=rust)](contracts/escrow)
[![Coverage](https://img.shields.io/codecov/c/github/JSE-ORG/trust-link-contract?style=flat-square&logo=codecov&label=coverage)](https://codecov.io/gh/JSE-ORG/trust-link-contract)
[![Crate](https://img.shields.io/badge/crate-v0.1.0-blue?style=flat-square&logo=rust)](contracts/escrow/Cargo.toml)
[![Stellar](https://img.shields.io/badge/Stellar-Soroban-7B68EE?style=flat-square&logo=stellar)](https://stellar.org)
[![Rust](https://img.shields.io/badge/Rust-1.75%2B-orange?style=flat-square&logo=rust)](https://rustup.rs)
[![License: MIT](https://img.shields.io/badge/License-MIT-green?style=flat-square)](LICENSE)

---

## Overview

The TrustLink Escrow Contract is the **trustless vault** of the TrustLink protocol. It holds Stellar assets (USDC and other SEP-41 tokens) in escrow and releases them only when verifiable conditions are met ? buyer confirms delivery, dispute resolver decides, or the shipping window expires.

Buyers and sellers never meet. The contract handles the trust gap.

---

## State Machine

```mermaid
stateDiagram-v2
    [*] --> Pending : create_escrow

    Pending --> Funded : fund_escrow
    Pending --> Canceled : cancel_escrow
    Pending --> Expired : reclaim_expired

    Funded --> Shipped : mark_shipped
    Funded --> Completed : confirm_delivery
    Funded --> Disputed : raise_dispute
    Funded --> RefundRequested : request_refund

    Shipped --> Completed : confirm_delivery
    Shipped --> Completed : auto_release
    Shipped --> Disputed : raise_dispute

    RefundRequested --> Refunded : approve_refund

    Disputed --> PendingFinalization : resolve_dispute / vote

    PendingFinalization --> Completed : finalize_dispute
    PendingFinalization --> Refunded : finalize_dispute
    PendingFinalization --> Disputed : appeal_dispute
```

Key rules:
- **Pending**: seller cancels freely (no money moved); `reclaim_expired` sets state to `Expired` if not funded in time.
- **Funded → Shipped**: only seller can mark shipped.
- **Shipped → Completed**: buyer confirms delivery (after `dispute_deadline`), funds release to seller.
- **Funded or Shipped → Disputed**: buyer raises dispute (before `dispute_deadline`).
- **Funded or Shipped → RefundRequested**: buyer requests refund, which must be approved by seller.
- **Shipped → Completed (auto)**: anyone triggers after delivery is recorded and the delivery-release window elapses. `auto_release` on any non-Shipped state returns `InvalidState`; a completed escrow returns `EscrowAlreadyCompleted`.
- **Disputed → PendingFinalization**: resolver (or M-of-N multi-resolvers) decide outcome.
- **PendingFinalization → Completed/Refunded**: anyone finalizes the dispute after 24-hour appeal window elapses.
- **PendingFinalization → Disputed**: either party can appeal before finalization, resetting the resolution.

See [ARCHITECTURE.md](ARCHITECTURE.md) for the complete state machine with guard conditions and error codes.

---

## Contract Functions

| Function | Auth | Description |
|---|---|---|
| `create_escrow(seller_or_payees, buyer, resolver, token, amount, fee_bps, resolver_fee_bps, shipping_window, notes)` | seller/payees | Creates escrow with optional buyer and notes. |
| `fund_escrow(escrow_id, buyer)` | buyer | Transfers `amount` tokens from buyer to contract, sets `funded_at`. |
| `mark_shipped(escrow_id)` | seller | Sets state to `Shipped`, starts delivery clock at `shipped_at`. |
| `confirm_delivery(escrow_id)` | buyer | Transfers tokens from contract to seller, state ? `Completed`. |
| `raise_dispute(escrow_id)` | buyer | Freezes funds, state ? `Disputed`. Works from `Funded` or `Shipped`. |
| `resolve_dispute(escrow_id, release_to_seller)` | resolver | Transfers to seller or refunds buyer. |
| `auto_release(escrow_id)` | anyone | Requires `Shipped` state, recorded delivery, and the delivery-release window to elapse; non-Shipped states return `InvalidState`, while completed escrows return `EscrowAlreadyCompleted`. |
| `cancel_escrow(escrow_id)` | seller | Only in `Pending` state (no funds moved). |
| `get_escrow(escrow_id) ? EscrowData` | none | Read-only view. |

---

## Data Structures

```rust
pub struct EscrowData {
    pub payees: Vec<Payee>,        // list of payees and their shares
    pub buyer: Option<Address>,    // set when funded, None during Pending
    pub resolvers: ResolverSet,    // resolver configuration (Single, Multi, Fallback)
    pub token: Address,            // Stellar asset contract (USDC etc.)
    pub amount: i128,              // raw units (incl. decimals)
    pub fee_bps: u32,              // creator/escrow fee in basis points
    pub resolver_fee_bps: u32,     // dispute resolution fee in basis points
    pub shipping_window: u64,      // seconds after shipped_at for auto-release
    pub funded_at: u64,            // ledger timestamp when funded (0 if pending)
    pub dispute_deadline: u64,     // deadline for raising disputes (0 if not funded)
    pub shipped_at: u64,           // ledger timestamp when shipped (0 if not shipped)
    pub delivered_at: Option<u64>, // ledger timestamp when delivery confirmed
    pub tracking_id: Option<String>,// tracking reference for delivery
    pub state: EscrowState,        // current lifecycle state of the escrow
    pub notes: Option<String>,     // arbitrary metadata notes
}

pub struct Payee {
    pub address: Address,
    pub bps: u32,                  // share of payout in basis points (100 = 1%)
}

pub enum EscrowState {
    Pending,
    Funded,
    Shipped,
    Completed,
    Disputed,
    RefundRequested,
    Refunded,
    Canceled,
    PendingFinalization,
    Expired,
}
```

---

## Getting Started
This repository contains the **TrustLink escrow smart contract** implemented for **Stellar?s Soroban** runtime, plus a small set of developer tooling and language bindings to interact with the contract.

At a high level, TrustLink replaces ?trust me? payments with a lifecycle that is enforced in code:

- A **seller** creates an escrow agreement.
- A **buyer** funds the escrow by transferring tokens into the contract.
- The **seller** marks the order as shipped.
- The system either:
  - lets the **buyer confirm delivery** (ending the deal), or
  - allows the buyer to **raise a dispute** before a deadline, after which an authorized **resolver/oracle** decides the outcome, or
  - allows **auto-release** after time windows elapse if no dispute remains unresolved.

The core goal is to ensure that each outcome?delivery completion, dispute release, dispute refund, or cancellation?happens via contract-enforced rules with clear authorization boundaries.

---

## Table of Contents

- [1. What is this project?](#1-what-is-this-project)
- [2. Who are the actors?](#2-who-are-the-actors)
- [3. Trust model & oracles](#3-trust-model--oracles)
- [4. Escrow lifecycle (state machine)](#4-escrow-lifecycle-state-machine)
- [5. Contract architecture](#5-contract-architecture)
  - [5.1 Contract entrypoints](#51-contract-entrypoints)
  - [5.2 Storage model](#52-storage-model)
  - [5.3 Events & off-chain indexing](#53-events--off-chain-indexing)
  - [5.4 Token flow (SEP-41)](#54-token-flow-sep-41)
- [6. Fee model](#6-fee-model)
  - [6.1 Fee calculation and fee cap](#61-fee-calculation-and-fee-cap)
  - [6.2 Arbitration fee](#62-arbitration-fee)
  - [6.3 Withdrawing protocol fees](#63-withdrawing-protocol-fees)
- [6.4 Multi-payee rounding dust](#64-multi-payee-rounding-dust)
- [7. Operational controls](#7-operational-controls)
  - [7.1 Pause / unpause](#71-pause--unpause)
  - [7.2 Admin rotation](#72-admin-rotation)
  - [7.3 TTL extension configuration](#73-ttl-extension-configuration)
- [8. Public API reference](#8-public-api-reference)
  - [8.1 Initialization](#81-initialization)
  - [8.2 Escrow management](#82-escrow-management)
  - [8.3 Delivery & dispute flows](#83-delivery--dispute-flows)
  - [8.4 Resolution & auto-release](#84-resolution--auto-release)
  - [8.5 Read-only views](#85-read-only-views)
- [9. Error codes](#9-error-codes)
- [10. Security considerations](#10-security-considerations)
  - [10.1 Authorization boundaries](#101-authorization-boundaries)
  - [10.2 Reentrancy in Soroban](#102-reentrancy-in-soroban)
  - [10.3 Arithmetic & overflow safety](#103-arithmetic--overflow-safety)
  - [10.4 Trust assumptions & failure modes](#104-trust-assumptions--failure-modes)
- [11. Testing strategy](#11-testing-strategy)
- [12. Repository layout](#12-repository-layout)
- [13. TypeScript bindings & client usage](#13-typescript-bindings--client-usage)
- [14. Contributing](#14-contributing)
- [15. License](#15-license)

---

## 1. What is this project?

TrustLink is a **trustless escrow protocol** designed for **peer-to-peer social commerce**. In typical social commerce scenarios?payments initiated through DMs, chats, or lightweight marketplace workflows?buyer and seller rarely share a traditional, enforceable contract. Disputes are commonly handled manually and inconsistently.

This smart contract enforces payment outcomes on-chain.

### The contract?s purpose

The contract is the **escrow vault and arbitration enforcement layer**. It:

- accepts token deposits from a buyer into contract-held escrow state,
- releases funds to a seller only after delivery-related lifecycle transitions,
- supports dispute raising by the buyer within a time window,
- finalizes disputed escrows by requiring a resolver oracle to sign `resolve_dispute`,
- supports **auto-release** after time windows elapse (permissionless triggering),
- supports a global pause flag for operational safety.

### What ?trustless? means here

?Trustless? does not mean ?no trust anywhere.? Instead, it means that the protocol eliminates the need to trust a custodian to move funds correctly. With the exception of the dispute resolver/oracle?s judgment, outcomes are determined by:

- deterministic state machine transitions,
- deterministic token transfer logic, and
- deterministic time checks using ledger timestamps.

Because all transfers are initiated by contract code, there is no discretionary third party movement of funds.

---

## 2. Who are the actors?

TrustLink defines several distinct roles:

1. **Seller**
   - Creates the escrow agreement.
   - Marks the escrow as shipped.
   - Receives the payout on success.

2. **Buyer**
   - Funds the escrow.
   - Confirms delivery (ending the escrow).
   - Raises disputes (within the deadline).

3. **Resolver** (oracle for dispute finality)
   - Only role that can finalize an escrow once it enters `Disputed`.
   - Resolver address is stored per escrow at creation time.

4. **Admin** (operational control)
   - Pauses/unpauses the contract.
   - Rotates admin address.
   - Configures default fee parameters and arbitration fee.

5. **Fee Collector**
   - Receives protocol fee withdrawals.

6. **Any caller**
   - Can trigger `auto_release` once the escrow satisfies time conditions.

---

## 3. Trust model & oracles

The repository includes `ORACLE_TRUST_MODEL.md`, which documents the central trust assumptions. Summarizing that document in code terms:

### 3.1 Resolver trust

When the buyer raises a dispute, the contract stores an evidence hash and metadata, but it cannot verify the underlying evidence (shipments, courier records, legal documents). Real-world verification is impossible for on-chain code without trusted inputs.

Therefore, the contract embeds a resolver oracle address per escrow and requires the resolver to authenticate the dispute outcome using Soroban?s `require_auth()`.

If the resolver key is compromised, the attacker can finalize disputes in any direction by signing `resolve_dispute`.

Mitigations recommended by the repository documentation:

- use multisig or hardened accounts for the resolver,
- ensure strong key management and liveness monitoring,
- treat evidence hashes as commitments to off-chain evidence rather than verifiable on-chain content.

### 3.2 Admin trust

Admin can pause the contract and update fee parameters. Admin compromises primarily affect liveness and economics, not the ability for arbitrary accounts to move escrow funds.

---

## 4. Escrow lifecycle (state machine)

The escrow lifecycle is a finite state machine. The escrow states are defined in `contracts/escrow/src/types.rs`:

- `Pending` — the escrow exists but holds no funds yet; the seller may cancel it, and it becomes `Expired` if `reclaim_expired` runs after the expiry window.
- `Funded` — the buyer deposited `amount`; the dispute window is open and the seller may `mark_shipped`.
- `Shipped` — the seller recorded a tracking id; the delivery window is running toward auto-release.
- `Completed` — funds were released to the payees (buyer confirmed delivery, `auto_release` fired, or a dispute was finalized for the seller).
- `Disputed` — the buyer opened a dispute; funds are frozen pending a resolver decision.
- `RefundRequested` — the buyer asked for a refund; the seller must approve it, which moves the escrow to `Refunded`.
- `Refunded` — the amount was returned to the buyer.
- `Canceled` — the escrow was canceled before funding; no money ever moved.
- `PendingFinalization` — a resolution is recorded and the appeal window is running; `finalize_dispute` settles it.
- `Expired` — a `Pending` escrow was reclaimed past its expiry without ever being funded.

The transition graph for these ten states is shown in the [state machine diagram](#state-machine) above.

### Build & Test

- Rust 1.75+
- [Stellar CLI](https://developers.stellar.org/docs/tools/stellar-cli) 30+
- wasm32v1-none target (`rustup target add wasm32v1-none`)

```bash
# Build for Soroban
stellar contract build --package trustlink-escrow

# Run the unit tests (fast local loop)
make test

# Run every test target — unit tests + integration suites (what CI enforces)
make test-all
```

Unit tests run against the mock `Env`. For end-to-end coverage against a real
Soroban network (Testnet by default) ? deploy, fund, and drive each lifecycle
path while asserting on-chain state ? use the idempotent scripts in
[`e2e/`](e2e/README.md):

```bash
cd e2e && ./run_all.sh
```

### Local devnet

`scripts/start-testnet.sh` brings up a self-contained Stellar QuickStart
devnet, deploys and initializes the contract, and seeds escrows covering the
Pending / Funded / Shipped / Disputed states. It is idempotent ? re-running it
reuses the container, identities and deployment:

```bash
make testnet                      # start + deploy + seed
source .stellar/local-testnet/local-testnet.env
make testnet-stop                 # tear down
```

### Fuzzing

Eight `cargo-fuzz` harnesses cover the public entry points. They are compiled
and smoke-run on every push by [`.github/workflows/fuzz.yml`](.github/workflows/fuzz.yml),
with longer runs on a nightly schedule. See
[`contracts/escrow/fuzz/README.md`](contracts/escrow/fuzz/README.md):

```bash
make fuzz-build                   # compile all targets
FUZZ_TIME=60 make fuzz            # run each target for 60s
```

### State transitions in practice

1. **Creation**
   - `create_escrow` creates a new escrow record and sets state to `Pending`.

2. **Funding**
   - `fund_escrow` requires buyer auth.
   - State must be `Pending`.
   - Tokens are transferred from buyer to the contract.
   - State becomes `Funded`.
   - `funded_at` and `dispute_deadline` are recorded.

3. **Shipping**
   - `mark_shipped` requires seller auth.
   - State must be `Funded`.
   - `tracking_id` is saved (bounded length).
   - State becomes `Shipped`.

4. **Delivery confirmation**
   - `confirm_delivery` requires buyer auth.
   - Allowed from `Funded` and `Shipped`.
   - Requires `ledger.timestamp() >= dispute_deadline`.
   - Transfers payout to the seller.
   - State becomes `Completed`.

5. **Dispute raising**
   - `raise_dispute` requires buyer auth.
   - Allowed from `Funded` and `Shipped`.
   - Requires `ledger.timestamp() < dispute_deadline`.
   - Stores dispute metadata including `evidence_hash`.
   - State becomes `Disputed`.

```bash
stellar keys generate --global deployer --network testnet

stellar contract deploy \
  --wasm target/wasm32v1-none/release/trustlink_escrow.wasm \
  --source deployer \
  --network testnet

# ? outputs CONTRACT_ID, save it
```

### Invoke Examples

```bash
# Create escrow (buyer is optional in the contract; pass one to restrict funding)
stellar contract invoke \
  --id $CONTRACT_ID --source seller --network testnet -- \
  create_escrow \
  --seller_or_payees $SELLER_ADDR \
  --buyer $BUYER_ADDR \
  --resolver $RESOLVER_ADDR \
  --token $USDC_CONTRACT \
  --amount 50000000 \
  --fee_bps 50 \
  --resolver_fee_bps 50 \
  --shipping_window 604800 \
  --notes "optional note, max 500 chars"

# Fund escrow (buyer connects wallet)
stellar contract invoke \
  --id $CONTRACT_ID --source buyer --network testnet -- \
  fund_escrow \
  --escrow_id 1 \
  --buyer $BUYER_ADDR

# Mark shipped
stellar contract invoke \
  --id $CONTRACT_ID --source seller --network testnet -- \
  mark_shipped \
  --escrow_id 1
```

### Usage Examples

#### Create escrow
```bash
stellar contract invoke \
  --id $CONTRACT_ID --source seller --network testnet -- \
  create_escrow \
  --seller_or_payees $SELLER_ADDR \
  --buyer $BUYER_ADDR \
  --resolver $RESOLVER_ADDR \
  --token $USDC_CONTRACT \
  --amount 50000000 \
  --fee_bps 50 \
  --resolver_fee_bps 50 \
  --shipping_window 604800 \
  --notes "optional note, max 500 chars"
```

The full signature and the guards each argument is checked against are in
[8.2 Escrow management](#82-escrow-management).

#### Fund escrow
```bash
stellar contract invoke \
  --id $CONTRACT_ID --source buyer --network testnet -- \
  fund_escrow \
  --escrow_id 1 \
  --buyer $BUYER_ADDR
```

#### Confirm delivery
```bash
stellar contract invoke \
  --id $CONTRACT_ID --source buyer --network testnet -- \
  confirm_delivery \
  --escrow_id 1
```

#### Raise dispute
```bash
stellar contract invoke \
  --id $CONTRACT_ID --source buyer --network testnet -- \
  raise_dispute \
  --escrow_id 1 \
  --reason "Item not as described" \
  --description "The received item differs from the listing." \
  --evidence_hash $EVIDENCE_HASH
```

#### Resolve dispute (release to seller)
```bash
stellar contract invoke \
  --id $CONTRACT_ID --source $RESOLVER_ADDR --network testnet -- \
  resolve_dispute \
  --escrow_id 1 \
  --release_to_seller true
```

---

## Test Coverage (16 tests)

| Test | What it verifies |
|---|---|
| `test_create_escrow` | All fields set correctly, id increments |
| `test_fund_escrow` | Tokens move to contract, state ? Funded |
| `test_mark_shipped` | State ? Shipped, shipped_at set |
| `test_confirm_delivery` | Full happy path: create ? fund ? ship ? confirm |
| `test_raise_dispute_after_funded` | Dispute from Funded state |
| `test_raise_dispute_after_shipped` | Dispute from Shipped state |
| `test_raise_and_resolve_dispute_release_to_seller` | Resolver releases to seller |
| `test_raise_and_resolve_dispute_refund_buyer` | Resolver refunds buyer |
| `test_auto_release` | Auto-release after shipping window elapses |
| `test_cancel_escrow` | Cancel in Pending state |
| `test_fund_non_pending_escrow_fails` | Double-fund prevention |
| `test_confirm_delivery_before_shipped_fails` | Can't confirm before ship |
| `test_auto_release_before_window_fails` | Can't auto-release too early |
| `test_auto_release_before_shipped_fails` | Can't auto-release before shipped |
| `test_cancel_after_fund_fails` | Can't cancel after funding |
| `test_multiple_escrows` | Independent escrows, correct balances |

---

## Project Structure

```
contracts/escrow/
??? Cargo.toml
??? src/
    ??? lib.rs       # Contract + events + storage (single module)
    ??? test.rs      # All 16 tests
```

---

## Security Notes

- **Re-entrancy**: Soroban's execution model prevents re-entrancy by design.
- **Access control**: Every state-mutating function validates auth via `require_auth()`.
- **Overflow**: Arithmetic uses `i128` with Soroban's checked operations.
- **No admin key**: The dispute `resolver` is set per-escrow at creation, not a global key.

> This contract has not been formally audited. Use on mainnet at your own risk.

Please see our [Responsible Disclosure Policy](SECURITY.md#responsible-disclosure-policy) if you wish to report a vulnerability.

---

## Roadmap

- [x] Core escrow state machine (Pending ? Funded ? Shipped ? Completed / Disputed)
- [x] SEP-41 token support (USDC, native assets)
- [x] Auto-release after shipping window
- [x] Dispute + resolver flow
- [x] Escrow cancellation
- [ ] Multi-asset support with per-escrow token choice
- [ ] Buyer-initiated refund before shipment
- [ ] On-chain dispute evidence hash
- [ ] Formal security audit

---

## License

MIT ? TrustLink Contributors
6. **Dispute resolution**
   - `resolve_dispute` requires resolver auth.
   - Allowed only from `Disputed`.
   - Applies configured arbitration fee.
   - Transfers net payout based on resolution type.
   - Updates both escrow state and dispute status.

7. **Auto-release**
   - `auto_release` is permissionless.
   - Allowed only from `Shipped` after delivery is recorded and the delivery-release window elapses.
   - Returns `InvalidState` from non-Shipped states, except `Completed`, which returns `EscrowAlreadyCompleted`.
   - Transfers payout to the seller.
   - State becomes `Completed`.

8. **Cancellation**
   - `cancel_escrow` requires seller auth.
   - Allowed only in `Pending`.
   - Sets state to `Canceled`.

The contract also includes an auditing helper `transition_state` in `lib.rs` to express allowed transitions in one place.

---

## 5. Contract architecture

### 5.1 Contract entrypoints

The contract implementation is in:

- `contracts/escrow/src/lib.rs`

This file defines the Soroban contract (`#[contract] pub struct Escrow;`) and a set of `#[contractimpl]` methods.

The entrypoints split into:

- **Initialization and admin actions**
- **Escrow creation and lifecycle actions**
- **Dispute actions**
- **Resolution actions**
- **Read-only query functions**

Each state-mutating method generally follows a pattern:

1. ensure contract is not paused (except some admin/oracle methods depending on call path),
2. load escrow data from persistent storage,
3. check the escrow state and time conditions,
4. verify caller authorization using `require_auth()` on the expected address,
5. perform token transfers via SEP-41 token client,
6. persist updated state and emit events.

### 5.2 Storage model

The contract stores global configuration and counters in **instance storage** and escrow/dispute records in **persistent storage**.

Keys are defined in `contracts/escrow/src/types.rs`:

- `DataKey::Admin`
- `DataKey::Escrow(u64)`
- `DataKey::EscrowCounter`
- `DataKey::Dispute(u64)`
- `DataKey::Paused`
- `DataKey::FeeCollector`
- `DataKey::ArbitrationFee`
- `DataKey::DefaultFeeBps`
- totals such as `DataKey::TotalCompleted`, `DataKey::TotalDisputed`, etc.

TTL extension is configurable (instance key `DataKey::TtlExtensionLedgers`) and is applied when saving/loading escrow and dispute records.

### 5.3 Events & off-chain indexing

Events are defined in `contracts/escrow/src/events.rs`.

Each meaningful lifecycle step emits an event (examples):

- `EscrowCreated`
- `EscrowFunded`
- `EscrowShipped`
- `EscrowCompleted`
- `EscrowCanceled`
- `DisputeRaised`
- `DisputeResolved`
- `AutoReleased`

Payout event amounts are **pre-fee gross values**, not the net amounts transferred:

- `EscrowCompleted.amount` is the gross escrowed amount before the protocol fee. Derive the net payout as `amount - floor(amount * fee_bps / 10_000)`.
- `DisputeResolved.amount` is the escrow balance after arbitration/resolver fees and before the platform/protocol fees. The recipient payout is `amount - platform_fee - protocol_fee`, where the protocol fee is `floor((amount + arbitration_fee + resolver_fee) * fee_bps / 10_000)`.

The indexer exposes `deriveNetAmount` and `deriveDisputeNetAmount` in `indexer/src/types.ts` for these derivations.

The tests include numerous snapshot JSON files under `contracts/escrow/test_snapshots/?` that strongly suggests events are checked for stability and correctness.

For backend oracle/indexer designs, the recommended workflow is:

- subscribe to events,
- build a local state index keyed by `escrow_id`,
- present reconciliation views for dispute, deadlines, and payout status.

### 5.4 Token flow (SEP-41)

The escrow contract is token-agnostic, using SEP-41 token interface clients. All token operations are mediated via:

- `soroban_sdk::token::Client`

```mermaid
sequenceDiagram
    participant Buyer
    participant Contract
    participant Seller_Payees as Seller / Payees
    participant Fee_Collector

    Note over Buyer,Fee_Collector: Happy path (fund ? confirm delivery / auto_release)
    Buyer->>Contract: fund_escrow (transfer amount)
    Buyer->>Contract: confirm_delivery (or auto_release triggers)
    Contract->>Fee_Collector: transfer protocol fee (fee_bps)
    Contract->>Seller_Payees: transfer net amount (split by payee bps)

    Note over Buyer,Fee_Collector: Dispute resolution path
    Buyer->>Contract: fund_escrow (transfer amount)
    Buyer->>Contract: raise_dispute
    Contract-->>Contract: state ? Disputed
    Note over Contract: resolve_dispute / vote ? PendingFinalization
    Buyer->>Contract: finalize_dispute (after appeal window)
    Contract->>Contract: state ? Completed or Refunded (saved before transfers)
    Contract->>Fee_Collector: transfer platform fee (optional)
    Contract->>Fee_Collector: transfer protocol fee (fee_bps)
    alt Release to seller
        Contract->>Seller_Payees: transfer net amount
    else Refund to buyer
        Contract->>Buyer: transfer net amount
    end
```

Token transfers occur in:

- `fund_escrow`: buyer ? contract
- `confirm_delivery`: contract ? payees (payout split based on basis points) + contract ? fee collector
- `auto_release`: contract ? payees (payout split based on basis points) + contract ? fee collector
- `resolve_dispute`: contract ? payees (payout split based on basis points) or buyer + contract ? fee collector

The payout logic is governed by `transfer_with_protocol_fee`, which splits the net amount (after fee deduction) among the list of payees:

- fee = amount * fee_bps / 10_000 (basis points)
- net_total = amount - fee
- payee_payout = net_total * payee.bps / 10_000

and transfers each `payee_payout` to the respective payee address and `fee` directly to the configured fee collector in the same call ? the protocol fee never accumulates in the contract. The sum of basis points (bps) across all payees must equal exactly 10,000 (100%).

The arbitration fee is handled as a separate deduction in `resolve_dispute`.
### 6.4 Multi-payee rounding dust

When a payout is split across multiple payees, the contract calculates floor-rounded amounts for secondary payees and assigns the remaining net amount to the first payee. This preserves total payout conservation while making the rounding policy deterministic. The maximum bias is bounded by `N - 1` stroops for `N` payees because each secondary payee can contribute at most one truncated stroop of dust.

**Dust-to-first-payee policy.** Payees `1..N` (every payee except `payees[0]`) receive `floor(net * bps / 10000)`; `payees[0]` receives `net` minus the sum of those floored amounts. Dust is therefore always credited to the first payee, never to the others, so for multi-payee splits the first payee is systematically favoured by strictly less than `N - 1` stroops (at most `N - 1`) per payout. For a single payee there is no dust. Order the payees list accordingly if this bias matters to you. No stroop is lost or created: the payouts always sum exactly to `net`.

**Zero-share payouts.** When `floor(net * bps / 10000)` is `0` for a secondary payee, the contract does not issue a token transfer to that address; the skipped stroops stay in the primary payee's remainder. Indexers should use `calculate_multi_payee_allocations` (or listen for the diagnostic `PayeeShareSkipped` event) rather than assuming every listed payee receives a transfer. As a rule of thumb, a secondary payee needs `net * bps >= 10_000` for a 1-stroop payout (e.g. `1 bps` requires `net >= 10_000` stroops).

---

## 6. Fee model

### 6.1 Fee calculation and fee cap

The contract enforces a fee cap with `MAX_FEE_BPS = 300`, i.e. 3%.

Escrow creation accepts a `fee_bps` parameter, and `create_escrow` rejects any value above the cap.

Additionally, the contract can update a default fee via admin (`set_fee`) stored in `DataKey::DefaultFeeBps`. (Per-escrow fee is passed at creation time.)

The `transfer_with_protocol_fee` helper uses checked arithmetic to avoid silent overflows.

### 6.2 Arbitration fee

Dispute resolution uses an arbitration fee configured on-chain as `ArbitrationFee`.

`resolve_dispute` reads the arbitration fee, checks that the escrow?s `amount` covers it, subtracts it from `escrow.amount`, and tracks total arbitration fees per token.

This creates the effect that arbitration resolution payouts are reduced by arbitration fee before applying the protocol fee model.

### 6.3 Protocol fee delivery

The protocol fee is forwarded to the configured fee collector (`DataKey::FeeCollector`) directly at payout time via `transfer_with_protocol_fee` ? it never accumulates in the contract's own token balance, so there is no separate admin sweep step.

---

## 7. Operational controls

### 7.1 Pause / unpause

Pause is stored as `DataKey::Paused`.

When paused, state-mutating escrow operations refuse execution via `ensure_not_paused`.

The pause behavior is tested in `test_pause.rs` and corresponding snapshots.

### 7.2 Admin rotation

Admin rotation is performed by `queue_set_admin(new_admin)` followed by
`execute_set_admin(new_admin)` after the timelock delay (the `set_admin(new_admin)`
helper exists only in test builds).

A two-step alternative, `set_pending_admin(new_admin)` followed by
`accept_admin()` from the new address, transfers ownership only after the
recipient proves key ownership; the old admin stays in control until then.
See [ADMIN.md → Two-step acceptance](ADMIN.md#two-step-acceptance-set_pending_admin--accept_admin).

Only the current admin can queue a rotation; rotation emits an `AdminRotated`
event. As part of the rotation every queued timelock proposal from the previous
admin is purged from storage and a `TimelockCancelled` event is emitted for each
one, so the incoming admin starts with a clean governance slate. See
[ADMIN.md → Automatic invalidation on admin rotation](ADMIN.md#automatic-invalidation-on-admin-rotation).

This is useful to recover from lost keys and to evolve operational security posture.

### 7.3 TTL extension configuration

Soroban storage entries can expire if not extended.

The contract uses:

- a default TTL extension value
- a configurable override via `set_ttl_extension(ledgers)`

The helper functions in `lib.rs` apply TTL extension after reading from persistent storage and when writing back.

This reduces the chance of long-lived escrow entries expiring unexpectedly.

---

## 8. Public API reference

This section provides an ?operator?s view? of the contract methods as they appear in:

- `contracts/escrow/src/lib.rs`
- TypeScript bindings under `bindings/src`

### 8.1 Initialization

#### `initialize(admin, fee_collector, arbitration_fee)`

- **Guard:** only allowed when not initialized (checks existence of `DataKey::Admin`).
- **Effects:** sets:
  - `DataKey::Admin`
  - `DataKey::FeeCollector`
  - `DataKey::ArbitrationFee`
  - `DataKey::EscrowCounter = 1`
  - `DataKey::Paused = false`

A second call panics in current implementation.

### 8.2 Escrow management

#### `create_escrow(seller_or_payees, buyer, resolver, token, amount, fee_bps, resolver_fee_bps, shipping_window, notes)`

The production entry point. The first argument is polymorphic: it accepts either
a single seller `Address` or a `Vec<Payee>` (`{ address, bps }` shares summing
to 10,000 bps) to split the payout across multiple payees.

- **Auth:** the first payee's `require_auth()` — the seller in the single-address form.
- **Guards:** not paused; `amount` within the admin-configured `[min_amount, max_amount]` bounds; `fee_bps` and `resolver_fee_bps` each <= 300; `shipping_window` in `[1, 63_072_000]` seconds; `notes` <= 500 characters; resolver distinct from every payee and from the buyer (`ConflictingRoles` otherwise); resolver present in the approved registry when strict mode is enabled (`UnauthorizedResolver` otherwise); `token` on the allowlist when the allowlist is enabled (`TokenNotAllowed` otherwise); at most 10 payees whose `bps` sum to exactly 10,000 (`PayeeBpsMismatch` otherwise).
- **Effects:**
  - creates new escrow record with unique id from `EscrowCounter`,
  - resolver set configured as `ResolverSet::Single(resolver)`,
  - state = `Pending`,
  - `buyer` is stored as given: `None` leaves the escrow open for anyone to fund, while `Some(buyer)` restricts funding to that address (`fund_escrow` rejects any other caller with `NotAuthorizedBuyer`),
  - `notes` is stored as the empty string when `None` is passed,
  - dispute deadline and funding fields set to zero defaults.

#### `create_escrow_with_fallback(seller, buyer, primary_resolver, backup_resolver, dispute_deadline, token, amount, fee_bps, shipping_window)`

- **Auth:** `seller.require_auth()`.
- **Guards:** amount >= `MIN_ESCROW_AMOUNT`, amount <= `MAX_ESCROW_AMOUNT`, fee_bps <= 300, no role conflicts, primary != backup, `dispute_deadline <= now + MAX_FALLBACK_DEADLINE_OFFSET` (39 days), not paused.
- **Effects:**
  - creates escrow with `ResolverSet::Fallback(FallbackResolver { primary, backup, dispute_deadline })`,
  - primary resolver can resolve disputes immediately upon dispute,
  - backup resolver can resolve disputes once `ledger.timestamp() >= dispute_deadline`,
  - state = `Pending`.

#### `create_escrow_multi(seller, buyer, resolvers, threshold, token, amount, fee_bps, shipping_window)`

- **Auth:** `seller.require_auth()`.
- **Guards:** amount > 0, fee_bps <= 300, resolvers non-empty and unique, 0 < threshold <= resolvers.len(), not paused.
- **Effects:**
  - creates escrow with `ResolverSet::Multi(MultiResolver { resolvers, threshold })`,
  - disputes resolved via M-of-N voting tally,
  - state = `Pending`.

#### `cancel_escrow(escrow_id)`

- **Auth:** seller require auth (escrow.seller).
- **Guards:** escrow must be in `Pending`.
- **Effects:** state = `Canceled` and emits `EscrowCanceled`.

### 8.3 Delivery & dispute flows

#### `fund_escrow(escrow_id, buyer)`

- **Auth:** buyer require auth.
- **Guards:** escrow in `Pending`.
- **Effects:**
  - sets escrow.buyer = Some(buyer)
  - state = `Funded`
  - records `funded_at` and `dispute_deadline`
  - transfers escrow amount into contract
  - emits `EscrowFunded`.

#### `mark_shipped(escrow_id, tracking_id)`

- **Auth:** seller require auth.
- **Guards:** escrow in `Funded`, tracking_id length <= 64.
- **Effects:** state = `Shipped`, store tracking id, emit `EscrowShipped`.

#### `record_delivery(escrow_id)`

- **Auth:** admin require auth.
- **Guards:** escrow must be `Shipped`.
- **Effects:** writes `delivered_at` and emits `DeliveryRecorded`.

Whether clients use this function depends on the deployment; the contract also provides `confirm_delivery` that directly completes escrow based on dispute deadline.

#### `confirm_delivery(escrow_id)`

- **Auth:** buyer require auth.
- **Guards:** escrow in `Funded` or `Shipped`, and the dispute window has closed (`ledger.timestamp >= dispute_deadline`).
- **Effects:** transfers net amount to seller using protocol fee logic, sets `state = Completed`, increments totals, emits `EscrowCompleted`.

#### `raise_dispute(escrow_id, reason, description, evidence_hash)`

- **Auth:** buyer require auth.
- **Guards:** escrow in `Funded` or `Shipped`, and `ledger.timestamp < dispute_deadline`.
- **Effects:**
  - sets `state = Disputed`
  - persists `DisputeData` with `BytesN<32>` evidence hash and metadata
  - emits `DisputeRaised`.

#### `reject_delivery_proposal(escrow_id)` and `reject_delivery_proposal_with_dispute(escrow_id, raise_dispute, reason, evidence_hash)`

- **Auth:** buyer require auth.
- **Guards:** a delivery proposal must be pending. When `raise_dispute` is true, `reason` and `evidence_hash` are required and validated using the same allowed reason set and non-zero evidence digest rules as `raise_dispute`; the dispute window must still be open.
- **Effects:** both entry points delete the proposal and emit `DeliveryProposalCancelled`. The original `reject_delivery_proposal` remains available for clients that only want to cancel the proposal. The enhanced entry point, when `raise_dispute` is true, also transitions the escrow to `Disputed`, records an active dispute with an empty description, and emits `DisputeRaised` in the same transaction. Invalid input leaves the proposal and escrow unchanged.

### 8.4 Resolution & auto-release

#### `resolve_dispute(escrow_id, resolution)`

- **Auth:** resolver require auth.
- **Guards:** escrow in `Disputed`.
- **Effects:**
  - subtract arbitration fee from escrow amount
  - transfers net remainder based on resolution direction:
    - `Release` ? seller
    - `Refund` ? buyer
  - sets escrow state `Completed` or `Refunded`
  - updates dispute status to `Resolved`
  - emits `DisputeResolved`.

#### `auto_release(escrow_id)`

- **Auth:** none.
- **Guards:** escrow is `Shipped`, delivery is recorded, no dispute is active,
  and the delivery-release window (`delivered_at + DELIVERY_RELEASE_WINDOW`)
  has elapsed.
- **Effects:** transfers net amount to seller, sets `state = Completed`, emits `AutoReleased`.

### 8.5 Read-only views

- `get_escrow(escrow_id)`: returns `EscrowData`.
- `get_dispute(escrow_id)`: returns `Option<DisputeData>` (or None if no dispute exists for the escrow ID).
- `get_escrows_by_buyer(buyer)`: iterates from 1 to `EscrowCounter-1`, collects matching buyer escrows.
  - This is convenient for clients, but can be expensive as escrow count grows.
- `get_fee_config()`: returns fee collector and max fee.
- `get_contract_config()`: returns admin, default fee bps, fee collector, and escrow count.
- `get_stats()`: returns counters for created/completed/disputed/refunded.

---

## 9. Error codes

The contract uses Soroban typed errors, defined as the `ContractError` enum in
`contracts/escrow/src/errors.rs`. The numeric values are stable ABI — they are
part of the deployed contract interface and must never be renumbered.

**The canonical reference is [`ERROR_CODES.md`](ERROR_CODES.md).** That file
lists every error code with its numeric value, the exact condition that
triggers it, and the remediation for it. It is the single source of truth for
error handling — read it rather than relying on a partial list here.

The TypeScript bindings mirror the same enum in
[`bindings/src/errors.ts`](bindings/src/errors.ts); `scripts/check-error-codes.mjs`
enforces that the two stay in sync in CI, and
[`bindings/src/errors.ts`](bindings/src/errors.ts) additionally maps codes to
typed exceptions for client applications.

Client applications should handle these errors by showing user-friendly messages
or by retrying/correcting inputs depending on the code.

---

## 10. Security considerations

This contract?s security is primarily a combination of:

- correct authorization checks,
- strict state-machine guards,
- deterministic time windows,
- safe arithmetic,
- careful token transfer handling.

Additional security reasoning is documented in `REENTRANCY_ANALYSIS.md`.

### 10.1 Authorization boundaries

Across entrypoints, the contract requires the expected signer:

- seller calls require seller auth,
- buyer calls require buyer auth,
- resolver calls require resolver auth,
- admin calls require admin auth.

This ensures that even if someone can guess or discover an escrow id, they cannot move escrow funds without the correct signature.

### 10.2 Reentrancy in Soroban

Classic EVM external reentrancy patterns rely on the callee executing attacker-controlled callbacks while the caller is mid-execution.

Soroban?s execution model prevents classic external reentrancy patterns. The included `REENTRANCY_ANALYSIS.md` explains why: nested invocation frames are host-managed and there is no ability to inject callbacks that can re-enter the caller mid-frame.

Even so, the contract still enforces good internal structure:

- precondition checks before transfers,
- state transitions that make repeated calls invalid,
- checked arithmetic.

### 10.3 Arithmetic & overflow safety

The contract enables overflow-checking in the Rust release profile (`overflow-checks = true`).

Additionally, `deduct_and_transfer` uses checked operations and returns typed errors instead of panicking.

### 10.4 Trust assumptions & failure modes

TrustLink has explicit operational trust points:

- The resolver is required for dispute finality.
- Admin keys can pause the contract and update fees.

The protocol is therefore not purely ?no trust ever,? but it is structured so that trust is limited to clearly defined roles with explicit authentication.

The repository includes further guidance in `ORACLE_TRUST_MODEL.md`.

### 10.5 Dependency Security Scanning

This repository uses `cargo-audit` in CI to automatically detect vulnerable Rust dependencies on every push and pull request.

---

## 11. Testing strategy

The escrow contract has an extensive test suite in:

- `contracts/escrow/src/test.rs`
- multiple `test_*.rs` modules and snapshots.

A non-exhaustive list of what is covered by the repository test files and snapshot folders:

- correct escrow id behavior and counter monotonicity,
- fee bounds and fee update behavior,
- string length validation for `tracking_id` and dispute description,
- dispute timing boundaries and error cases,
- arbitration fee deduction semantics,
- auto-release timing and state constraints,
- admin rotation and admin auth enforcement,
- pause/unpause behavior and blocked mutations,
- TTL behavior.

Snapshot JSONs suggest the tests verify event payloads and/or numeric outputs to prevent regressions.

---

## 12. Repository layout

Important files and directories:

- `Cargo.toml` and `Cargo.lock`: workspace and dependencies.
- `ARCHITECTURE.md`: overall architectural description.
- `ORACLE_TRUST_MODEL.md`: resolver and oracle trust assumptions.
- `REENTRANCY_ANALYSIS.md`: reentrancy security rationale.
- `CONTRIBUTING.md`: contribution workflow.
- `contracts/escrow/`: Soroban escrow contract workspace member.
- `bindings/`: TypeScript bindings package.

Key contract source files:

- `contracts/escrow/src/lib.rs`: contract logic and entrypoints.
- `contracts/escrow/src/types.rs`: states, storage keys, errors, data structures.
- `contracts/escrow/src/events.rs`: event types and emitters.

---

## 13. TypeScript bindings & client usage

The repository provides ABI bindings in `bindings/`. These include:

- a typed `EscrowClient` in `bindings/src/client.ts`
- data types mirroring contract structs (see `bindings/src/types.ts`)
- a transport abstraction (`ContractTransport`) that you can wire to RPC/invocation tooling.

### How clients interact

The typical client flow:

1. Connect to a Soroban RPC endpoint.
2. Prepare and sign a transaction with the appropriate account.
3. Invoke a contract method by name, passing ABI-encoded arguments.
4. Parse return values and handle typed errors.

The `EscrowClient` class is intentionally thin: it forwards method names to the transport layer.

---

## 14. Contributing

Contribution guidelines are in `CONTRIBUTING.md`.

Recommended workflow:

- format with `make fmt` (check with `make fmt-check`),
- lint with `make clippy` (the canonical gate — identical to the pre-commit hook and CI),
- run tests with `make test-all` (unit + integration suites),
- ensure CI passes before opening a PR.

The repository participates in the **Stellar Wave Program**, and the docs describe issue labels and contribution points.

---

## 15. License

MIT ? TrustLink Contributors

---

## Appendix: Contract design notes (quick reference)

### Time windows and bounds (as constants in code)

- `DISPUTE_WINDOW = 172_800` seconds (2 days)
- `MAX_FEE_BPS = 300` (3%)
- `DEFAULT_TTL_EXTENSION = 120_960` ledgers
- `MAX_TRACKING_ID_LEN = 64` characters
- `MAX_DESCRIPTION_LEN = 256` characters

### Evidence hash handling

`raise_dispute` stores a `BytesN<32>` evidence hash.

The contract commits to the hash, but does not validate evidence content. The resolver is trusted to interpret the evidence off-chain (based on the repository?s trust model).

---

End of README.

### Running E2E Tests
To run the end-to-end lifecycle testing scripts against testnet, run:
```bash
make e2e
```
