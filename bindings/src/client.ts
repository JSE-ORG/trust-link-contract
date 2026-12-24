import {
  type AddressLike,
  type Bytes32,
  type ContractConfig,
  type ContractStats,
  type ContractCall,
  type ContractSymbol,
  type DisputeData,
  type EvidenceEntry,
  type EscrowData,
  type EscrowInput,
  type FeeConfig,
  type Message,
  type Payee,
  type PublicContractConfig,
  type ResolutionType,
  type TimelockProposal,
  type TokenEntry,
  TimelockOperation,
} from "./types.js";
import { EscrowBatch } from "./batch.js";

// `EscrowBatch` and `createBatch` live in `./batch.ts`; re-exported here so
// `import { EscrowBatch, createBatch } from ".../client.js"` keeps working.
export { EscrowBatch, createBatch } from "./batch.js";

/**
 * Transport abstraction the client delegates every entry-point call to.
 *
 * Implementations decide how `method` + `args` reach the deployed contract
 * (Soroban RPC, a mock, a simulation harness, etc.) and whether the result is
 * returned synchronously or as a `Promise`.
 */
export interface ContractTransport {
  invoke<TReturn>(method: string, args: readonly unknown[]): TReturn | Promise<TReturn>;
}

/** A return value that may resolve synchronously or asynchronously. */
type Call<T> = T | Promise<T>;

/**
 * Fully typed client for the TrustLink escrow contract (#369).
 *
 * Every public contract entry point has a corresponding method with typed
 * parameters and return value, so editors provide intellisense for all params
 * and results. Methods that return `Result<(), ContractError>` on-chain map to
 * `void`; the transport surfaces contract errors as rejected calls.
 */
export class EscrowClient {
  constructor(private readonly transport: ContractTransport) { }

  // ── Lifecycle & administration ──────────────────────────────────────────

  /**
   * Returns the semantic version of the deployed contract (`CONTRACT_VERSION`).
   * Read-only; safe to call before {@link initialize}.
   */
  get_version(): Call<number> {
    return this.transport.invoke("get_version", []);
  }

  /** Current on-chain storage schema version. Read-only. */
  get_storage_version(): Call<number> {
    return this.transport.invoke("get_storage_version", []);
  }

  /**
   * One-time bootstrap. Sets the `admin`, the `feeCollector` that
   * {@link withdraw_fees} pays out to, and the default arbitration fee (in
   * basis points, capped at 5%). `admin` and `feeCollector` must be distinct
   * non-zero addresses.
   *
   * @param admin - Address granted every privileged (admin-only) entry point.
   * @param feeCollector - Address that accumulated protocol/arbitration fees
   *   are withdrawn to. Must differ from `admin`.
   * @param arbitrationFeeBps - Default arbitration fee in basis points
   *   (`100` = 1%); rejected above 500.
   * @throws `AlreadyInitialized` if called twice, `InvalidAddress` for a zero
   *   or duplicate address, `FeeExceedsMax` for an out-of-range fee.
   *
   * @example
   * ```ts
   * await client.initialize(adminAddress, feeCollectorAddress, 250); // 2.5%
   * ```
   */
  initialize(
    admin: AddressLike,
    feeCollector: AddressLike,
    arbitrationFeeBps: number,
  ): Call<void> {
    return this.transport.invoke("initialize", [admin, feeCollector, arbitrationFeeBps]);
  }

  /**
   * One-time strict bootstrap (#1293). Atomically initializes the contract with
   * the token allowlist enabled from genesis and populated with `allowedTokens`.
   */
  initialize_with_allowlist(
    admin: AddressLike,
    feeCollector: AddressLike,
    feeBps: number,
    allowedTokens: readonly AddressLike[],
  ): Call<void> {
    return this.transport.invoke("initialize_with_allowlist", [
      admin,
      feeCollector,
      feeBps,
      allowedTokens,
    ]);
  }

  /**
   * @deprecated Test and `testutils` builds only. Production admin rotation
   * uses {@link queue_set_admin} followed by {@link execute_set_admin} after
   * the timelock delay.
   */
  set_admin(newAdmin: AddressLike): Call<void> {
    return this.transport.invoke("set_admin", [newAdmin]);
  }

  /**
   * Replaces the contract's Wasm with the code identified by `newWasmHash`.
   *
   * @deprecated Test and `testutils` builds only. Production upgrades use
   * {@link queue_upgrade} followed by {@link execute_upgrade} after the
   * timelock delay.
   */
  upgrade(caller: AddressLike, newWasmHash: Bytes32): Call<void> {
    return this.transport.invoke("upgrade", [caller, newWasmHash]);
  }

  // ── Timelocked administration ──────────────────────────────────────────

  /** Queue an admin rotation; the new admin must accept after the delay. */
  queue_set_admin(caller: AddressLike, newAdmin: AddressLike): Call<void> {
    return this.transport.invoke("queue_set_admin", [caller, newAdmin]);
  }

