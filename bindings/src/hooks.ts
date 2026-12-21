/**
 * React hook wrappers for the TrustLink escrow contract.
 *
 * These hooks depend only on React ≥ 18 and the `EscrowClient` /
 * `ContractTransport` abstractions — they have zero wallet-library opinion.
 * Plug in any transport (Soroban React, Freighter direct, etc.).
 *
 * ## Transport sync (#1502)
 * Every hook creates/destroys its `EscrowClient` via `useMemo`, so a new
 * transport prop (account switch, network switch, disconnect) is reflected
 * immediately on the next render without a full page reload.
 *
 * ## Race-cancellation (#1502)
 * Every query hook tracks a monotonically incrementing `requestSeqRef`. Each
 * fetch captures the current sequence number and silently discards its result
 * if a newer fetch has already started, preventing out-of-order writes to state.
 *
 * @module hooks
 */

// NOTE: This file uses generic React types via JSDoc so the package does not
// force a peer-dep on @types/react. Users must install react + @types/react
// themselves. The hooks are written as plain functions that mirror the React
// hooks API; TypeScript will resolve the types from the consumer's node_modules.

import { useCallback, useEffect, useMemo, useReducer, useRef } from "react";
import type {
  DisputeData,
  EscrowData,
  ResolutionType,
  TokenEntry,
} from "./types.js";
import type { ContractTransport } from "./client.js";
import { EscrowClient } from "./client.js";
import { parseContractError } from "./errors.js";

// ---------------------------------------------------------------------------
// Shared async-state helpers
// ---------------------------------------------------------------------------

interface AsyncState<T> {
  data: T | null;
  loading: boolean;
  error: Error | null;
}

type AsyncAction<T> =
  | { type: "loading" }
  | { type: "success"; payload: T }
  | { type: "error"; payload: Error };

function asyncReducer<T>(state: AsyncState<T>, action: AsyncAction<T>): AsyncState<T> {
  switch (action.type) {
    case "loading":
      return { data: state.data, loading: true, error: null };
    case "success":
      return { data: action.payload, loading: false, error: null };
    case "error":
      return { data: null, loading: false, error: action.payload };
  }
}

const initial = <T>(): AsyncState<T> => ({ data: null, loading: false, error: null });

function normalizeError(err: unknown): Error {
  const contractErr = parseContractError(err);
  if (contractErr) return contractErr;
  if (err instanceof Error) return err;
  return new Error(String(err));
}

// ---------------------------------------------------------------------------
// useEscrow
// ---------------------------------------------------------------------------

/**
 * Fetch a single escrow by ID. Re-fetches whenever `escrowId` or `transport`
 * changes. Transport changes (account/network switch) always trigger a fresh
 * fetch against the new transport — stale data from the old transport is never
 * displayed.
 *
 * @example
 * ```tsx
 * const { data, loading, error, refetch } = useEscrow(transport, 42n);
 * if (loading) return <Spinner />;
 * if (error) return <p>{error.message}</p>;
 * return <p>State: {data?.state}</p>;
 * ```
 */
export function useEscrow(
  transport: ContractTransport | null,
  escrowId: bigint | null,
): AsyncState<EscrowData> & { refetch: () => void } {
  const [state, dispatch] = useReducer(asyncReducer<EscrowData>, undefined, initial);

  // Re-create client whenever transport changes (account/network switch).
  const client = useMemo(
    () => (transport ? new EscrowClient(transport) : null),
    [transport],
  );

  // Monotonic counter — incremented on every fetch; stale responses are dropped.
  const requestSeqRef = useRef(0);

  const fetch = useCallback(async () => {
    if (!client || escrowId === null) return;
    const seq = ++requestSeqRef.current;
    dispatch({ type: "loading" });
    try {
      const data = await client.get_escrow(escrowId);
      if (seq !== requestSeqRef.current) return; // superseded
      dispatch({ type: "success", payload: data });
    } catch (err) {
      if (seq !== requestSeqRef.current) return;
      dispatch({ type: "error", payload: normalizeError(err) });
    }
  }, [client, escrowId]);

  useEffect(() => {
    void fetch();
  }, [fetch]);

  return { ...state, refetch: fetch };
}

