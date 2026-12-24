/**
 * Soroban React adapter — wires the Freighter wallet into `ContractTransport`.
 *
 * This module shows how to connect @soroban-react (or a Freighter-direct
 * approach) to the `EscrowClient` and the React hooks in `hooks.ts`.
 *
 * ## Dependencies
 * Install alongside this package:
 * ```bash
 * npm install @stellar/freighter-api @soroban-react/core @soroban-react/chains
 * npm install @stellar/stellar-sdk
 * ```
 *
 * @module soroban-react
 */

import type { ContractTransport } from "./client.js";
import { isReadOnlyMethod } from "./abi.js";
import { encodeArgs } from "./encoding.js";

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/**
 * Minimal interface of the Soroban React context value that this adapter
 * consumes. Keeps the adapter loosely coupled to the `@soroban-react/core`
 * package version.
 */
export interface SorobanContextLike {
  /** The RPC server base URL (e.g. `https://soroban-testnet.stellar.org`). */
  serverHorizon?: string;
  /** Current network passphrase. */
  activeNetwork?: string;
  /** Active wallet public key (Stellar G-address). */
  address?: string;
  /**
   * Sign and submit a transaction, returning the result XDR string.
   * `@soroban-react/core` exposes this as `server.sendTransaction` after
   * signing with the active connector.
   */
  signTransaction?: (xdr: string, opts?: Record<string, unknown>) => Promise<string>;
}

/**
 * Options for `createSorobanTransport`.
 */
export interface SorobanTransportOptions {
  /** Deployed contract address on the current network. */
  contractId: string;
  /** Soroban context (from `useSoroban()` or constructed manually). */
  context: SorobanContextLike;
  /**
   * Optional RPC URL override. Falls back to `context.serverHorizon`.
   */
  rpcUrl?: string;
  /** Network passphrase. Falls back to `context.activeNetwork`. */
  networkPassphrase?: string;
}

/** A mutating contract call was attempted without a connected signing wallet. */
export class WalletNotConnectedError extends Error {
  constructor(method: string) {
    super(`A connected wallet is required to invoke mutating method '${method}'.`);
    this.name = "WalletNotConnectedError";
  }
}

// ---------------------------------------------------------------------------
// Transport factory
// ---------------------------------------------------------------------------

/**
 * Build a `ContractTransport` backed by a Soroban React context + Freighter.
 *
 * The returned transport calls the contract via JSON-RPC simulation for
 * read-only methods, and signs + submits for mutating methods.
 *
 * @example
 * ```tsx
 * import { useSoroban } from "@soroban-react/core";
 * import { createSorobanTransport } from "@trustlink/contract-bindings/soroban-react";
 * import { useEscrow } from "@trustlink/contract-bindings/hooks";
 *
 * const CONTRACT_ID = "C...YOUR_CONTRACT_ADDRESS";
 *
 * export function EscrowView({ id }: { id: bigint }) {
 *   const soroban = useSoroban();
 *   const transport = createSorobanTransport({ contractId: CONTRACT_ID, context: soroban });
 *   const { data, loading, error } = useEscrow(transport, id);
 *
 *   if (loading) return <p>Loading…</p>;
 *   if (error)   return <p>Error: {error.message}</p>;
 *   return <pre>{JSON.stringify(data, null, 2)}</pre>;
 * }
 * ```
 */
export function createSorobanTransport(options: SorobanTransportOptions): ContractTransport {
  const { contractId, context, rpcUrl, networkPassphrase } = options;

  return {
    invoke<TReturn>(method: string, args: readonly unknown[]): Promise<TReturn> {
      return invokeSoroban<TReturn>({
        contractId,
        method,
        args,
        rpcUrl: rpcUrl ?? context.serverHorizon ?? "",
        networkPassphrase: networkPassphrase ?? context.activeNetwork ?? "",
        callerAddress: context.address,
        signTransaction: context.signTransaction,
      });
    },
  };
}

// ---------------------------------------------------------------------------
// Low-level invocation helper
// ---------------------------------------------------------------------------

interface InvokeParams {
  contractId: string;
  method: string;
  args: readonly unknown[];
  rpcUrl: string;
  networkPassphrase: string;
  callerAddress?: string;
  signTransaction?: (xdr: string, opts?: Record<string, unknown>) => Promise<string>;
}

/**
 * Simulate or sign-and-submit a contract call via Soroban RPC.
 *
 * For ABI-listed read-only contract methods this performs a simulation and
 * returns the decoded result. Mutating methods require both a wallet address
 * and a signing function.
 *
 * @internal
 */