  /** Execute a previously queued admin rotation after its timelock elapses. */
  execute_set_admin(caller: AddressLike, newAdmin: AddressLike): Call<void> {
    return this.transport.invoke("execute_set_admin", [caller, newAdmin]);
  }

  /** Queue a contract Wasm upgrade using its uploaded 32-byte hash. */
  queue_upgrade(caller: AddressLike, newWasmHash: Bytes32): Call<void> {
    return this.transport.invoke("queue_upgrade", [caller, newWasmHash]);
  }

  /** Execute a previously queued contract Wasm upgrade. */
  execute_upgrade(caller: AddressLike, newWasmHash: Bytes32): Call<void> {
    return this.transport.invoke("execute_upgrade", [caller, newWasmHash]);
  }

  /** Cancel a pending proposal using its {@link TimelockOperation} code. */
  cancel_timelock_op(caller: AddressLike, operation: TimelockOperation): Call<void> {
    return this.transport.invoke("cancel_timelock_op", [caller, operation]);
  }

  /** Read a queued proposal by operation; returns `null` when none is pending. */
  get_timelock_op(operation: TimelockOperation): Call<TimelockProposal | null> {
    return this.transport.invoke("get_timelock_op", [operation]);
  }

  queue_set_arbitration_fee(caller: AddressLike, feeBps: number): Call<void> {
    return this.transport.invoke("queue_set_arbitration_fee", [caller, feeBps]);
  }

  execute_set_arbitration_fee(caller: AddressLike, feeBps: number): Call<void> {
    return this.transport.invoke("execute_set_arbitration_fee", [caller, feeBps]);
  }

  queue_set_platform_fee(caller: AddressLike, feeBps: number): Call<void> {
    return this.transport.invoke("queue_set_platform_fee", [caller, feeBps]);
  }

  execute_set_platform_fee(caller: AddressLike, feeBps: number): Call<void> {
    return this.transport.invoke("execute_set_platform_fee", [caller, feeBps]);
  }

  /** Propose a treasury address; it must call {@link accept_treasury}. */
  queue_set_treasury(caller: AddressLike, treasury: AddressLike): Call<void> {
    return this.transport.invoke("queue_set_treasury", [caller, treasury]);
  }

  execute_set_treasury(caller: AddressLike, treasury: AddressLike): Call<void> {
    return this.transport.invoke("execute_set_treasury", [caller, treasury]);
  }

  /** Propose a fee collector address; it must call {@link accept_fee_collector}. */
  queue_set_fee_collector(caller: AddressLike, newCollector: AddressLike): Call<void> {
    return this.transport.invoke("queue_set_fee_collector", [caller, newCollector]);
  }

  execute_set_fee_collector(caller: AddressLike, newCollector: AddressLike): Call<void> {
    return this.transport.invoke("execute_set_fee_collector", [caller, newCollector]);
  }

  queue_set_ttl_extension(caller: AddressLike, ledgers: number): Call<void> {
    return this.transport.invoke("queue_set_ttl_extension", [caller, ledgers]);
  }

  execute_set_ttl_extension(caller: AddressLike, ledgers: number): Call<void> {
    return this.transport.invoke("execute_set_ttl_extension", [caller, ledgers]);
  }

  queue_set_amount_limits(caller: AddressLike, minAmount: bigint, maxAmount: bigint): Call<void> {
    return this.transport.invoke("queue_set_amount_limits", [caller, minAmount, maxAmount]);
  }

  execute_set_amount_limits(caller: AddressLike, minAmount: bigint, maxAmount: bigint): Call<void> {
    return this.transport.invoke("execute_set_amount_limits", [caller, minAmount, maxAmount]);
  }

  queue_add_approved_resolver(caller: AddressLike, resolver: AddressLike): Call<void> {
    return this.transport.invoke("queue_add_approved_resolver", [caller, resolver]);
  }

  execute_add_approved_resolver(caller: AddressLike, resolver: AddressLike): Call<void> {
    return this.transport.invoke("execute_add_approved_resolver", [caller, resolver]);
  }

  queue_remove_approved_resolver(caller: AddressLike, resolver: AddressLike): Call<void> {
    return this.transport.invoke("queue_remove_approved_resolver", [caller, resolver]);
  }

  execute_remove_approved_resolver(caller: AddressLike, resolver: AddressLike): Call<void> {
    return this.transport.invoke("execute_remove_approved_resolver", [caller, resolver]);
  }

  queue_set_resolver_strict(caller: AddressLike, strict: boolean): Call<void> {
    return this.transport.invoke("queue_set_resolver_strict", [caller, strict]);
  }

  execute_set_resolver_strict(caller: AddressLike, strict: boolean): Call<void> {
    return this.transport.invoke("execute_set_resolver_strict", [caller, strict]);
  }

  queue_set_allowlist_enabled(caller: AddressLike, enabled: boolean): Call<void> {
    return this.transport.invoke("queue_set_allowlist_enabled", [caller, enabled]);
  }

  execute_set_allowlist_enabled(caller: AddressLike, enabled: boolean): Call<void> {
    return this.transport.invoke("execute_set_allowlist_enabled", [caller, enabled]);
  }

