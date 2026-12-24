/**
 * Numeric error codes that the TrustLink escrow contract may return.
 *
 * This enum is the TypeScript mirror of `ContractError` in
 * contracts/escrow/src/errors.rs.  Names and values must match that file
 * exactly — `scripts/check-error-codes.mjs` enforces this in CI.
 *
 * Values are stable ABI — do NOT renumber.
 */
export const enum ErrorCode {
  InvalidAmount = 1,
  InsufficientBalance = 2,
  EscrowNotFound = 3,
  InvalidState = 4,
  NotAuthorized = 5,
  AlreadyInitialized = 6,
  FeeExceedsMax = 7,
  EscrowHasNoBuyer = 8,
  ShippingWindowNotElapsed = 9,
  InvalidEvidenceHash = 10,
  DisputeNotFound = 11,
  ArithmeticError = 12,
  DeliveryBeforeDisputeWindow = 13,
  ContractPaused = 14,
  ArithmeticOverflow = 15,
  InvalidStateTransition = 16,
  InputTooLong = 17,
  InvalidAddress = 18,
  SameAddress = 19,
  AmountExceedsMaximum = 20,
  InvalidTrackingId = 21,
  DeliveryNotRecorded = 22,
  ConflictingRoles = 23,
  DisputeWindowStillOpen = 24,
  UnauthorizedResolver = 25,
  ContractNotPaused = 26,
  TokenNotAllowed = 27,
  EscrowExpired = 28,
  AmountBelowMinimum = 29,
  NotPendingFinalization = 30,
  AppealWindowActive = 31,
  PlatformFeeExceedsMax = 32,
  InvalidShippingWindow = 33,
  DeliveryAlreadyRecorded = 34,
  NotInitialized = 35,
  IndexOutOfBounds = 36,
  InvalidExpiration = 37,
  DeliveryNotProposed = 38,
  TimelockNotElapsed = 39,
  GracePeriodNotElapsed = 40,
  MaxAppealsReached = 41,
  BasketTokenMismatch = 42,
  InvalidMulticallArg = 43,
  PayeeBpsMismatch = 44,
  TooManyMessages = 45,
  InvalidTtlExtension = 46,
  InvalidResolverThreshold = 47,
  InvalidFallbackDeadline = 48,
  DisputeTimeoutNotElapsed = 49,
  DisputeNotDeadlocked = 50,
  InvalidDisputeTimeout = 51,
  NoResolverVotes = 52,
  EscrowCounterOverflow = 53,
  FeeCalculationOverflow = 54,
  AmountCalculationOverflow = 55,
  PayeeIndexOutOfBounds = 56,
  BasketIndexOutOfBounds = 57,
  ProtocolFeeExceedsMax = 58,
  ArbitrationFeeExceedsMax = 59,
  MulticallBatchTooLarge = 60,
  NotAuthorizedBuyer = 61,
  NotAuthorizedSeller = 62,
  EscrowAlreadyCompleted = 63,
  EscrowAlreadyRefunded = 64,
  AppealFeeExceedsMax = 65,
  AppealFeeBelowMinimum = 66,
  NotInRecoveryMode = 67,
  InvalidDisputeReason = 68,
  InvalidOperation = 69,
  InvalidTimelockDelay = 70,
  InvalidProposalHash = 71,
  DuplicateNotes = 72,
  GracePeriodTooLong = 73,
  TimestampInvariantViolated = 74,
  NoPendingFeeCollector = 75,
  InvalidMaxAppeals = 76,
  InvalidMaxBasketSize = 77,
  InvalidWasmHash = 78,
  NoPendingTreasury = 79,
  DuplicateResolver = 80,
  EvidenceLimitReached = 81,
  DirectUnpauseBlocked = 82,
  InvalidSplitBps = 83,
  StorageDecodeError = 84,
  AppealWindowClosed = 85,
  NoCancelProposal = 86,
  CancelProposalExpired = 87,
}