async function invokeSoroban<TReturn>({
  contractId,
  method,
  args,
  rpcUrl,
  networkPassphrase,
  callerAddress,
  signTransaction,
}: InvokeParams): Promise<TReturn> {
  const isReadOnly = isReadOnlyMethod(method);
  if (!isReadOnly && (!callerAddress || !signTransaction)) {
    throw new WalletNotConnectedError(method);
  }

  // Dynamic import keeps Stellar SDK out of the module graph for consumers
  // that only use the type definitions.
  const {
    Contract,
    TransactionBuilder,
    Networks,
    BASE_FEE,
    nativeToScVal,
    scValToNative,
    rpc,
    Account,
    Keypair,
  } = await import("@stellar/stellar-sdk");

  const server = new rpc.Server(rpcUrl, { allowHttp: false });

  // Build a dummy source account when no wallet is connected (simulation only).
  const sourceAddress = callerAddress ?? Keypair.random().publicKey();
  const account = await server.getAccount(sourceAddress).catch(() => {
    return new Account(sourceAddress, "0");
  });

  const contract = new Contract(contractId);
  // `encodeArgs` promotes address-shaped strings (and the `address` field of
  // a payee object) to `ScVal::Address`, which the contract's `Address`
  // parameters require — `nativeToScVal` alone would encode them as strings.
  const scArgs = encodeArgs(args, nativeToScVal);

  const tx = new TransactionBuilder(account, {
    fee: BASE_FEE,
    networkPassphrase: networkPassphrase || Networks.TESTNET,
  })
    .addOperation(contract.call(method, ...scArgs))
    .setTimeout(30)
    .build();

  // Read-only path: simulate and decode without requesting wallet approval.
  if (isReadOnly) {
    const sim = await server.simulateTransaction(tx);
    if (rpc.Api.isSimulationError(sim)) {
      // Preserve the full Soroban diagnostic string so parseContractError
      // can extract the Error(Contract, #N) code downstream (#1506).
      const err = new Error(`Simulation failed: ${sim.error}`) as Error & {
        simulationError?: string;
        diagnosticEvents?: unknown[];
      };
      err.simulationError = sim.error;
      // Attach diagnostic events when present (Soroban SDK ≥ v12).
      const simAny = sim as unknown as Record<string, unknown>;
      if (Array.isArray(simAny["events"])) {
        err.diagnosticEvents = simAny["events"] as unknown[];
      }
      throw err;
    }
    if (!rpc.Api.isSimulationSuccess(sim) || !sim.result) {
      throw new Error("Simulation returned no result.");
    }
    return scValToNative(sim.result.retval) as TReturn;
  }

  // Mutating path: prepare → sign → submit → poll
  if (!signTransaction) {
    throw new WalletNotConnectedError(method);
  }
  const prepared = await server.prepareTransaction(tx);
  const signedXdr = await signTransaction(prepared.toXDR(), {
    networkPassphrase,
  });

  const { Transaction } = await import("@stellar/stellar-sdk");
  const signedTx = new Transaction(signedXdr, networkPassphrase);
  const sendResult = await server.sendTransaction(signedTx);

  if (sendResult.status === "ERROR") {
    // Attach the full errorResult so parseContractError can inspect it.
    const err = new Error(
      `Transaction failed: ${JSON.stringify(sendResult.errorResult)}`,
    ) as Error & { errorResult?: unknown; diagnosticEvents?: unknown[] };
    err.errorResult = sendResult.errorResult;
    const sendAny = sendResult as unknown as Record<string, unknown>;
    if (Array.isArray(sendAny["diagnosticEvents"])) {
      err.diagnosticEvents = sendAny["diagnosticEvents"] as unknown[];
    }
    throw err;
  }

  // Poll until finality
  let getResult = await server.getTransaction(sendResult.hash);
  while (getResult.status === "NOT_FOUND") {
    await sleep(1500);
    getResult = await server.getTransaction(sendResult.hash);
  }

  if (getResult.status === "FAILED") {
    // Attach the raw result so parseContractError can walk it (#1506).
    const err = new Error(
      `Transaction failed on-chain: ${sendResult.hash}`,
    ) as Error & { txHash?: string; getTransactionResult?: unknown };
    err.txHash = sendResult.hash;
    err.getTransactionResult = getResult;
    throw err;
  }

  // Decode return value when present
  const returnVal = (getResult as unknown as Record<string, unknown>)["returnValue"];
  if (returnVal) {
    return scValToNative(returnVal as Parameters<typeof scValToNative>[0]) as TReturn;
  }

  return undefined as unknown as TReturn;
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

// ---------------------------------------------------------------------------
// Freighter direct helper (no @soroban-react dependency)
// ---------------------------------------------------------------------------

/**
 * Build a transport using Freighter's browser extension API directly,
 * without `@soroban-react/core`.
 *
 * @example
 * ```ts
 * import { createFreighterTransport } from "@trustlink/contract-bindings/soroban-react";
 *
 * const transport = await createFreighterTransport({
 *   contractId: "C...",
 *   networkPassphrase: "Test SDF Network ; September 2015",
 *   rpcUrl: "https://soroban-testnet.stellar.org",
 * });
 * ```
 */
export async function createFreighterTransport(opts: {
  contractId: string;
  networkPassphrase: string;
  rpcUrl: string;
}): Promise<ContractTransport> {
  const freighter = await import("@stellar/freighter-api");
  const isConnected = await freighter.isConnected();
  if (!isConnected) throw new Error("Freighter wallet is not installed or not accessible.");

  const { address } = await freighter.getAddress();

  const signTransaction: SorobanContextLike["signTransaction"] = async (xdr) => {
    const result = await freighter.signTransaction(xdr, {
      networkPassphrase: opts.networkPassphrase,
    });
    // Freighter ≥ 2.x returns { signedTxXdr, signerAddress }
    if (typeof result === "string") return result;
    if (result && typeof (result as Record<string, unknown>)["signedTxXdr"] === "string") {
      return (result as Record<string, unknown>)["signedTxXdr"] as string;
    }
    throw new Error("Unexpected Freighter signTransaction response shape.");
  };

  return createSorobanTransport({
    contractId: opts.contractId,
    rpcUrl: opts.rpcUrl,
    networkPassphrase: opts.networkPassphrase,
    context: {
      address,
      serverHorizon: opts.rpcUrl,
      activeNetwork: opts.networkPassphrase,
      signTransaction,
    },
  });
}