  queue_add_allowed_token(caller: AddressLike, token: AddressLike): Call<void> {
    return this.transport.invoke("queue_add_allowed_token", [caller, token]);
  }

  execute_add_allowed_token(caller: AddressLike, token: AddressLike): Call<void> {
    return this.transport.invoke("execute_add_allowed_token", [caller, token]);
  }

  queue_remove_allowed_token(caller: AddressLike, token: AddressLike): Call<void> {
    return this.transport.invoke("queue_remove_allowed_token", [caller, token]);
  }

  execute_remove_allowed_token(caller: AddressLike, token: AddressLike): Call<void> {
    return this.transport.invoke("execute_remove_allowed_token", [caller, token]);
  }

  queue_pause_contract(caller: AddressLike): Call<void> {
    return this.transport.invoke("queue_pause_contract", [caller]);
  }

  execute_pause_contract(caller: AddressLike): Call<void> {
    return this.transport.invoke("execute_pause_contract", [caller]);
  }

  queue_unpause_contract(caller: AddressLike): Call<void> {
    return this.transport.invoke("queue_unpause_contract", [caller]);
  }

  execute_unpause_contract(caller: AddressLike): Call<void> {
    return this.transport.invoke("execute_unpause_contract", [caller]);
  }

  queue_set_max_appeals(caller: AddressLike, maxAppeals: number): Call<void> {
    return this.transport.invoke("queue_set_max_appeals", [caller, maxAppeals]);
  }

  execute_set_max_appeals(caller: AddressLike, maxAppeals: number): Call<void> {
    return this.transport.invoke("execute_set_max_appeals", [caller, maxAppeals]);
  }

  queue_set_max_basket_size(caller: AddressLike, maxBasketSize: number): Call<void> {
    return this.transport.invoke("queue_set_max_basket_size", [caller, maxBasketSize]);
  }

  execute_set_max_basket_size(caller: AddressLike, maxBasketSize: number): Call<void> {
    return this.transport.invoke("execute_set_max_basket_size", [caller, maxBasketSize]);
  }

  queue_set_appeal_fee(caller: AddressLike, feeBps: number): Call<void> {
    return this.transport.invoke("queue_set_appeal_fee", [caller, feeBps]);
  }

  execute_set_appeal_fee(caller: AddressLike, feeBps: number): Call<void> {
    return this.transport.invoke("execute_set_appeal_fee", [caller, feeBps]);
  }

  queue_set_timelock_delay(caller: AddressLike, delaySeconds: bigint): Call<void> {
    return this.transport.invoke("queue_set_timelock_delay", [caller, delaySeconds]);
  }

  execute_set_timelock_delay(caller: AddressLike, delaySeconds: bigint): Call<void> {
    return this.transport.invoke("execute_set_timelock_delay", [caller, delaySeconds]);
  }

  /** Accept a pending fee collector change as the proposed address. */
  accept_fee_collector(caller: AddressLike): Call<void> {
    return this.transport.invoke("accept_fee_collector", [caller]);
  }

  /** Accept a pending treasury change as the proposed address. */
  accept_treasury(caller: AddressLike): Call<void> {
    return this.transport.invoke("accept_treasury", [caller]);
  }

  /** Current treasury address, or a rejected call if no treasury is configured. */
  get_treasury(): Call<AddressLike> {
    return this.transport.invoke("get_treasury", []);
  }

  /** Admin emergency replacement for a resolver on an existing escrow. */
  sanction_resolver(
    caller: AddressLike,
    escrowId: bigint,
    replacementResolver: AddressLike,
  ): Call<void> {
    return this.transport.invoke("sanction_resolver", [caller, escrowId, replacementResolver]);
  }

  enable_recovery_mode(caller: AddressLike): Call<void> {
    return this.transport.invoke("enable_recovery_mode", [caller]);
  }

  disable_recovery_mode(caller: AddressLike): Call<void> {
    return this.transport.invoke("disable_recovery_mode", [caller]);
  }

  recovery_withdraw(caller: AddressLike, escrowId: bigint): Call<void> {
    return this.transport.invoke("recovery_withdraw", [caller, escrowId]);
  }

  claim_accumulated_fees(caller: AddressLike, token: AddressLike): Call<bigint> {
    return this.transport.invoke("claim_accumulated_fees", [caller, token]);
  }

  migrate(caller: AddressLike): Call<void> {
    return this.transport.invoke("migrate", [caller]);
  }

  // ── Pause controls ──────────────────────────────────────────────────────

  /**
   * @deprecated Test and `testutils` builds only. Production pause changes use
   * {@link queue_pause_contract} and {@link execute_pause_contract}.
   */
  pause_contract(caller: AddressLike): Call<void> {
    return this.transport.invoke("pause_contract", [caller]);
  }

  /**
   * @deprecated Test and `testutils` builds only. Production unpause changes
   * use {@link queue_unpause_contract} and {@link execute_unpause_contract}.
   */
  unpause_contract(caller: AddressLike): Call<void> {
    return this.transport.invoke("unpause_contract", [caller]);
  }