// ---------------------------------------------------------------------------
// useDispute
// ---------------------------------------------------------------------------

/**
 * Fetch the dispute record for an escrow. Returns `null` data when no
 * dispute has been raised yet. Re-fetches on `escrowId` or `transport` change.
 *
 * @example
 * ```tsx
 * const { data: dispute, loading } = useDispute(transport, escrowId);
 * ```
 */
export function useDispute(
  transport: ContractTransport | null,
  escrowId: bigint | null,
): AsyncState<DisputeData | null> & { refetch: () => void } {
  const [state, dispatch] = useReducer(asyncReducer<DisputeData | null>, undefined, initial);

  const client = useMemo(
    () => (transport ? new EscrowClient(transport) : null),
    [transport],
  );

  const requestSeqRef = useRef(0);

  const fetch = useCallback(async () => {
    if (!client || escrowId === null) return;
    const seq = ++requestSeqRef.current;
    dispatch({ type: "loading" });
    try {
      const data = await client.get_dispute(escrowId);
      if (seq !== requestSeqRef.current) return;
      dispatch({ type: "success", payload: data });
    } catch (err) {
      if (seq !== requestSeqRef.current) return;
      dispatch({ type: "error", payload: normalizeError(err) });
    }
  }, [client, escrowId]);

  useEffect(() => {
    void fetch();
  }, [fetch]);

  return { ...state, refetch: fetch };
}

// ---------------------------------------------------------------------------
// useBasketTokens
// ---------------------------------------------------------------------------

/**
 * Fetch the token/amount entries of a basket (multi-token) escrow. Resolves
 * to an empty array for a non-basket escrow. Re-fetches on `escrowId` or
 * `transport` change.
 *
 * @example
 * ```tsx
 * const { data: tokens, loading } = useBasketTokens(transport, escrowId);
 * ```
 */
export function useBasketTokens(
  transport: ContractTransport | null,
  escrowId: bigint | null,
): AsyncState<TokenEntry[]> & { refetch: () => void } {
  const [state, dispatch] = useReducer(asyncReducer<TokenEntry[]>, undefined, initial);

  const client = useMemo(
    () => (transport ? new EscrowClient(transport) : null),
    [transport],
  );

  const requestSeqRef = useRef(0);

  const fetch = useCallback(async () => {
    if (!client || escrowId === null) return;
    const seq = ++requestSeqRef.current;
    dispatch({ type: "loading" });
    try {
      const data = await client.get_basket_tokens(escrowId);
      if (seq !== requestSeqRef.current) return;
      dispatch({ type: "success", payload: data });
    } catch (err) {
      if (seq !== requestSeqRef.current) return;
      dispatch({ type: "error", payload: normalizeError(err) });
    }
  }, [client, escrowId]);

  useEffect(() => {
    void fetch();
  }, [fetch]);

  return { ...state, refetch: fetch };
}

// ---------------------------------------------------------------------------
// useResolverVotes — Phase 2 (#1503)
// ---------------------------------------------------------------------------

/**
 * Fetch the current resolver vote tally for a multi-resolver escrow dispute.
 * Returns an empty array when no votes have been cast.
 *
 * @example
 * ```tsx
 * const { data: votes, loading } = useResolverVotes(transport, escrowId);
 * ```
 */
