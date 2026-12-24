import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { ErrorCode, parseContractError } from "./errors.js";

describe("parseContractError", () => {
  it("distinguishes contract errors 81 through 87", () => {
    const cases = [
      [81, ErrorCode.EvidenceLimitReached],
      [82, ErrorCode.DirectUnpauseBlocked],
      [83, ErrorCode.InvalidSplitBps],
      [84, ErrorCode.StorageDecodeError],
      [85, ErrorCode.AppealWindowClosed],
      [86, ErrorCode.NoCancelProposal],
      [87, ErrorCode.CancelProposalExpired],
    ] as const;

    for (const [numericCode, expectedCode] of cases) {
      const error = parseContractError(`Error(Contract, #${numericCode})`);
      assert.equal(error?.code, expectedCode);
    }
  });
});