  /** True while the contract is globally paused. Read-only. */
  is_paused(): Call<boolean> {
    return this.transport.invoke("is_paused", []);
  }

  /**
   * Pauses a single action by name (e.g. `"RESOLVE"`, `"FUND"`) without
   * pausing the whole contract. Admin-only.
   *
   * @param action - The action symbol to pause; matched against the symbol
   *   the contract checks for that entry point.
   */
  pause_action(caller: AddressLike, action: ContractSymbol): Call<void> {
    return this.transport.invoke("pause_action", [caller, action]);
  }

  /** Re-enables a single action paused by {@link pause_action}. Admin-only. */
  unpause_action(caller: AddressLike, action: ContractSymbol): Call<void> {
    return this.transport.invoke("unpause_action", [caller, action]);
  }

  /** True while the named `action` is individually paused. Read-only. */
  is_action_paused(action: ContractSymbol): Call<boolean> {
    return this.transport.invoke("is_action_paused", [action]);
  }

  // ── Fees ────────────────────────────────────────────────────────────────
  //
  // All fees are expressed in basis points (bps): 100 bps = 1%, 10_000 bps =
  // 100%. Each setter is admin-only and `caller` must be the admin. Caps are
  // enforced on-chain (escrow fee ≤ 3%, arbitration ≤ 5%, platform ≤ 2%,
  // protocol + arbitration combined ≤ 10%) and a violation reverts with
  // `FeeExceedsMax` / `PlatformFeeExceedsMax`.

  /**
   * @deprecated Test and `testutils` builds only. Production uses the
   * timelocked `queue_set_platform_fee` / `execute_set_platform_fee` and
   * `queue_set_arbitration_fee` / `execute_set_arbitration_fee` entry points.
   */
  set_fee(caller: AddressLike, feeBps: number): Call<void> {
    return this.transport.invoke("set_fee", [caller, feeBps]);
  }

  /** @deprecated Test and `testutils` builds only; production uses timelocked fee entry points. */
  set_protocol_fee(caller: AddressLike, feeBps: number): Call<void> {
    return this.transport.invoke("set_protocol_fee", [caller, feeBps]);
  }

  /** Sets the arbitration fee (bps) deducted from an escrow on dispute resolution. Admin-only. */
  set_arbitration_fee(caller: AddressLike, feeBps: number): Call<void> {
    return this.transport.invoke("set_arbitration_fee", [caller, feeBps]);
  }

  /** Current arbitration fee in basis points. Read-only. */
  get_arbitration_fee(): Call<number> {
    return this.transport.invoke("get_arbitration_fee", []);
  }

  /** Lifetime arbitration fees collected in `token`, in that token's smallest unit. Read-only. */
  get_total_arbitration_fees(token: AddressLike): Call<bigint> {
    return this.transport.invoke("get_total_arbitration_fees", [token]);
  }

  /** @deprecated Test and `testutils` builds only; production uses the timelocked TTL entry points. */
  set_ttl_extension(caller: AddressLike, ledgers: number): Call<void> {
    return this.transport.invoke("set_ttl_extension", [caller, ledgers]);
  }

  /** Propose a fee collector address; the new address must accept the change. */
  set_fee_collector(newCollector: AddressLike): Call<void> {
    return this.transport.invoke("set_fee_collector", [newCollector]);
  }

  /** Propose a treasury address; the new address must accept the change. */
  set_treasury(newTreasury: AddressLike): Call<void> {
    return this.transport.invoke("set_treasury", [newTreasury]);
  }

  /**
   * Moves `amount` of accumulated `token` fees to `to`. Admin-only; `caller`
   * must be the admin and `to` is typically the configured fee collector.
   *
   * @param amount - Quantity in the token's smallest unit; must not exceed the
   *   accumulated balance or the call reverts with `InsufficientBalance`.
   */
  withdraw_fees(
    caller: AddressLike,
    token: AddressLike,
    to: AddressLike,
    amount: bigint,
  ): Call<void> {
    return this.transport.invoke("withdraw_fees", [caller, token, to, amount]);
  }

  /** Returns the {@link FeeConfig} (collector + fee ceilings). Read-only. */
  get_fee_config(): Call<FeeConfig> {
    return this.transport.invoke("get_fee_config", []);
  }

  /** Withdrawable fee balance currently held in `token`. Read-only. */
  get_accumulated_fees(token: AddressLike): Call<bigint> {
    return this.transport.invoke("get_accumulated_fees", [token]);
  }

  // ── Escrow lifecycle ────────────────────────────────────────────────────
  //
  // Happy path: create_escrow → fund_escrow → mark_shipped → record_delivery →
  // confirm_delivery (or auto_release once the windows elapse). The escrow's
  // {@link EscrowState} advances Pending → Funded → Shipped → Completed; see
  // {@link EscrowData.state}.