/** Human-readable message for every contract error code. */
export const ERROR_MESSAGES: Readonly<Record<ErrorCode, string>> = {
  [ErrorCode.InvalidAmount]: "Amount must be greater than zero.",
  [ErrorCode.InsufficientBalance]:
    "Contract does not hold enough tokens for the transfer.",
  [ErrorCode.EscrowNotFound]: "Escrow ID does not exist.",
  [ErrorCode.InvalidState]:
    "The escrow is not in a valid state for this action.",
  [ErrorCode.NotAuthorized]: "Caller is not authorised to perform this action.",
  [ErrorCode.AlreadyInitialized]: "Contract has already been initialised.",
  [ErrorCode.FeeExceedsMax]: "Fee basis points exceed the configured maximum.",
  [ErrorCode.EscrowHasNoBuyer]: "This action requires an assigned buyer.",
  [ErrorCode.ShippingWindowNotElapsed]:
    "The shipping window has not elapsed yet.",
  [ErrorCode.InvalidEvidenceHash]: "Evidence hash failed validation.",
  [ErrorCode.DisputeNotFound]: "No dispute record found for this escrow.",
  [ErrorCode.ArithmeticError]:
    "Arithmetic check failed during payout calculation.",
  [ErrorCode.DeliveryBeforeDisputeWindow]:
    "Delivery cannot be confirmed before the dispute window opens.",
  [ErrorCode.ContractPaused]: "The contract is currently paused.",
  [ErrorCode.ArithmeticOverflow]: "Arithmetic overflow in payout helper.",
  [ErrorCode.InvalidStateTransition]:
    "Requested state transition is not part of the approved lifecycle.",
  [ErrorCode.InputTooLong]:
    "A supplied string or payload exceeds the maximum allowed length.",
  [ErrorCode.InvalidAddress]: "An address argument is invalid for its role.",
  [ErrorCode.SameAddress]:
    "New value is identical to the current value — no-op update rejected.",
  [ErrorCode.AmountExceedsMaximum]:
    "Escrow amount exceeds the contract maximum.",
  [ErrorCode.InvalidTrackingId]: "Tracking ID is empty or invalid.",
  [ErrorCode.DeliveryNotRecorded]:
    "Auto-release attempted before delivery has been recorded.",
  [ErrorCode.ConflictingRoles]:
    "Two roles conflict, or a payee address repeats within the payee list.",
  [ErrorCode.DisputeWindowStillOpen]:
    "Delivery cannot be confirmed while the dispute window is still open.",
  [ErrorCode.UnauthorizedResolver]:
    "The resolver is not in the approved registry and strict mode is enabled.",
  [ErrorCode.ContractNotPaused]:
    "emergency_drain requires the contract to be paused first.",
  [ErrorCode.TokenNotAllowed]:
    "The token is not on the allowlist and the allowlist is enabled.",
  [ErrorCode.EscrowExpired]:
    "The escrow's pending expiration window has passed.",
  [ErrorCode.AmountBelowMinimum]:
    "Escrow amount is below the configured minimum.",
  [ErrorCode.NotPendingFinalization]:
    "This action requires the escrow to be in the PendingFinalization state.",
  [ErrorCode.AppealWindowActive]:
    "Finalization is blocked while the appeal window is still active.",
  [ErrorCode.PlatformFeeExceedsMax]:
    "The platform fee exceeds its allowed maximum.",
  [ErrorCode.InvalidShippingWindow]:
    "shipping_window is zero or exceeds the maximum allowed value.",
  [ErrorCode.DeliveryAlreadyRecorded]:
    "Delivery has already been recorded for this escrow.",
  [ErrorCode.NotInitialized]:
    "The contract has not been initialised yet.",
  [ErrorCode.IndexOutOfBounds]:
    "An internal collection index was out of bounds.",
  [ErrorCode.InvalidExpiration]:
    "The supplied expiration timestamp is not strictly in the future.",
  [ErrorCode.DeliveryNotProposed]:
    "Delivery has not been proposed yet.",
  [ErrorCode.TimelockNotElapsed]:
    "The 24-hour timelock delay has not elapsed yet.",
  [ErrorCode.GracePeriodNotElapsed]:
    "The grace period has not elapsed yet.",
  [ErrorCode.MaxAppealsReached]:
    "The maximum number of appeals has been reached.",
  [ErrorCode.BasketTokenMismatch]: "Basket token mismatch.",
  [ErrorCode.InvalidMulticallArg]: "Invalid multicall argument.",
  [ErrorCode.PayeeBpsMismatch]: "Payee bps mismatch.",
  [ErrorCode.TooManyMessages]: "Too many messages.",
  [ErrorCode.InvalidTtlExtension]:
    "The requested TTL extension is below the minimum allowed limit.",
  [ErrorCode.InvalidResolverThreshold]:
    "Multi-resolver threshold is invalid.",
  [ErrorCode.InvalidFallbackDeadline]:
    "The fallback resolver's dispute deadline is too far in the future.",
  [ErrorCode.DisputeTimeoutNotElapsed]:
    "The dispute has not yet remained unresolved for the maximum dispute duration.",
  [ErrorCode.DisputeNotDeadlocked]:
    "The dispute is not yet deadlocked or its resolver threshold was already met.",
  [ErrorCode.InvalidDisputeTimeout]:
    "The dispute timeout is outside the supported range.",
  [ErrorCode.NoResolverVotes]:
    "No resolver has voted on this dispute yet.",
  [ErrorCode.EscrowCounterOverflow]:
    "The escrow ID counter overflowed its maximum value.",
  [ErrorCode.FeeCalculationOverflow]:
    "Arithmetic overflow while calculating a basis-point fee.",
  [ErrorCode.AmountCalculationOverflow]:
    "Arithmetic overflow while calculating a net payout amount.",
  [ErrorCode.PayeeIndexOutOfBounds]:
    "A payee list index was out of bounds.",
  [ErrorCode.BasketIndexOutOfBounds]:
    "A basket token list index was out of bounds.",
  [ErrorCode.ProtocolFeeExceedsMax]:
    "The protocol fee exceeds its configured hard cap.",
  [ErrorCode.ArbitrationFeeExceedsMax]:
    "The arbitration fee exceeds its configured hard cap.",
  [ErrorCode.MulticallBatchTooLarge]:
    "The batch exceeds the maximum allowed size.",
  [ErrorCode.NotAuthorizedBuyer]:
    "Caller is not the escrow's buyer for this buyer-only operation.",
  [ErrorCode.NotAuthorizedSeller]:
    "Caller is not the escrow's seller for this seller-only operation.",
  [ErrorCode.EscrowAlreadyCompleted]:
    "The escrow has already been completed.",
  [ErrorCode.EscrowAlreadyRefunded]:
    "The escrow has already been refunded.",
  [ErrorCode.AppealFeeExceedsMax]:
    "The appeal fee exceeds its configured maximum.",
  [ErrorCode.AppealFeeBelowMinimum]:
    "The appeal fee is below the allowed minimum.",
  [ErrorCode.NotInRecoveryMode]:
    "The contract is not in recovery mode.",
  [ErrorCode.InvalidDisputeReason]:
    "The dispute reason is not in the allowed set.",
  [ErrorCode.InvalidOperation]:
    "The operation ID does not map to a valid timelock operation.",
  [ErrorCode.InvalidTimelockDelay]:
    "The timelock delay is outside allowed bounds.",
  [ErrorCode.InvalidProposalHash]:
    "The executed parameters do not match the queued proposal hash.",
  [ErrorCode.DuplicateNotes]:
    "A batch_create_escrow call contains duplicate notes values.",
  [ErrorCode.GracePeriodTooLong]:
    "The grace period exceeds the maximum allowed grace period.",
  [ErrorCode.TimestampInvariantViolated]:
    "Resolution timestamp cannot be earlier than dispute timestamp.",
  [ErrorCode.NoPendingFeeCollector]:
    "No pending fee collector is set for accept_fee_collector.",
  [ErrorCode.InvalidMaxAppeals]:
    "The max appeals value is outside the supported range.",
  [ErrorCode.InvalidMaxBasketSize]:
    "The max basket size value is outside the supported range.",
  [ErrorCode.InvalidWasmHash]:
    "The WASM hash is all-zero or otherwise invalid for upgrade.",
  [ErrorCode.NoPendingTreasury]:
    "No pending treasury is set for accept_treasury.",
  [ErrorCode.DuplicateResolver]:
    "The same address appears more than once in the resolver configuration.",
  [ErrorCode.DirectUnpauseBlocked]:
    "Unpausing requires the timelocked queue_unpause_contract and execute_unpause_contract flow.",
  [ErrorCode.InvalidSplitBps]:
    "The payee share in a split resolution must be between 0 and 10,000 basis points.",
  [ErrorCode.EvidenceLimitReached]:
    "The escrow's dispute evidence log has reached its maximum number of entries.",
  [ErrorCode.AppealWindowClosed]:
    "The dispute appeal window has expired; the resolution can now be finalized.",
  [ErrorCode.StorageDecodeError]:
    "A stored escrow or dispute record exists but could not be deserialized; the data may be corrupt or written by an incompatible layout.",
  [ErrorCode.NoCancelProposal]:
    "No asynchronous mutual-cancel offer exists for this escrow.",
  [ErrorCode.CancelProposalExpired]:
    "The asynchronous mutual-cancel offer has expired.",
};