export function useResolverVotes(
  transport: ContractTransport | null,
  escrowId: bigint | null,
): AsyncState<unknown[]> & { refetch: () => void } {
  const [state, dispatch] = useReducer(asyncReducer<unknown[]>, undefined, initial);

  const client = useMemo(
    () => (transport ? new EscrowClient(transport) : null),
    [transport],
  );

  const requestSeqRef = useRef(0);

  const fetch = useCallback(async () => {
    if (!client || escrowId === null) return;
    const seq = ++requestSeqRef.current;
    dispatch({ type: "loading" });
    try {
      const data = await client.get_resolver_votes(escrowId);
      if (seq !== requestSeqRef.current) return;
      dispatch({ type: "success", payload: data });
    } catch (err) {
      if (seq !== requestSeqRef.current) return;
      dispatch({ type: "error", payload: normalizeError(err) });
    }
  }, [client, escrowId]);

  useEffect(() => {
    void fetch();
  }, [fetch]);

  return { ...state, refetch: fetch };
}

// ---------------------------------------------------------------------------
// useMutation — internal generic mutation helper
// ---------------------------------------------------------------------------

interface MutationState {
  loading: boolean;
  error: Error | null;
  success: boolean;
}

type MutationAction =
  | { type: "loading" }
  | { type: "success" }
  | { type: "error"; payload: Error }
  | { type: "reset" };

function mutationReducer(state: MutationState, action: MutationAction): MutationState {
  switch (action.type) {
    case "loading":
      return { loading: true, error: null, success: false };
    case "success":
      return { loading: false, error: null, success: true };
    case "error":
      return { loading: false, error: action.payload, success: false };
    case "reset":
      return { loading: false, error: null, success: false };
  }
}

const initialMutation: MutationState = { loading: false, error: null, success: false };

// ---------------------------------------------------------------------------
// useFundEscrow
// ---------------------------------------------------------------------------

/**
 * Mutation hook for funding an escrow.
 *
 * @example
 * ```tsx
 * const { fund, loading, error, success } = useFundEscrow(transport);
 *
 * const handleFund = () => fund(42n, "G...BUYER_ADDRESS");
 * ```
 */
export function useFundEscrow(transport: ContractTransport | null): {
  fund: (escrowId: bigint, buyer: string) => Promise<void>;
  loading: boolean;
  error: Error | null;
  success: boolean;
  reset: () => void;
} {
  const [state, dispatch] = useReducer(mutationReducer, initialMutation);

  const client = useMemo(
    () => (transport ? new EscrowClient(transport) : null),
    [transport],
  );

  const fund = useCallback(
    async (escrowId: bigint, buyer: string) => {
      if (!client) return;
      dispatch({ type: "loading" });
      try {
        await client.fund_escrow(escrowId, buyer);
        dispatch({ type: "success" });
      } catch (err) {
        dispatch({ type: "error", payload: normalizeError(err) });
      }
    },
    [client],
  );

  const reset = useCallback(() => dispatch({ type: "reset" }), []);

  return { fund, loading: state.loading, error: state.error, success: state.success, reset };
}

// ---------------------------------------------------------------------------
// useConfirmDelivery
// ---------------------------------------------------------------------------

/**
 * Mutation hook for confirming delivery (buyer releases funds to seller).
 * Optionally waive the shipping window via the `waiveShippingWindow` parameter.
 *
 * @example
 * ```tsx
 * const { confirm, loading, error } = useConfirmDelivery(transport);
 *
 * const handleConfirm = () => confirm("G...BUYER", 42n);
 * // To waive the shipping window:
 * const handleConfirmWaive = () => confirm("G...BUYER", 42n, true);
 * ```
 */
export function useConfirmDelivery(transport: ContractTransport | null): {
  confirm: (caller: string, escrowId: bigint, waiveShippingWindow?: boolean) => Promise<void>;
  loading: boolean;
  error: Error | null;
  success: boolean;
  reset: () => void;
} {
  const [state, dispatch] = useReducer(mutationReducer, initialMutation);

  const client = useMemo(
    () => (transport ? new EscrowClient(transport) : null),
    [transport],
  );

  const confirm = useCallback(
    async (caller: string, escrowId: bigint, waiveShippingWindow = false) => {
      if (!client) return;
      dispatch({ type: "loading" });
      try {
        await client.confirm_delivery(caller, escrowId, waiveShippingWindow);
        dispatch({ type: "success" });
      } catch (err) {
        dispatch({ type: "error", payload: normalizeError(err) });
      }
    },
    [client],
  );

  const reset = useCallback(() => dispatch({ type: "reset" }), []);

  return { confirm, loading: state.loading, error: state.error, success: state.success, reset };
}

