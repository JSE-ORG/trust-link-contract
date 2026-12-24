import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, it } from "node:test";

import { contractAbi, isReadOnlyMethod, READ_ONLY_METHODS } from "./abi.js";

const CONTRACT_SOURCES = ["admin.rs", "instructions.rs", "disputes.rs", "queries.rs"];

interface RustFunction {
  name: string;
  inputs: string[];
  inputTypes: string[];
  output: string;
  testOnly: boolean;
}

function splitTopLevel(value: string): string[] {
  const items: string[] = [];
  let start = 0;
  let angle = 0;
  let paren = 0;
  let bracket = 0;

  for (let index = 0; index < value.length; index += 1) {
    const char = value[index];
    if (char === "<") angle += 1;
    else if (char === ">") angle -= 1;
    else if (char === "(") paren += 1;
    else if (char === ")") paren -= 1;
    else if (char === "[") bracket += 1;
    else if (char === "]") bracket -= 1;
    else if (char === "," && angle === 0 && paren === 0 && bracket === 0) {
      const item = value.slice(start, index).trim();
      if (item) items.push(item);
      start = index + 1;
    }
  }

  const finalItem = value.slice(start).trim();
  if (finalItem) items.push(finalItem);
  return items;
}

function normalizeRustType(value: string): string {
  return value
    .replace(/\s+/g, "")
    .replace(/(?:soroban_sdk::|crate::types::|crate::)/g, "");
}

function parseOutput(source: string, closeParen: number): string {
  const bodyStart = source.indexOf("{", closeParen + 1);
  const returnSource = source.slice(closeParen + 1, bodyStart).trim();
  if (!returnSource.startsWith("->")) return "void";

  let output = normalizeRustType(returnSource.slice(2));
  if (output.startsWith("Result<") && output.endsWith(">")) {
    output = splitTopLevel(output.slice("Result<".length, -1))[0];
  }
  return output === "()" ? "void" : output;
}

function exportedRustFunctions(): RustFunction[] {
  const functions = new Map<string, RustFunction>();

  for (const file of CONTRACT_SOURCES) {
    const source = readFileSync(
      resolve(process.cwd(), "../contracts/escrow/src", file),
      "utf8",
    );
    const declarations = /pub\s+fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(/g;

    for (const match of source.matchAll(declarations)) {
      const matchIndex = match.index ?? 0;
      const name = match[1]!;
      const openParen = source.indexOf("(", matchIndex);
      let depth = 0;
      let closeParen = -1;
      for (let index = openParen; index < source.length; index += 1) {
        if (source[index] === "(") depth += 1;
        else if (source[index] === ")") {
          depth -= 1;
          if (depth === 0) {
            closeParen = index;
            break;
          }
        }
      }
      assert.notEqual(closeParen, -1, `unclosed Rust signature for ${name}`);

      const inputs: string[] = [];
      const inputTypes: string[] = [];
      for (const argument of splitTopLevel(source.slice(openParen + 1, closeParen))) {
        const colon = argument.indexOf(":");
        assert.notEqual(colon, -1, `cannot parse ${name} argument: ${argument}`);
        const input = argument.slice(0, colon).trim();
        const inputType = normalizeRustType(argument.slice(colon + 1));
        if (inputType === "Env") continue;
        inputs.push(input);
        inputTypes.push(inputType);
      }

      const prefix = source.slice(Math.max(0, matchIndex - 180), matchIndex);
      const testOnly = /#\[cfg\(any\(test,\s*feature\s*=\s*"testutils"\)\)\]\s*$/.test(prefix);
      // `sanction_resolver` has two declarations in the source tree. The
      // admin module is first and is the canonical public ABI declaration.
      if (!functions.has(name)) {
        functions.set(name, {
          name,
          inputs,
          inputTypes,
          output: parseOutput(source, closeParen),
          testOnly,
        });
      }
    }
  }

  return [...functions.values()];
}

describe("contractAbi", () => {
  it("matches every production and testutils contract entry point", () => {
    const rustFunctions = exportedRustFunctions();
    const abiFunctions = [...contractAbi.functions];
    assert.deepEqual(
      abiFunctions.map((fn) => fn.name).sort(),
      rustFunctions.map((fn) => fn.name).sort(),
    );

    for (const rustFunction of rustFunctions) {
      const abiFunction = abiFunctions.find((fn) => fn.name === rustFunction.name);
      assert.ok(abiFunction, `missing ABI function ${rustFunction.name}`);
      assert.deepEqual(abiFunction.inputs, rustFunction.inputs, `${rustFunction.name} input names`);
      assert.deepEqual(
        abiFunction.inputTypes.map(normalizeRustType),
        rustFunction.inputTypes,
        `${rustFunction.name} input types`,
      );
      assert.equal(normalizeRustType(abiFunction.output), rustFunction.output, `${rustFunction.name} output`);
      assert.equal(
        Boolean("testOnly" in abiFunction && abiFunction.testOnly),
        rustFunction.testOnly,
        `${rustFunction.name} build scope`,
      );
    }
  });

  it("marks ABI-listed non-get queries as read-only", () => {
    assert.ok(READ_ONLY_METHODS.has("is_action_paused"));
    assert.ok(READ_ONLY_METHODS.has("calculate_appeal_fee"));
    assert.equal(isReadOnlyMethod("fund_escrow"), false);
    assert.equal(isReadOnlyMethod("is_action_paused"), true);
  });
});