/**
 * Typed error thrown by `EscrowClient` and the React hooks when the contract
 * returns a known error code.
 *
 * @example
 * ```ts
 * try {
 *   await client.fund_escrow(id, buyer);
 * } catch (err) {
 *   if (err instanceof ContractInvokeError) {
 *     console.error(err.code, err.message);
 *   }
 * }
 * ```
 */
export class ContractInvokeError extends Error {
  readonly code: ErrorCode;

  constructor(code: ErrorCode, message?: string) {
    super(message ?? ERROR_MESSAGES[code] ?? `Contract error ${code}`);
    this.name = "ContractInvokeError";
    this.code = code;
  }
}

/**
 * Attempt to parse a raw contract invocation error (from Soroban SDK or
 * Horizon) into a `ContractInvokeError`.
 *
 * Returns `null` when the raw error is not a recognised contract error code.
 *
 * ### Formats handled (#1506)
 * 1. Already a `ContractInvokeError` — returned as-is.
 * 2. `{ code: number }` — Stellar SDK numeric code shape.
 * 3. `{ contractErrorCode: number }` — Soroban SDK v12+ shape.
 * 4. `Error(Contract, #N)` regex — in `message`, `toString()`, or top-level string.
 * 5. `{ result: { error: string } }` — JSON-RPC simulation error envelope.
 * 6. `{ diagnosticEvents: [...] }` — Soroban RPC diagnostic event array; the
 *    first event whose `event` string contains `Error(Contract, #N)` is used.
 * 7. Nested `cause` chain — recursively walks `err.cause` up to 5 levels deep.
 */