// ---------------------------------------------------------------------------
// useRaiseDispute
// ---------------------------------------------------------------------------

/**
 * Mutation hook for raising a dispute on a shipped/funded escrow.
 *
 * @example
 * ```tsx
 * const { raise, loading, error } = useRaiseDispute(transport);
 *
 * raise("G...BUYER", 42n, "not_received", "Item never arrived", evidenceHashBytes);
 * ```
 */
export function useRaiseDispute(transport: ContractTransport | null): {
  raise: (
    caller: string,
    escrowId: bigint,
    reason: string,
    description: string,
    evidenceHash: Uint8Array,
  ) => Promise<void>;
  loading: boolean;
  error: Error | null;
  success: boolean;
  reset: () => void;
} {
  const [state, dispatch] = useReducer(mutationReducer, initialMutation);

  const client = useMemo(
    () => (transport ? new EscrowClient(transport) : null),
    [transport],
  );

  const raise = useCallback(
    async (
      caller: string,
      escrowId: bigint,
      reason: string,
      description: string,
      evidenceHash: Uint8Array,
    ) => {
      if (!client) return;
      dispatch({ type: "loading" });
      try {
        await client.raise_dispute(caller, escrowId, reason, description, evidenceHash);
        dispatch({ type: "success" });
      } catch (err) {
        dispatch({ type: "error", payload: normalizeError(err) });
      }
    },
    [client],
  );

  const reset = useCallback(() => dispatch({ type: "reset" }), []);

  return { raise, loading: state.loading, error: state.error, success: state.success, reset };
}

// ---------------------------------------------------------------------------
// useFundBasketEscrow
// ---------------------------------------------------------------------------

/**
 * Mutation hook for funding a basket (multi-token) escrow. Pulls every
 * configured token from `buyer` in one call — use this instead of
 * `useFundEscrow` for escrows created with `create_basket_escrow`.
 *
 * @example
 * ```tsx
 * const { fund, loading, error, success } = useFundBasketEscrow(transport);
 *
 * const handleFund = () => fund(42n, "G...BUYER_ADDRESS");
 * ```
 */
export function useFundBasketEscrow(transport: ContractTransport | null): {
  fund: (escrowId: bigint, buyer: string) => Promise<void>;
  loading: boolean;
  error: Error | null;
  success: boolean;
  reset: () => void;
} {
  const [state, dispatch] = useReducer(mutationReducer, initialMutation);

  const client = useMemo(
    () => (transport ? new EscrowClient(transport) : null),
    [transport],
  );

  const fund = useCallback(
    async (escrowId: bigint, buyer: string) => {
      if (!client) return;
      dispatch({ type: "loading" });
      try {
        await client.fund_basket_escrow(escrowId, buyer);
        dispatch({ type: "success" });
      } catch (err) {
        dispatch({ type: "error", payload: normalizeError(err) });
      }
    },
    [client],
  );

  const reset = useCallback(() => dispatch({ type: "reset" }), []);

  return { fund, loading: state.loading, error: state.error, success: state.success, reset };
}

// ---------------------------------------------------------------------------
// useVote — Phase 2 multi-resolver voting (#1503)
// ---------------------------------------------------------------------------

/**
 * Mutation hook for casting a resolver vote in a multi-resolver dispute.
 * Automatically transitions to `PendingFinalization` when the threshold is met.
 *
 * @example
 * ```tsx
 * const { vote, loading, error } = useVote(transport);
 *
 * vote("G...RESOLVER", 42n, ResolutionType.Release);
 * ```
 */
