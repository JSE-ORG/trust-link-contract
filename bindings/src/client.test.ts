/**
 * Integration tests for EscrowClient (#371).
 *
 * Uses a mock ContractTransport so the tests run without a live Soroban node.
 * Each test verifies that EscrowClient correctly serialises the method name and
 * argument list and returns the value produced by the transport.
 *
 * Run with: `npm run test` (compiles tests to `dist-test/` then runs Node's test runner).
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { EscrowClient, createBatch, type ContractTransport } from "./client.js";
import {
  EscrowState,
  DisputeStatus,
  ResolutionType,
  type EscrowData,
  type DisputeData,
  type FeeConfig,
  TimelockOperation,
} from "./types.js";

// ---------------------------------------------------------------------------
// Mock transport
// ---------------------------------------------------------------------------

function makeMockTransport(returnValue: unknown = undefined): {
  transport: ContractTransport;
  calls: { method: string; args: readonly unknown[] }[];
} {
  const calls: { method: string; args: readonly unknown[] }[] = [];
  const transport: ContractTransport = {
    invoke(method, args) {
      calls.push({ method, args });
      return returnValue as never;
    },
  };
  return { transport, calls };
}

// ---------------------------------------------------------------------------
// Fixture data
// ---------------------------------------------------------------------------

const ADMIN = "GADMIN000000000000000000000000000000000000000000000000000000";
const FEE_COLLECTOR = "GFEES000000000000000000000000000000000000000000000000000000";
const SELLER = "GSELLER00000000000000000000000000000000000000000000000000000";
const BUYER = "GBUYER000000000000000000000000000000000000000000000000000000";
const RESOLVER = "GRESOLVE000000000000000000000000000000000000000000000000000";
const TOKEN = "GTOKEN000000000000000000000000000000000000000000000000000000";

const ESCROW_ID = 1n;
const AMOUNT = 1_000_000n;
const FEE_BPS = 50;
const SHIPPING_WINDOW = 172_800n;

const MOCK_ESCROW: EscrowData = {
  payees: { inner: [{ address: SELLER, bps: 10000 }] },
  buyer: BUYER,
  resolvers: { tag: "Single", values: [RESOLVER] },
  token: TOKEN,
  amount: AMOUNT,
  fee_bps: FEE_BPS,
  resolver_fee_bps: 0,
  platform_fee_bps: 0,
  arbitration_fee_bps: 0,
  shipping_window: SHIPPING_WINDOW,
  packed_timestamps: 7_301_726_531_705_172_800n,
  state: EscrowState.Funded,
  shipped_at: 0n,
  tracking_id: null,
  delivered_at: 0n,
  notes: "",
  expires_at: null,
  grace_period: 0n,
};

const MOCK_DISPUTE: DisputeData = {
  escrow_id: ESCROW_ID,
  reason: "damaged",
  description: new TextEncoder().encode("Item arrived damaged"),
  evidence_hash: new Uint8Array(32),
  status: DisputeStatus.Active,
  disputed_at: 1_700_100_000n,
  tracking_id: null,
  resolution: 0,
  resolved_by: null,
  appeal_count: 0,
  resolved_at: 0n,
  arbitration_fee: 0n,
  resolver_fee: 0n,
  fees_charged: false,
  compensated_resolvers: [],
  resolution_reason: null,
  resolution_memo: new Uint8Array(),
};

const MOCK_FEE_CONFIG: FeeConfig = {
  protocol_fee_bps: 50,
  arbitration_fee_bps: 100,
};

// ---------------------------------------------------------------------------
// Single method invocation tests
// ---------------------------------------------------------------------------

describe("initialize", () => {
  it("invokes 'initialize' with admin and feeCollector args", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.initialize(ADMIN, FEE_COLLECTOR, 200);
    assert.equal(calls.length, 1);
    assert.equal(calls[0].method, "initialize");
    assert.deepEqual(calls[0].args, [ADMIN, FEE_COLLECTOR, 200]);
  });

  it("invokes 'initialize_with_allowlist' with strict genesis token list", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.initialize_with_allowlist(ADMIN, FEE_COLLECTOR, 200, [TOKEN]);
    assert.equal(calls.length, 1);
    assert.equal(calls[0].method, "initialize_with_allowlist");
    assert.deepEqual(calls[0].args, [ADMIN, FEE_COLLECTOR, 200, [TOKEN]]);
  });
});

describe("pause_contract", () => {
  it("invokes 'pause_contract' with caller", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.pause_contract(ADMIN);
    assert.equal(calls[0].method, "pause_contract");
    assert.deepEqual(calls[0].args, [ADMIN]);
  });
});

describe("unpause_contract", () => {
  it("invokes 'unpause_contract' with caller", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.unpause_contract(ADMIN);
    assert.equal(calls[0].method, "unpause_contract");
    assert.deepEqual(calls[0].args, [ADMIN]);
  });
});

describe("timelock governance wrappers", () => {
  it("invokes queue_set_admin and execute_set_admin with matching parameters", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.queue_set_admin(ADMIN, BUYER);
    client.execute_set_admin(ADMIN, BUYER);

    assert.deepEqual(calls, [
      { method: "queue_set_admin", args: [ADMIN, BUYER] },
      { method: "execute_set_admin", args: [ADMIN, BUYER] },
    ]);
  });

  it("invokes cancel_timelock_op with a typed operation", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.cancel_timelock_op(ADMIN, TimelockOperation.SetAdmin);

    assert.equal(calls[0].method, "cancel_timelock_op");
    assert.deepEqual(calls[0].args, [ADMIN, TimelockOperation.SetAdmin]);
  });

  it("reads pending timelock proposals by operation", () => {
    const { transport, calls } = makeMockTransport(null);
    const client = new EscrowClient(transport);
    const proposal = client.get_timelock_op(TimelockOperation.SetAdmin);

    assert.equal(calls[0].method, "get_timelock_op");
    assert.deepEqual(calls[0].args, [TimelockOperation.SetAdmin]);
    assert.equal(proposal, null);
  });

  it("invokes the fee collector and treasury acceptance methods", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.accept_fee_collector(FEE_COLLECTOR);
    client.accept_treasury(FEE_COLLECTOR);

    assert.deepEqual(calls, [
      { method: "accept_fee_collector", args: [FEE_COLLECTOR] },
      { method: "accept_treasury", args: [FEE_COLLECTOR] },
    ]);
  });

  it("invokes claim_accumulated_fees and returns the collected amount", () => {
    const { transport, calls } = makeMockTransport(123n);
    const client = new EscrowClient(transport);
    const claimed = client.claim_accumulated_fees(FEE_COLLECTOR, TOKEN);

    assert.equal(calls[0].method, "claim_accumulated_fees");
    assert.deepEqual(calls[0].args, [FEE_COLLECTOR, TOKEN]);
    assert.equal(claimed, 123n);
  });
});

describe("withdraw_fees", () => {
  it("invokes 'withdraw_fees' with caller, token, to, and amount", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.withdraw_fees(ADMIN, TOKEN, FEE_COLLECTOR, AMOUNT);
    assert.equal(calls[0].method, "withdraw_fees");
    assert.deepEqual(calls[0].args, [ADMIN, TOKEN, FEE_COLLECTOR, AMOUNT]);
  });
});

describe("create_escrow", () => {
  it("invokes 'create_escrow' with all nine contract arguments", () => {
    const { transport, calls } = makeMockTransport(ESCROW_ID);
    const client = new EscrowClient(transport);
    const payees = [{ address: SELLER, bps: 10000 }];
    const id = client.create_escrow(payees, BUYER, RESOLVER, TOKEN, AMOUNT, FEE_BPS, 0, SHIPPING_WINDOW, "order-42");
    assert.equal(calls[0].method, "create_escrow");
    assert.deepEqual(
      calls[0].args,
      [payees, BUYER, RESOLVER, TOKEN, AMOUNT, FEE_BPS, 0, SHIPPING_WINDOW, "order-42"],
    );
    assert.equal(id, ESCROW_ID);
  });

  it("defaults notes to null when omitted", () => {
    const { transport, calls } = makeMockTransport(ESCROW_ID);
    const client = new EscrowClient(transport);
    const payees = [{ address: SELLER, bps: 10000 }];
    client.create_escrow(payees, BUYER, RESOLVER, TOKEN, AMOUNT, FEE_BPS, 0, SHIPPING_WINDOW);
    assert.deepEqual(
      calls[0].args,
      [payees, BUYER, RESOLVER, TOKEN, AMOUNT, FEE_BPS, 0, SHIPPING_WINDOW, null],
    );
  });

  it("accepts a single seller address as the polymorphic payee form", () => {
    const { transport, calls } = makeMockTransport(ESCROW_ID);
    const client = new EscrowClient(transport);
    client.create_escrow(SELLER, BUYER, RESOLVER, TOKEN, AMOUNT, FEE_BPS, 0, SHIPPING_WINDOW);
    assert.equal(calls[0].args[0], SELLER);
  });
});

describe("fund_escrow", () => {
  it("invokes 'fund_escrow' with escrowId and buyer", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.fund_escrow(ESCROW_ID, BUYER);
    assert.equal(calls[0].method, "fund_escrow");
    assert.deepEqual(calls[0].args, [ESCROW_ID, BUYER]);
  });
});

describe("mark_shipped", () => {
  it("invokes 'mark_shipped' with caller, escrowId, and trackingId", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.mark_shipped(SELLER, ESCROW_ID, "TRACK001");
    assert.equal(calls[0].method, "mark_shipped");
    assert.deepEqual(calls[0].args, [SELLER, ESCROW_ID, "TRACK001"]);
  });
});

describe("confirm_delivery", () => {
  it("invokes 'confirm_delivery' with caller, escrowId, and waiveShippingWindow defaulting to false", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.confirm_delivery(BUYER, ESCROW_ID);
    assert.equal(calls[0].method, "confirm_delivery");
    assert.deepEqual(calls[0].args, [BUYER, ESCROW_ID, false]);
  });

  it("forwards waiveShippingWindow = true when specified", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.confirm_delivery(BUYER, ESCROW_ID, true);
    assert.deepEqual(calls[0].args, [BUYER, ESCROW_ID, true]);
  });
});

describe("raise_dispute", () => {
  it("invokes 'raise_dispute' with all required args", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    const evidenceHash = new Uint8Array(32);
    client.raise_dispute(BUYER, ESCROW_ID, "damaged", "Item arrived damaged", evidenceHash);
    assert.equal(calls[0].method, "raise_dispute");
    assert.deepEqual(calls[0].args, [BUYER, ESCROW_ID, "damaged", "Item arrived damaged", evidenceHash]);
  });
});

describe("resolve_dispute", () => {
  it("invokes 'resolve_dispute' with Release resolution", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.resolve_dispute(RESOLVER, ESCROW_ID, ResolutionType.Release);
    assert.equal(calls[0].method, "resolve_dispute");
    assert.deepEqual(calls[0].args, [RESOLVER, ESCROW_ID, ResolutionType.Release]);
  });

  it("invokes 'resolve_dispute' with Refund resolution", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.resolve_dispute(RESOLVER, ESCROW_ID, ResolutionType.Refund);
    assert.deepEqual(calls[0].args, [RESOLVER, ESCROW_ID, ResolutionType.Refund]);
  });
});

describe("auto_release", () => {
  it("invokes 'auto_release' with escrowId", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.auto_release(ESCROW_ID);
    assert.equal(calls[0].method, "auto_release");
    assert.deepEqual(calls[0].args, [ESCROW_ID]);
  });
});

describe("asynchronous mutual cancellation", () => {
  it("serializes proposal and acceptance arguments", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.propose_mutual_cancel(BUYER, ESCROW_ID, 7200n);
    client.accept_mutual_cancel(SELLER, ESCROW_ID);
    assert.deepEqual(calls, [
      {
        method: "propose_mutual_cancel",
        args: [BUYER, ESCROW_ID, 7200n],
      },
      {
        method: "accept_mutual_cancel",
        args: [SELLER, ESCROW_ID],
      },
    ]);
  });
});

describe("batch_reclaim_expired", () => {
  it("serializes the ID list and returns successfully reclaimed IDs", () => {
    const ids = [1n, 2n, 3n];
    const { transport, calls } = makeMockTransport(ids);
    const client = new EscrowClient(transport);
    assert.deepEqual(client.batch_reclaim_expired(ids), ids);
    assert.equal(calls[0].method, "batch_reclaim_expired");
    assert.deepEqual(calls[0].args, [ids]);
  });
});

describe("get_escrow", () => {
  it("invokes 'get_escrow' and returns EscrowData", () => {
    const { transport, calls } = makeMockTransport(MOCK_ESCROW);
    const client = new EscrowClient(transport);
    const data = client.get_escrow(ESCROW_ID);
    assert.equal(calls[0].method, "get_escrow");
    assert.deepEqual(calls[0].args, [ESCROW_ID]);
    assert.deepEqual(data, MOCK_ESCROW);
  });
});

describe("get_dispute", () => {
  it("invokes 'get_dispute' and returns DisputeData when present", () => {
    const { transport, calls } = makeMockTransport(MOCK_DISPUTE);
    const client = new EscrowClient(transport);
    const dispute = client.get_dispute(ESCROW_ID);
    assert.equal(calls[0].method, "get_dispute");
    assert.deepEqual(calls[0].args, [ESCROW_ID]);
    assert.deepEqual(dispute, MOCK_DISPUTE);
  });

  describe("dispute evidence queries", () => {
    it("invokes the paginated evidence and count queries", () => {
      const { transport, calls } = makeMockTransport([]);
      const client = new EscrowClient(transport);
      client.get_dispute_evidence_page(ESCROW_ID, 2, 10);
      client.get_dispute_evidence_count(ESCROW_ID);

      assert.deepEqual(calls, [
        {
          method: "get_dispute_evidence_page",
          args: [ESCROW_ID, 2, 10],
        },
        { method: "get_dispute_evidence_count", args: [ESCROW_ID] },
      ]);
    });
  });

  it("returns null when no dispute exists", () => {
    const { transport } = makeMockTransport(null);
    const client = new EscrowClient(transport);
    const dispute = client.get_dispute(ESCROW_ID);
    assert.equal(dispute, null);
  });
});

describe("get_fee_config", () => {
  it("invokes 'get_fee_config' and returns FeeConfig", () => {
    const { transport, calls } = makeMockTransport(MOCK_FEE_CONFIG);
    const client = new EscrowClient(transport);
    const config = client.get_fee_config();
    assert.equal(calls[0].method, "get_fee_config");
    assert.deepEqual(calls[0].args, []);
    assert.deepEqual(config, MOCK_FEE_CONFIG);
  });
});

describe("set_arbitration_fee", () => {
  it("invokes 'set_arbitration_fee' with caller and feeBps", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.set_arbitration_fee(ADMIN, 200);
    assert.equal(calls[0].method, "set_arbitration_fee");
    assert.deepEqual(calls[0].args, [ADMIN, 200]);
  });
});

describe("get_arbitration_fee", () => {
  it("invokes 'get_arbitration_fee' and returns the fee value", () => {
    const { transport, calls } = makeMockTransport(200);
    const client = new EscrowClient(transport);
    const fee = client.get_arbitration_fee();
    assert.equal(calls[0].method, "get_arbitration_fee");
    assert.deepEqual(calls[0].args, []);
    assert.equal(fee, 200);
  });
});

describe("rotate_resolver", () => {
  it("invokes 'rotate_resolver' with caller, escrowId, and newResolver", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    const newResolver = "GNEWRESOLV0000000000000000000000000000000000000000000000000";
    client.rotate_resolver(SELLER, ESCROW_ID, newResolver);
    assert.equal(calls[0].method, "rotate_resolver");
    assert.deepEqual(calls[0].args, [SELLER, ESCROW_ID, newResolver]);
  });
});

describe("cancel_escrow", () => {
  it("invokes 'cancel_escrow' with caller and escrowId", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.cancel_escrow(SELLER, ESCROW_ID);
    assert.equal(calls[0].method, "cancel_escrow");
    assert.deepEqual(calls[0].args, [SELLER, ESCROW_ID]);
  });
});

// ---------------------------------------------------------------------------
// Basket (multi-token) escrows
// ---------------------------------------------------------------------------

describe("create_basket_escrow", () => {
  it("invokes 'create_basket_escrow' with tokens/amounts and returns the escrow id", () => {
    const { transport, calls } = makeMockTransport(ESCROW_ID);
    const client = new EscrowClient(transport);
    const tokens = [TOKEN, "GTOKEN200000000000000000000000000000000000000000000000000000"];
    const amounts = [AMOUNT, 500_000n];
    const id = client.create_basket_escrow(
      SELLER,
      BUYER,
      RESOLVER,
      tokens,
      amounts,
      FEE_BPS,
      SHIPPING_WINDOW,
      "basket notes",
      1_700_000_000n,
      3_600n,
    );
    assert.equal(calls[0].method, "create_basket_escrow");
    assert.deepEqual(calls[0].args, [
      SELLER,
      BUYER,
      RESOLVER,
      tokens,
      amounts,
      FEE_BPS,
      SHIPPING_WINDOW,
      "basket notes",
      1_700_000_000n,
      3_600n,
    ]);
    assert.equal(id, ESCROW_ID);
  });
});

describe("fund_basket_escrow", () => {
  it("invokes 'fund_basket_escrow' with escrowId and buyer", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.fund_basket_escrow(ESCROW_ID, BUYER);
    assert.equal(calls[0].method, "fund_basket_escrow");
    assert.deepEqual(calls[0].args, [ESCROW_ID, BUYER]);
  });
});

describe("get_basket_tokens", () => {
  it("invokes 'get_basket_tokens' and returns the token entries", () => {
    const entries = [
      { token: TOKEN, amount: AMOUNT },
      { token: "GTOKEN200000000000000000000000000000000000000000000000000000", amount: 500_000n },
    ];
    const { transport, calls } = makeMockTransport(entries);
    const client = new EscrowClient(transport);
    const result = client.get_basket_tokens(ESCROW_ID);
    assert.equal(calls[0].method, "get_basket_tokens");
    assert.deepEqual(calls[0].args, [ESCROW_ID]);
    assert.deepEqual(result, entries);
  });
});

// ---------------------------------------------------------------------------
// Phase 2 — vote, finalize_dispute, appeal_dispute, get_resolver_votes
// ---------------------------------------------------------------------------

describe("vote", () => {
  it("invokes 'vote' with caller, escrowId, and resolution", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.vote(RESOLVER, ESCROW_ID, ResolutionType.Release);
    assert.equal(calls[0].method, "vote");
    assert.deepEqual(calls[0].args, [RESOLVER, ESCROW_ID, ResolutionType.Release]);
  });
});

describe("get_resolver_votes", () => {
  it("invokes 'get_resolver_votes' with escrowId and returns vote list", () => {
    const { transport, calls } = makeMockTransport([]);
    const client = new EscrowClient(transport);
    client.get_resolver_votes(ESCROW_ID);
    assert.equal(calls[0].method, "get_resolver_votes");
    assert.deepEqual(calls[0].args, [ESCROW_ID]);
  });
});

describe("finalize_dispute", () => {
  it("invokes 'finalize_dispute' with caller and escrowId", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.finalize_dispute(RESOLVER, ESCROW_ID);
    assert.equal(calls[0].method, "finalize_dispute");
    assert.deepEqual(calls[0].args, [RESOLVER, ESCROW_ID]);
  });
});

describe("appeal_dispute", () => {
  it("invokes 'appeal_dispute' with caller and escrowId", () => {
    const { transport, calls } = makeMockTransport();
    const client = new EscrowClient(transport);
    client.appeal_dispute(BUYER, ESCROW_ID);
    assert.equal(calls[0].method, "appeal_dispute");
    assert.deepEqual(calls[0].args, [BUYER, ESCROW_ID]);
  });
});

// ---------------------------------------------------------------------------
// Transport: async support
// ---------------------------------------------------------------------------

describe("async transport", () => {
  it("get_escrow resolves the Promise returned by transport.invoke", async () => {
    const asyncTransport: ContractTransport = {
      invoke(_method, _args) {
        return Promise.resolve(MOCK_ESCROW) as never;
      },
    };
    const client = new EscrowClient(asyncTransport);
    const data = await client.get_escrow(ESCROW_ID);
    assert.deepEqual(data, MOCK_ESCROW);
  });

  it("get_dispute resolves null when no dispute exists (async)", async () => {
    const asyncTransport: ContractTransport = {
      invoke() {
        return Promise.resolve(null) as never;
      },
    };
    const client = new EscrowClient(asyncTransport);
    const result = await client.get_dispute(ESCROW_ID);
    assert.equal(result, null);
  });
});

// ---------------------------------------------------------------------------
// Multicall and Batching Tests
// ---------------------------------------------------------------------------

describe("multicall", () => {
  it("invokes 'multicall' with calls array and returns results", () => {
    const mockResults = [null, null];
    const { transport, calls } = makeMockTransport(mockResults);
    const client = new EscrowClient(transport);
    const results = client.multicall([
      { function: "fund_escrow", args: [ESCROW_ID, BUYER] },
      { function: "mark_shipped", args: [SELLER, ESCROW_ID, "TRACK001"] },
    ]);
    assert.equal(calls.length, 1);
    assert.equal(calls[0].method, "multicall");
    assert.deepEqual(calls[0].args, [[
      { function: "fund_escrow", args: [ESCROW_ID, BUYER] },
      { function: "mark_shipped", args: [SELLER, ESCROW_ID, "TRACK001"] },
    ]]);
    assert.deepEqual(results, mockResults);
  });
});

describe("EscrowBatch / batch / createBatch", () => {
  it("builds calls and invokes multicall on client.execute()", async () => {
    const mockResults = [null, null, MOCK_ESCROW];
    const { transport, calls } = makeMockTransport(mockResults);
    const client = new EscrowClient(transport);
    const results = await client
      .batch()
      .fund_escrow(ESCROW_ID, BUYER)
      .mark_shipped(SELLER, ESCROW_ID, "TRACK001")
      .get_escrow(ESCROW_ID)
      .execute();

    assert.equal(calls.length, 1);
    assert.equal(calls[0].method, "multicall");
    assert.deepEqual(calls[0].args, [[
      { function: "fund_escrow", args: [ESCROW_ID, BUYER] },
      { function: "mark_shipped", args: [SELLER, ESCROW_ID, "TRACK001"] },
      { function: "get_escrow", args: [ESCROW_ID] },
    ]]);
    assert.deepEqual(results, mockResults);
  });

  it("createBatch creates and executes a batch using the transport directly", async () => {
    const mockResults = [true];
    const { transport, calls } = makeMockTransport(mockResults);
    const results = await createBatch(transport)
      .auto_release(ESCROW_ID)
      .execute();

    assert.equal(calls.length, 1);
    assert.equal(calls[0].method, "multicall");
    assert.deepEqual(calls[0].args, [[
      { function: "auto_release", args: [ESCROW_ID] }
    ]]);
    assert.deepEqual(results, mockResults);
  });

  it("pendingCalls returns a snapshot of calls", () => {
    const { transport } = makeMockTransport();
    const batch = new EscrowClient(transport).batch()
      .fund_escrow(ESCROW_ID, BUYER)
      .mark_shipped(SELLER, ESCROW_ID, "TRACK001");

    assert.deepEqual(batch.pendingCalls(), [
      { function: "fund_escrow", args: [ESCROW_ID, BUYER] },
      { function: "mark_shipped", args: [SELLER, ESCROW_ID, "TRACK001"] },
    ]);
  });

  it("handles alternative fluent builders correctly", () => {
    const { transport } = makeMockTransport();
    const evidenceHash = new Uint8Array(32);
    const payees = [{ address: SELLER, bps: 10000 }];

    // Exercise two batches of different sizes.
    const batch = new EscrowClient(transport).batch()
      .initialize(ADMIN, FEE_COLLECTOR, 200)
      .pause_contract(ADMIN)
      .unpause_contract(ADMIN)
      .create_escrow(payees, BUYER, RESOLVER, TOKEN, AMOUNT, FEE_BPS, 0, SHIPPING_WINDOW)
      .confirm_delivery(BUYER, ESCROW_ID)
      .raise_dispute(BUYER, ESCROW_ID, "damaged", "Item arrived damaged", evidenceHash)
      .resolve_dispute(RESOLVER, ESCROW_ID, ResolutionType.Release)
      .get_dispute(ESCROW_ID)
      .get_fee_config()
      .set_arbitration_fee(ADMIN, 200);

    const batch2 = new EscrowClient(transport).batch()
      .get_arbitration_fee()
      .cancel_escrow(SELLER, ESCROW_ID)
      .rotate_resolver(SELLER, ESCROW_ID, RESOLVER);

    assert.equal(batch.pendingCalls().length, 10);
    assert.equal(batch2.pendingCalls().length, 3);
  });
});
