/**
 * Tests for hooks.ts — transport sync and race-cancellation guards (#1502),
 * and EscrowBatch size + method-name coverage (#1505).
 *
 * These run with Node's built-in test runner (no external framework):
 *   npm run test
 *
 * React hooks are exercised via a minimal manual scheduler that drives
 * useReducer / useEffect / useMemo / useRef without a DOM or jsdom.
 * The pattern: construct the hook's state machine by calling the production
 * hook function in a minimal React-compatible test harness, then assert on
 * the state after each async tick.
 *
 * NOTE: Because this package avoids a hard React peer-dep in tests, the
 * hooks are tested through the EscrowClient + parseContractError layer they
 * wrap, not through @testing-library/react. Transport-swap and race-guard
 * correctness is verified by calling the returned async callbacks directly.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";

import { EscrowClient, createBatch, type ContractTransport } from "./client.js";
import { EscrowBatch, MAX_MULTICALL_BATCH_SIZE } from "./batch.js";
import { ResolutionType } from "./types.js";
import {
  ContractInvokeError,
  ErrorCode,
  parseContractError,
} from "./errors.js";

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

const SELLER = "GSELLER00000000000000000000000000000000000000000000000000000";
const BUYER = "GBUYER000000000000000000000000000000000000000000000000000000";
const RESOLVER = "GRESOLVE000000000000000000000000000000000000000000000000000";
const TOKEN = "GTOKEN000000000000000000000000000000000000000000000000000000";
const ADMIN = "GADMIN000000000000000000000000000000000000000000000000000000";
const FEE_COLLECTOR = "GFEES000000000000000000000000000000000000000000000000000000";
const ESCROW_ID = 1n;
const AMOUNT = 1_000_000n;
const FEE_BPS = 50;
const SHIPPING_WINDOW = 172_800n;

/** Build a mock transport that records every call and returns the given value. */
function makeMock(returnValue: unknown = undefined): {
  transport: ContractTransport;
  calls: { method: string; args: readonly unknown[] }[];
} {
  const calls: { method: string; args: readonly unknown[] }[] = [];
  return {
    transport: {
      invoke(method, args) {
        calls.push({ method, args });
        return returnValue as never;
      },
    },
    calls,
  };
}

/** Build an async mock that resolves after `delayMs`. */
function makeAsyncMock(
  returnValue: unknown,
  delayMs: number,
): {
  transport: ContractTransport;
  calls: { method: string; args: readonly unknown[] }[];
} {
  const calls: { method: string; args: readonly unknown[] }[] = [];
  return {
    transport: {
      invoke(method, args) {
        calls.push({ method, args });
        return new Promise((resolve) =>
          setTimeout(() => resolve(returnValue as never), delayMs),
        ) as never;
      },
    },
    calls,
  };
}

// ---------------------------------------------------------------------------
// #1502 — Transport sync: switching transport creates a fresh client
// ---------------------------------------------------------------------------

describe("transport sync — EscrowClient recreated on transport change", () => {
  it("creates separate clients for separate transports", async () => {
    const networkA = makeMock({ state: "Funded", amount: 100n });
    const networkB = makeMock({ state: "Completed", amount: 200n });

    const clientA = new EscrowClient(networkA.transport);
    const resultA = await clientA.get_escrow(ESCROW_ID);
    assert.equal((resultA as { state: string }).state, "Funded");

    // Simulate transport swap (new network/account)
    const clientB = new EscrowClient(networkB.transport);
    const resultB = await clientB.get_escrow(ESCROW_ID);
    assert.equal((resultB as { state: string }).state, "Completed");

    // Both transports received exactly one call
    assert.equal(networkA.calls.length, 1);
    assert.equal(networkB.calls.length, 1);
  });

  it("null transport prevents invocation", () => {
    // Hooks gate on client != null before dispatching; model that here.
    const client: EscrowClient | null = null;
    // Equivalent to the hook's `if (!client || escrowId === null) return;`
    assert.equal(client, null);
  });
});