  /**
   * Creates a single-token escrow and returns its numeric id.
   *
   * The escrow starts in `Pending` and holds no funds until
   * {@link fund_escrow}. Payee basis points must sum to exactly 10_000.
   *
   * @param payees - Either a single seller address, or one or more recipients
   *   of the released amount, each with a `bps` share summing to 10_000. Pass
   *   `seller` for the common single-seller case, or
   *   `[{ address: seller, bps: 10_000 }]` to be explicit.
   * @param buyer - The address allowed to fund/dispute, or `null` to let any
   *   address fund it (an "open" escrow).
   * @param resolver - Address authorized to resolve a dispute on this escrow.
   * @param token - SEP-41 token contract the escrow is denominated in.
   * @param amount - Escrow amount in the token's smallest unit.
   * @param feeBps - Platform fee for this escrow in basis points (≤ 300).
   * @param resolverFeeBps - Resolver's fee in basis points, paid only if a
   *   dispute is resolved.
   * @param shippingWindow - Seconds the seller has to ship before the buyer /
   *   `auto_release` can act; must be in `[1, 63_072_000]`.
   * @param notes - Free-form note stored with the escrow (≤ 500 characters).
   *   `null`/omitted stores an empty note.
   * @throws `PayeeBpsMismatch`, `InvalidShippingWindow`, `FeeExceedsMax`,
   *   `InvalidAmount`, `ConflictingRoles`, `TokenNotAllowed`.
   *
   * @example
   * ```ts
   * const id = await client.create_escrow(
   *   [{ address: seller, bps: 10_000 }],
   *   buyer, resolver, usdc,
   *   1_000_000n, 100, 50, 172_800n, // 1 USDC, 1% fee, 0.5% resolver fee, 48h
   *   null,                          // notes — optional
   * );
   * ```
   */
  create_escrow(
    payees: AddressLike | readonly Payee[],
    buyer: AddressLike | null,
    resolver: AddressLike,
    token: AddressLike,
    amount: bigint,
    feeBps: number,
    resolverFeeBps: number,
    shippingWindow: bigint,
    notes: string | null = null,
  ): Call<bigint> {
    return this.transport.invoke("create_escrow", [
      payees,
      buyer,
      resolver,
      token,
      amount,
      feeBps,
      resolverFeeBps,
      shippingWindow,
      notes,
    ]);
  }

  /**
   * Creates several escrows for one `seller` in a single transaction and
   * returns their ids in input order. Each {@link EscrowInput} carries its own
   * buyer/resolver/token/amount.
   */
  batch_create_escrow(seller: AddressLike, escrows: readonly EscrowInput[]): Call<bigint[]> {
    return this.transport.invoke("batch_create_escrow", [seller, escrows]);
  }

  /**
   * Transfers `amount` from `buyer` into the escrow, moving it `Pending →
   * Funded` and opening the 48-hour dispute window. `buyer` must authorize the
   * transfer and, for an escrow created with a fixed buyer, match that address.
   *
   * @throws `EscrowNotFound`, `InvalidState` (not `Pending`), `EscrowExpired`,
   *   `EscrowHasNoBuyer`.
   */
  fund_escrow(escrowId: bigint, buyer: AddressLike): Call<void> {
    return this.transport.invoke("fund_escrow", [escrowId, buyer]);
  }

  /**
   * Seller records shipment with a carrier tracking id, moving the escrow
   * `Funded → Shipped`. `caller` must be a payee/seller on the escrow.
   *
   * @param trackingId - Non-empty carrier reference, ≤ 64 characters
   *   (`InvalidTrackingId` / `InputTooLong` otherwise).
   */
  mark_shipped(caller: AddressLike, escrowId: bigint, trackingId: string): Call<void> {
    return this.transport.invoke("mark_shipped", [caller, escrowId, trackingId]);
  }

  /**
   * Records that delivery occurred, starting the delivery-release window that
   * {@link auto_release} depends on. `caller` is typically the seller or
   * resolver.
   */
  record_delivery(caller: AddressLike, escrowId: bigint): Call<void> {
    return this.transport.invoke("record_delivery", [caller, escrowId]);
  }

  /**
   * Buyer accepts delivery and releases the held funds to the payees (minus
   * fees), moving the escrow to `Completed`. By default the dispute window
   * must have closed; pass `waiveShippingWindow: true` to skip that check
   * (requires both buyer and all payees to co-authorise the call).
   *
   * @param caller - The buyer address, which must authorize the call.
   * @param waiveShippingWindow - When `true`, bypasses the dispute-window
   *   guard. Defaults to `false`. Matches the on-chain third parameter.
   */
  confirm_delivery(
    caller: AddressLike,
    escrowId: bigint,
    waiveShippingWindow = false,
  ): Call<void> {
    return this.transport.invoke("confirm_delivery", [caller, escrowId, waiveShippingWindow]);
  }

  /**
   * Permissionlessly extends the storage TTL of every entry belonging to the
   * escrow (and of the contract instance) so a dormant escrow is not
   * archived. Changes no escrow data; anyone may call it (e.g. a keeper bot)
   * and pays the rent.
   *
   * @throws `EscrowNotFound`.
   */
  extend_escrow_ttl(escrowId: bigint): Call<void> {
    return this.transport.invoke("extend_escrow_ttl", [escrowId]);
  }