export function parseContractError(raw: unknown): ContractInvokeError | null {
  return _parseContractError(raw, 0);
}

/** @internal — depth-limited recursive helper */
function _parseContractError(raw: unknown, depth: number): ContractInvokeError | null {
  if (depth > 5) return null;
  if (raw instanceof ContractInvokeError) return raw;

  // ── string ──────────────────────────────────────────────────────────────
  if (typeof raw === "string") {
    const m = extractCodeFromString(raw);
    if (m !== null) return new ContractInvokeError(m);
    return null;
  }

  if (!raw || typeof raw !== "object") return null;

  const obj = raw as Record<string, unknown>;

  // ── { code: number } — Stellar SDK shape ──────────────────────────────
  if (typeof obj["code"] === "number") {
    const code = obj["code"] as ErrorCode;
    if (code in ERROR_MESSAGES) return new ContractInvokeError(code);
  }

  // ── { contractErrorCode: number } — Soroban SDK v12+ ──────────────────
  if (typeof obj["contractErrorCode"] === "number") {
    const code = obj["contractErrorCode"] as ErrorCode;
    if (code in ERROR_MESSAGES) return new ContractInvokeError(code);
  }

  // ── message / toString strings ─────────────────────────────────────────
  if (typeof obj["message"] === "string") {
    const m = extractCodeFromString(obj["message"] as string);
    if (m !== null) return new ContractInvokeError(m);
  }

  // obj.toString() may carry the diagnostic string on some SDK wrappers
  try {
    const str = String(raw);
    const m = extractCodeFromString(str);
    if (m !== null) return new ContractInvokeError(m);
  } catch {
    // ignore
  }

  // ── { result: { error: string } } — JSON-RPC simulation envelope ───────
  if (obj["result"] && typeof obj["result"] === "object") {
    const result = obj["result"] as Record<string, unknown>;
    if (typeof result["error"] === "string") {
      const m = extractCodeFromString(result["error"] as string);
      if (m !== null) return new ContractInvokeError(m);
    }
  }

  // ── { diagnosticEvents: [...] } — Soroban RPC diagnostic events ────────
  if (Array.isArray(obj["diagnosticEvents"])) {
    for (const ev of obj["diagnosticEvents"] as unknown[]) {
      if (!ev || typeof ev !== "object") continue;
      const evObj = ev as Record<string, unknown>;
      // Event shape: { event: string } or { event: { body: string } }
      const evStr =
        typeof evObj["event"] === "string"
          ? (evObj["event"] as string)
          : typeof evObj["body"] === "string"
            ? (evObj["body"] as string)
            : null;
      if (evStr) {
        const m = extractCodeFromString(evStr);
        if (m !== null) return new ContractInvokeError(m);
      }
    }
  }

  // ── nested cause chain ─────────────────────────────────────────────────
  if (obj["cause"] !== undefined && obj["cause"] !== null) {
    const fromCause = _parseContractError(obj["cause"], depth + 1);
    if (fromCause) return fromCause;
  }

  return null;
}

/** Extract the numeric code from an `Error(Contract, #N)` string. */
function extractCodeFromString(s: string): ErrorCode | null {
  const match = s.match(/Error\(Contract,\s*#(\d+)\)/);
  if (!match) return null;
  const code = Number(match[1]) as ErrorCode;
  return code in ERROR_MESSAGES ? code : null;
}