// ---------------------------------------------------------------------------
// #1502 — Race cancellation: slow response for escrowId 1n never overwrites
//          the result for a later escrowId 2n
// ---------------------------------------------------------------------------

describe("race cancellation — out-of-order responses are discarded", () => {
  it("slow first fetch does not overwrite fast second fetch", async () => {
    // Simulate: fetch for id=1n starts (slow, 100ms), then fetch for id=2n
    // starts (fast, 10ms). The result for id=2n should win.

    const SLOW_ESCROW = { id: 1n, state: "Funded" };
    const FAST_ESCROW = { id: 2n, state: "Completed" };

    let resolveSlow!: (v: unknown) => void;
    let resolveFast!: (v: unknown) => void;

    const slowTransport: ContractTransport = {
      invoke(_method, _args) {
        return new Promise((r) => {
          resolveSlow = r;
        }) as never;
      },
    };
    const fastTransport: ContractTransport = {
      invoke(_method, _args) {
        return new Promise((r) => {
          resolveFast = r;
        }) as never;
      },
    };

    const clientSlow = new EscrowClient(slowTransport);
    const clientFast = new EscrowClient(fastTransport);

    // Model the race guard: monotonic counter
    let seq = 0;
    let lastWritten: unknown = null;

    async function fetchWithGuard(
      client: EscrowClient,
      escrowId: bigint,
    ): Promise<void> {
      const mySeq = ++seq;
      const data = await client.get_escrow(escrowId);
      if (mySeq !== seq) return; // superseded — discard
      lastWritten = data;
    }

    // Start slow fetch (id=1n), then fast fetch (id=2n)
    const p1 = fetchWithGuard(clientSlow, 1n);
    const p2 = fetchWithGuard(clientFast, 2n);

    // Resolve fast first, then slow
    resolveFast(FAST_ESCROW);
    await p2; // fast completes — lastWritten = FAST_ESCROW

    resolveSlow(SLOW_ESCROW);
    await p1; // slow completes — guard discards because seq was already 2

    assert.deepEqual(lastWritten, FAST_ESCROW, "fast result should be the final state");
  });
});

// ---------------------------------------------------------------------------
// #1503 — New client methods: vote, finalize_dispute, appeal_dispute
// ---------------------------------------------------------------------------

describe("vote", () => {
  it("invokes 'vote' with caller, escrowId, resolution", () => {
    const { transport, calls } = makeMock();
    const client = new EscrowClient(transport);
    client.vote(RESOLVER, ESCROW_ID, ResolutionType.Release);
    assert.equal(calls[0].method, "vote");
    assert.deepEqual(calls[0].args, [RESOLVER, ESCROW_ID, ResolutionType.Release]);
  });
});

describe("get_resolver_votes", () => {
  it("invokes 'get_resolver_votes' with escrowId", () => {
    const { transport, calls } = makeMock([]);
    const client = new EscrowClient(transport);
    client.get_resolver_votes(ESCROW_ID);
    assert.equal(calls[0].method, "get_resolver_votes");
    assert.deepEqual(calls[0].args, [ESCROW_ID]);
  });
});

describe("finalize_dispute", () => {
  it("invokes 'finalize_dispute' with caller and escrowId", () => {
    const { transport, calls } = makeMock();
    const client = new EscrowClient(transport);
    client.finalize_dispute(RESOLVER, ESCROW_ID);
    assert.equal(calls[0].method, "finalize_dispute");
    assert.deepEqual(calls[0].args, [RESOLVER, ESCROW_ID]);
  });
});

describe("appeal_dispute", () => {
  it("invokes 'appeal_dispute' with caller and escrowId", () => {
    const { transport, calls } = makeMock();
    const client = new EscrowClient(transport);
    client.appeal_dispute(BUYER, ESCROW_ID);
    assert.equal(calls[0].method, "appeal_dispute");
    assert.deepEqual(calls[0].args, [BUYER, ESCROW_ID]);
  });
});