  /**
   * Permissionlessly releases funds to the payees once delivery was recorded
   * and the delivery-release window has elapsed with no dispute. Anyone may
   * call it (e.g. a keeper bot).
   *
   * @throws `DeliveryNotRecorded`, `ShippingWindowNotElapsed`, `InvalidState`,
   *   `EscrowAlreadyCompleted` on retries after a successful settlement.
   */
  auto_release(escrowId: bigint): Call<void> {
    return this.transport.invoke("auto_release", [escrowId]);
  }

  /**
   * Cancels a `Pending` (unfunded) escrow, or a `Funded` one under the
   * contract's cancel rules, refunding the buyer if funded. `caller` must be a
   * party to the escrow.
   *
   * @throws `NotAuthorized`, `InvalidState`.
   */
  cancel_escrow(caller: AddressLike, escrowId: bigint): Call<void> {
    return this.transport.invoke("cancel_escrow", [caller, escrowId]);
  }

  /**
   * Cancels a funded escrow when buyer and seller both agree. Requires
   * authorization from both parties within the same transaction; refunds the
   * buyer in full.
   */
  mutual_cancel(escrowId: bigint): Call<void> {
    return this.transport.invoke("mutual_cancel", [escrowId]);
  }

  /**
   * Opens a mutual-cancel offer as the buyer or primary payee. The other party
   * may accept it through `now + ttlSeconds` (inclusive). A new offer replaces
   * the previous one.
   *
   * @throws `ArithmeticOverflow`, `InvalidState`, `NotAuthorized`.
   */
  propose_mutual_cancel(
    caller: AddressLike,
    escrowId: bigint,
    ttlSeconds: bigint,
  ): Call<void> {
    return this.transport.invoke("propose_mutual_cancel", [caller, escrowId, ttlSeconds]);
  }

  /**
   * Accepts the other party's live mutual-cancel offer and refunds the buyer.
   *
   * @throws `NoCancelProposal`, `CancelProposalExpired`, `NotAuthorized`, `InvalidState`.
   */
  accept_mutual_cancel(caller: AddressLike, escrowId: bigint): Call<void> {
    return this.transport.invoke("accept_mutual_cancel", [caller, escrowId]);
  }

  /**
   * Permissionlessly attempts each expired escrow independently. Returns only
   * IDs whose refund succeeded; ineligible/missing IDs are skipped. Maximum
   * batch size: 20. Each successful reclaim still requires buyer authorization.
   *
   * @throws `MulticallBatchTooLarge`.
   */
  batch_reclaim_expired(escrowIds: readonly bigint[]): Call<bigint[]> {
    return this.transport.invoke("batch_reclaim_expired", [escrowIds]);
  }

  /**
   * Buyer asks the seller to approve a refund, moving the escrow toward
   * `Refunded`. Pairs with {@link approve_refund}.
   */
  request_refund(caller: AddressLike, escrowId: bigint): Call<void> {
    return this.transport.invoke("request_refund", [caller, escrowId]);
  }

  /**
   * Primary payee (`payees[0]`) approves a pending {@link request_refund},
   * returning the funds to the buyer and moving the escrow to `Refunded`.
   * Secondary payees are rejected with `NotAuthorized`.
   */
  approve_refund(caller: AddressLike, escrowId: bigint): Call<void> {
    return this.transport.invoke("approve_refund", [caller, escrowId]);
  }

  // ── Basket (multi-token) escrows ────────────────────────────────────────

  /**
   * Creates an escrow that pays out multiple tokens to a single seller
   * instead of the single-token flow used by `create_escrow`. Must be funded
   * with {@link fund_basket_escrow}, not `fund_escrow`.
   *
   * @example
   * ```ts
   * const escrowId = await client.create_basket_escrow(
   *   seller, buyer, resolver,
   *   [usdcAddress, xlmAddress], [1_000_000n, 500_000n],
   *   feeBps, shippingWindow, null, expiresAt, 0n,
   * );
   * ```
   */
  create_basket_escrow(
    seller: AddressLike,
    buyer: AddressLike | null,
    resolver: AddressLike,
    tokens: readonly AddressLike[],
    amounts: readonly bigint[],
    feeBps: number,
    shippingWindow: bigint,
    notes: string | null = null,
    expiresAt: bigint | null = null,
    gracePeriod: bigint = 0n,
  ): Call<bigint> {
    return this.transport.invoke("create_basket_escrow", [
      seller,
      buyer,
      resolver,
      tokens,
      amounts,
      feeBps,
      shippingWindow,
      notes,
      expiresAt,
      gracePeriod,
    ]);
  }

  /** Funds a basket escrow by transferring every configured token from `buyer`. */
  fund_basket_escrow(escrowId: bigint, buyer: AddressLike): Call<void> {
    return this.transport.invoke("fund_basket_escrow", [escrowId, buyer]);
  }

  /** Returns the token/amount entries stored for a basket escrow (empty for a non-basket escrow). */
  get_basket_tokens(escrowId: bigint): Call<TokenEntry[]> {
    return this.transport.invoke("get_basket_tokens", [escrowId]);
  }