export function useVote(transport: ContractTransport | null): {
  vote: (caller: string, escrowId: bigint, resolution: ResolutionType) => Promise<void>;
  loading: boolean;
  error: Error | null;
  success: boolean;
  reset: () => void;
} {
  const [state, dispatch] = useReducer(mutationReducer, initialMutation);

  const client = useMemo(
    () => (transport ? new EscrowClient(transport) : null),
    [transport],
  );

  const vote = useCallback(
    async (caller: string, escrowId: bigint, resolution: ResolutionType) => {
      if (!client) return;
      dispatch({ type: "loading" });
      try {
        await client.vote(caller, escrowId, resolution);
        dispatch({ type: "success" });
      } catch (err) {
        dispatch({ type: "error", payload: normalizeError(err) });
      }
    },
    [client],
  );

  const reset = useCallback(() => dispatch({ type: "reset" }), []);

  return { vote, loading: state.loading, error: state.error, success: state.success, reset };
}

// ---------------------------------------------------------------------------
// useFinalizeDispute — Phase 2 (#1503)
// ---------------------------------------------------------------------------

/**
 * Mutation hook for finalizing a dispute that is in the `PendingFinalization`
 * state and whose appeal window has elapsed.
 *
 * @example
 * ```tsx
 * const { finalize, loading, error } = useFinalizeDispute(transport);
 *
 * finalize("G...RESOLVER", 42n);
 * ```
 */
export function useFinalizeDispute(transport: ContractTransport | null): {
  finalize: (caller: string, escrowId: bigint) => Promise<void>;
  loading: boolean;
  error: Error | null;
  success: boolean;
  reset: () => void;
} {
  const [state, dispatch] = useReducer(mutationReducer, initialMutation);

  const client = useMemo(
    () => (transport ? new EscrowClient(transport) : null),
    [transport],
  );

  const finalize = useCallback(
    async (caller: string, escrowId: bigint) => {
      if (!client) return;
      dispatch({ type: "loading" });
      try {
        await client.finalize_dispute(caller, escrowId);
        dispatch({ type: "success" });
      } catch (err) {
        dispatch({ type: "error", payload: normalizeError(err) });
      }
    },
    [client],
  );

  const reset = useCallback(() => dispatch({ type: "reset" }), []);

  return { finalize, loading: state.loading, error: state.error, success: state.success, reset };
}

// ---------------------------------------------------------------------------
// useAppealDispute — Phase 2 (#1503)
// ---------------------------------------------------------------------------

/**
 * Mutation hook for appealing a dispute pending finalization. Clears the
 * current resolution, increments the appeal counter, and resets multi-resolver
 * votes so the dispute re-enters active review.
 *
 * @example
 * ```tsx
 * const { appeal, loading, error } = useAppealDispute(transport);
 *
 * appeal("G...BUYER", 42n);
 * ```
 */
export function useAppealDispute(transport: ContractTransport | null): {
  appeal: (caller: string, escrowId: bigint) => Promise<void>;
  loading: boolean;
  error: Error | null;
  success: boolean;
  reset: () => void;
} {
  const [state, dispatch] = useReducer(mutationReducer, initialMutation);

  const client = useMemo(
    () => (transport ? new EscrowClient(transport) : null),
    [transport],
  );

  const appeal = useCallback(
    async (caller: string, escrowId: bigint) => {
      if (!client) return;
      dispatch({ type: "loading" });
      try {
        await client.appeal_dispute(caller, escrowId);
        dispatch({ type: "success" });
      } catch (err) {
        dispatch({ type: "error", payload: normalizeError(err) });
      }
    },
    [client],
  );

  const reset = useCallback(() => dispatch({ type: "reset" }), []);

  return { appeal, loading: state.loading, error: state.error, success: state.success, reset };
}
