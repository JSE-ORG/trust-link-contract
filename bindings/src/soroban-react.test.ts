import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { isReadOnlyMethod } from "./abi.js";
import { createSorobanTransport, WalletNotConnectedError } from "./soroban-react.js";

const CONTRACT = "CA3D5KRYM6CB7OWQ6TWYRR3Z4T7GNZLKERYNZGGA5SOAOPIFY6YQGAXE";

describe("createSorobanTransport wallet requirements", () => {
  it("classifies non-get query methods as read-only", () => {
    assert.equal(isReadOnlyMethod("is_action_paused"), true);
    assert.equal(isReadOnlyMethod("calculate_appeal_fee"), true);
    assert.equal(isReadOnlyMethod("fund_escrow"), false);
  });

  it("rejects an unsigned state-changing method before contacting RPC", async () => {
    const transport = createSorobanTransport({
      contractId: CONTRACT,
      rpcUrl: "https://rpc.invalid",
      context: {},
    });

    await assert.rejects(
      async () => transport.invoke("fund_escrow", [1n, CONTRACT]),
      WalletNotConnectedError,
    );
  });

  it("rejects a mutating call when a signer has no caller address", async () => {
    const transport = createSorobanTransport({
      contractId: CONTRACT,
      rpcUrl: "https://rpc.invalid",
      context: { signTransaction: async () => "unused" },
    });

    await assert.rejects(
      async () => transport.invoke("fund_escrow", [1n, CONTRACT]),
      WalletNotConnectedError,
    );
  });
});
