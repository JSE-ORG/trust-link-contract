import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { ErrorCode, parseContractError } from "./errors.js";

describe("parseContractError", () => {
  it("distinguishes contract errors 81 through 83", () => {
    const cases = [
      [81, ErrorCode.DirectUnpauseBlocked],
      [82, ErrorCode.InvalidSplitBps],
      [83, ErrorCode.EvidenceLimitReached],
    ] as const;

    for (const [numericCode, expectedCode] of cases) {
      const error = parseContractError(`Error(Contract, #${numericCode})`);
      assert.equal(error?.code, expectedCode);
    }
  });
});