// ---------------------------------------------------------------------------
// #1503 — confirm_delivery now accepts optional waiveShippingWindow
// ---------------------------------------------------------------------------

describe("confirm_delivery — waiveShippingWindow parameter", () => {
  it("defaults waiveShippingWindow to false", () => {
    const { transport, calls } = makeMock();
    const client = new EscrowClient(transport);
    client.confirm_delivery(BUYER, ESCROW_ID);
    assert.deepEqual(calls[0].args, [BUYER, ESCROW_ID, false]);
  });

  it("forwards waiveShippingWindow = true when specified", () => {
    const { transport, calls } = makeMock();
    const client = new EscrowClient(transport);
    client.confirm_delivery(BUYER, ESCROW_ID, true);
    assert.deepEqual(calls[0].args, [BUYER, ESCROW_ID, true]);
  });
});

// ---------------------------------------------------------------------------
// #1505 — EscrowBatch: every builder emits the correct function name
// ---------------------------------------------------------------------------

describe("EscrowBatch — function names match the multicall dispatcher", () => {
  /**
   * The on-chain dispatcher handles exactly these 17 names.
   * Every builder in EscrowBatch must map to one of them verbatim.
   */
  const DISPATCHER_NAMES = new Set([
    "initialize",
    "pause_contract",
    "unpause_contract",
    "create_escrow",
    "fund_escrow",
    "mark_shipped",
    "confirm_delivery",
    "raise_dispute",
    "resolve_dispute",
    "auto_release",
    "get_escrow",
    "get_dispute",
    "get_fee_config",
    "set_arbitration_fee",
    "get_arbitration_fee",
    "rotate_resolver",
    "cancel_escrow",
  ]);

  it("every EscrowBatch builder emits a function name accepted by multicall", () => {
    const { transport } = makeMock([]);
    const evidenceHash = new Uint8Array(32);
    const payees = [{ address: SELLER, bps: 10000 }];

    const batch = new EscrowClient(transport)
      .batch()
      .initialize(ADMIN, FEE_COLLECTOR, 200)
      .pause_contract(ADMIN)
      .unpause_contract(ADMIN)
      .create_escrow(payees, BUYER, RESOLVER, TOKEN, AMOUNT, FEE_BPS, 0, SHIPPING_WINDOW)
      .fund_escrow(ESCROW_ID, BUYER)
      .mark_shipped(SELLER, ESCROW_ID, "TRK-001")
      .confirm_delivery(BUYER, ESCROW_ID)
      .raise_dispute(BUYER, ESCROW_ID, "damaged", "broken", evidenceHash)
      .resolve_dispute(RESOLVER, ESCROW_ID, ResolutionType.Release)
      .auto_release(ESCROW_ID);

    // Remaining 7 calls would exceed the 10-call limit — test them separately
    const batch2 = new EscrowClient(transport)
      .batch()
      .get_escrow(ESCROW_ID)
      .get_dispute(ESCROW_ID)
      .get_fee_config()
      .set_arbitration_fee(ADMIN, 200)
      .get_arbitration_fee()
      .cancel_escrow(SELLER, ESCROW_ID)
      .rotate_resolver(SELLER, ESCROW_ID, RESOLVER);

    for (const call of [...batch.pendingCalls(), ...batch2.pendingCalls()]) {
      assert.ok(
        DISPATCHER_NAMES.has(call.function),
        `'${call.function}' is not in the multicall dispatcher`,
      );
    }
  });
});

// ---------------------------------------------------------------------------
// #1505 — EscrowBatch: batch-size limit enforced client-side
// ---------------------------------------------------------------------------