  // ── Disputes ────────────────────────────────────────────────────────────

  /**
   * Buyer opens a dispute on a `Funded`/`Shipped` escrow before the dispute
   * deadline, moving it to `Disputed` and freezing normal release/cancel.
   *
   * @param caller - The buyer address, which must authorize the call.
   * @param reason - Short machine-readable tag (e.g. `"not_received"`,
   *   `"damaged"`); stored as a Soroban symbol.
   * @param description - Free-text explanation, ≤ 256 characters.
   * @param evidenceHash - 32-byte SHA-256 commitment to off-chain evidence.
   *   Use {@link hashEvidence} to build it, or `EMPTY_EVIDENCE_HASH` for none.
   * @throws `InvalidState`, `DisputeWindowStillOpen` / deadline errors,
   *   `InvalidEvidenceHash`, `InputTooLong`.
   *
   * @example
   * ```ts
   * import { hashEvidence } from "@trustlink/contract-bindings/evidence";
   * const evidence = await hashEvidence(await photo.arrayBuffer());
   * await client.raise_dispute(buyer, id, "damaged", "Arrived cracked", evidence);
   * ```
   */
  raise_dispute(
    caller: AddressLike,
    escrowId: bigint,
    reason: ContractSymbol,
    description: string,
    evidenceHash: Bytes32,
  ): Call<void> {
    return this.transport.invoke("raise_dispute", [
      caller,
      escrowId,
      reason,
      description,
      evidenceHash,
    ]);
  }

  /**
   * Resolver settles an active dispute. `resolution` of
   * {@link ResolutionType.Release} pays the payees; {@link ResolutionType.Refund}
   * returns funds to the buyer. Arbitration and resolver fees are deducted
   * either way.
   *
   * For single-resolver escrows this transitions the dispute to
   * `PendingFinalization` (not immediate settlement). For multi-resolver
   * escrows, use {@link vote} instead — this records a vote and auto-advances
   * to `PendingFinalization` when the threshold is reached.
   *
   * @param caller - The escrow's resolver. Must authorize the call.
   * @throws `NotAuthorized` (wrong resolver / strict mode), `InvalidState`
   *   (no active dispute), `DisputeNotFound`.
   */
  resolve_dispute(
    caller: AddressLike,
    escrowId: bigint,
    resolution: ResolutionType,
  ): Call<void> {
    return this.transport.invoke("resolve_dispute", [caller, escrowId, resolution]);
  }

  /**
   * Cast a vote in a multi-resolver dispute. Automatically transitions to
   * `PendingFinalization` when the resolver-set threshold is reached.
   *
   * @param caller - One of the escrow's configured resolvers.
   * @param resolution - The caller's vote: `Release` or `Refund`.
   * @throws `NotAuthorized`, `InvalidState`, `DisputeNotFound`.
   */
  vote(caller: AddressLike, escrowId: bigint, resolution: ResolutionType): Call<void> {
    return this.transport.invoke("vote", [caller, escrowId, resolution]);
  }

  /**
   * Returns the current resolver vote tally for a multi-resolver dispute.
   * Returns an empty vector when no votes have been cast yet. Read-only.
   *
   * @throws `DisputeNotFound` for an escrow with no active dispute.
   */
  get_resolver_votes(escrowId: bigint): Call<unknown[]> {
    return this.transport.invoke("get_resolver_votes", [escrowId]);
  }

  /**
   * Finalizes a dispute in the `PendingFinalization` state once the appeal
   * window has elapsed. Executes the previously recorded resolution (Release
   * or Refund) and settles the escrow.
   *
   * @param caller - Any authorized caller (typically the resolver or admin).
   * @throws `NotPendingFinalization`, `AppealWindowActive`, `DisputeNotFound`.
   */
  finalize_dispute(caller: AddressLike, escrowId: bigint): Call<void> {
    return this.transport.invoke("finalize_dispute", [caller, escrowId]);
  }

  /**
   * Appeal a pending finalization. Clears the recorded resolution, increments
   * the appeal counter, and resets multi-resolver votes so the dispute
   * re-enters active review. Reverts once `MaxAppealsReached`.
   *
   * @param caller - The buyer or seller (must be a party to the escrow).
   * @throws `NotPendingFinalization`, `MaxAppealsReached`, `NotAuthorized`.
   */
  appeal_dispute(caller: AddressLike, escrowId: bigint): Call<void> {
    return this.transport.invoke("appeal_dispute", [caller, escrowId]);
  }

  /**
   * Replaces the resolver assigned to `escrowId` with `newResolver`. `caller`
   * must be authorized to rotate (admin or the current resolver, per contract
   * rules). Emits `resolver_rotated`.
   */
  rotate_resolver(
    caller: AddressLike,
    escrowId: bigint,
    newResolver: AddressLike,
  ): Call<void> {
    return this.transport.invoke("rotate_resolver", [caller, escrowId, newResolver]);
  }

  // ── Messaging ───────────────────────────────────────────────────────────

  /**
   * Appends a message to the escrow's on-chain thread. `sender` must be a
   * party to the escrow and authorize the call.
   *
   * @param content - Message body, ≤ 500 characters. An escrow tops out at
   *   100 stored messages (`TooManyMessages` after that).
   */
  post_message(escrowId: bigint, sender: AddressLike, content: string): Call<void> {
    return this.transport.invoke("post_message", [escrowId, sender, content]);
  }

  /**
   * Reads a page of the escrow's message thread. Read-only.
   *
   * @param start - Zero-based index of the first message to return.
   * @param limit - Page size requested; the contract caps each page at 50.
   */
  get_messages(escrowId: bigint, start: bigint, limit: bigint): Call<Message[]> {
    return this.transport.invoke("get_messages", [escrowId, start, limit]);
  }

  // ── Queries ─────────────────────────────────────────────────────────────

  /**
   * Full {@link EscrowData} record for `escrowId`. Read-only.
   * @throws `EscrowNotFound` for an unknown id.
   */
  get_escrow(escrowId: bigint): Call<EscrowData> {
    return this.transport.invoke("get_escrow", [escrowId]);
  }

  /** {@link DisputeData} for `escrowId`, or `null` if no dispute was ever raised. Read-only. */
  get_dispute(escrowId: bigint): Call<DisputeData | null> {
    return this.transport.invoke("get_dispute", [escrowId]);
  }

  /** All additional evidence entries for `escrowId`, oldest first. */
  get_dispute_evidence(escrowId: bigint): Call<EvidenceEntry[]> {
    return this.transport.invoke("get_dispute_evidence", [escrowId]);
  }

  /**
   * One page of additional evidence entries. `limit` is clamped on-chain to
   * 50; an unknown escrow fails with `EscrowNotFound`.
   */
  get_dispute_evidence_page(
    escrowId: bigint,
    start: number,
    limit: number,
  ): Call<EvidenceEntry[]> {
    return this.transport.invoke("get_dispute_evidence_page", [
      escrowId,
      start,
      limit,
    ]);
  }

  /** Number of additional evidence entries. Read-only. */
  get_dispute_evidence_count(escrowId: bigint): Call<number> {
    return this.transport.invoke("get_dispute_evidence_count", [escrowId]);
  }

  /** Ids of every escrow where `buyer` is the buyer. Read-only. */
  get_escrows_by_buyer(buyer: AddressLike): Call<bigint[]> {
    return this.transport.invoke("get_escrows_by_buyer", [buyer]);
  }

  /**
   * One page of escrow ids where `vendor` (seller/payee) is a recipient, in
   * ascending (creation) order. `limit` is capped on-chain at 50. Read-only.
   */
  get_escrows_by_vendor(vendor: AddressLike, start: bigint, limit: bigint): Call<bigint[]> {
    return this.transport.invoke("get_escrows_by_vendor", [vendor, start, limit]);
  }

  /** Aggregate lifecycle counters ({@link ContractStats}). Read-only. */
  get_stats(): Call<ContractStats> {
    return this.transport.invoke("get_stats", []);
  }

  /** Non-sensitive config anyone may read ({@link PublicContractConfig}). Read-only. */
  get_public_config(): Call<PublicContractConfig> {
    return this.transport.invoke("get_public_config", []);
  }

  /** Full config including admin/fee-collector ({@link ContractConfig}). Read-only. */
  get_contract_config(): Call<ContractConfig> {
    return this.transport.invoke("get_contract_config", []);
  }

  // ── Limits ──────────────────────────────────────────────────────────────

  /**
   * @deprecated Test and `testutils` builds only. Production uses
   * {@link queue_set_amount_limits} and {@link execute_set_amount_limits}.
   */
  set_amount_limits(caller: AddressLike, minAmount: bigint, maxAmount: bigint): Call<void> {
    return this.transport.invoke("set_amount_limits", [caller, minAmount, maxAmount]);
  }

  /**
   * Executes multiple contract calls in a **single transaction**, reducing
   * the total transaction count to 1.
   *
   * Each {@link ContractCall} specifies a function name and its arguments.
   * Results are returned in the same order as the calls.
   *
   * @example
   * ```ts
   * const results = await client.multicall([
   *   { function: "fund_escrow",   args: [escrowId, buyerAddress] },
   *   { function: "mark_shipped",  args: [sellerAddress, escrowId, "TRK-001"] },
   * ]);
   * ```
   */
  multicall(calls: ContractCall[]): unknown[] | Promise<unknown[]> {
    return this.transport.invoke("multicall", [calls]);
  }

  /**
   * Creates a fluent {@link EscrowBatch} builder that accumulates calls and
   * dispatches them in one shot via `multicall`.
   *
   * @example
   * ```ts
   * const results = await client
   *   .batch()
   *   .fund_escrow(escrowId, buyer)
   *   .mark_shipped(seller, escrowId, "TRK-001")
   *   .execute();
   * ```
   */
  batch(): EscrowBatch {
    return new EscrowBatch(this);
  }
}