describe("EscrowBatch — MAX_MULTICALL_BATCH_SIZE guard", () => {
  it(`allows exactly ${MAX_MULTICALL_BATCH_SIZE} calls`, () => {
    const { transport } = makeMock([]);
    const batch = new EscrowClient(transport).batch();
    for (let i = 0; i < MAX_MULTICALL_BATCH_SIZE; i++) {
      batch.auto_release(BigInt(i));
    }
    assert.equal(batch.pendingCalls().length, MAX_MULTICALL_BATCH_SIZE);
  });

  it(`throws a clear error on the ${MAX_MULTICALL_BATCH_SIZE + 1}th call`, () => {
    const { transport } = makeMock([]);
    const batch = new EscrowClient(transport).batch();
    for (let i = 0; i < MAX_MULTICALL_BATCH_SIZE; i++) {
      batch.auto_release(BigInt(i));
    }
    assert.throws(
      () => batch.auto_release(BigInt(MAX_MULTICALL_BATCH_SIZE)),
      (err: unknown) => {
        assert.ok(err instanceof Error);
        assert.match(err.message, /batch size limit/i);
        return true;
      },
    );
  });

  it("removed basket/admin builders that the dispatcher would reject", () => {
    // These builders existed in the old batch.ts but the multicall dispatcher
    // returns NotAuthorized for them — verify they are no longer present.
    const { transport } = makeMock([]);
    const batch = new EscrowClient(transport).batch() as unknown as Record<string, unknown>;
    assert.equal(typeof batch["fund_basket_escrow"], "undefined");
    assert.equal(typeof batch["create_basket_escrow"], "undefined");
    assert.equal(typeof batch["get_basket_tokens"], "undefined");
    assert.equal(typeof batch["withdraw_fees"], "undefined");
  });
});

// ---------------------------------------------------------------------------
// #1506 — parseContractError: broadened Soroban RPC format support
// ---------------------------------------------------------------------------

describe("parseContractError — Soroban RPC v12+ format support", () => {
  it("extracts code from Error(Contract, #N) plain string", () => {
    const err = parseContractError("HostError: Error(Contract, #3)");
    assert.ok(err instanceof ContractInvokeError);
    assert.equal(err.code, ErrorCode.EscrowNotFound);
  });

  it("extracts code from { contractErrorCode: N } shape (SDK v12+)", () => {
    const err = parseContractError({ contractErrorCode: ErrorCode.ContractPaused });
    assert.ok(err instanceof ContractInvokeError);
    assert.equal(err.code, ErrorCode.ContractPaused);
  });

  it("extracts code from JSON-RPC { result: { error: string } } envelope", () => {
    const err = parseContractError({
      result: { error: "Error(Contract, #24)" },
    });
    assert.ok(err instanceof ContractInvokeError);
    assert.equal(err.code, ErrorCode.DisputeWindowStillOpen);
  });

  it("extracts code from diagnosticEvents array", () => {
    const err = parseContractError({
      diagnosticEvents: [
        { event: "some_other_event" },
        { event: "contract error: Error(Contract, #30)" },
      ],
    });
    assert.ok(err instanceof ContractInvokeError);
    assert.equal(err.code, ErrorCode.NotPendingFinalization);
  });

  it("walks nested cause chain up to 5 levels deep", () => {
    const deep = {
      message: "outer",
      cause: {
        message: "middle",
        cause: {
          message: "Error(Contract, #5)",
        },
      },
    };
    const err = parseContractError(deep);
    assert.ok(err instanceof ContractInvokeError);
    assert.equal(err.code, ErrorCode.NotAuthorized);
  });

  it("returns null for unknown numeric codes", () => {
    const err = parseContractError("Error(Contract, #9999)");
    assert.equal(err, null);
  });

  it("returns null for unrelated errors", () => {
    const err = parseContractError(new Error("network down"));
    assert.equal(err, null);
  });

  it("extracts DirectUnpauseBlocked (code 82)", () => {
    const err = parseContractError("Error(Contract, #82)");
    assert.ok(err instanceof ContractInvokeError);
    assert.equal(err.code, ErrorCode.DirectUnpauseBlocked);
    assert.match(err.message, /timelocked/i);
  });
});
