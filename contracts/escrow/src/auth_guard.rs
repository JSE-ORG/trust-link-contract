//! Declarative authorization guard helpers for state transition checks.
//!
//! This module consolidates role-based authorization patterns used across
//! the escrow lifecycle, enforcing consistent error semantics:
//! - `require_buyer` returns `NotAuthorizedBuyer` for buyer-only operations
//! - `require_seller` returns `NotAuthorizedSeller` for seller-only operations
//! - `require_resolver` returns `NotAuthorized` for resolver gating

use crate::types::Escrow as EscrowData;
use crate::ContractError;
use soroban_sdk::Address;

/// Authorizes `caller` as the escrow's buyer.
///
/// Returns `NotAuthorizedBuyer` if the escrow has no buyer or the caller
/// is not the buyer.
pub fn require_buyer(escrow: &EscrowData, caller: &Address) -> Result<(), ContractError> {
    let buyer = escrow
        .buyer
        .as_ref()
        .ok_or(ContractError::EscrowHasNoBuyer)?;
    if caller != buyer {
        return Err(ContractError::NotAuthorizedBuyer);
    }
    Ok(())
}

/// Authorizes `caller` as the escrow's primary payee (seller).
///
/// Returns `NotAuthorizedSeller` if no payees exist or the caller is not
/// the first (primary) payee.
pub fn require_seller(escrow: &EscrowData, caller: &Address) -> Result<(), ContractError> {
    let primary_payee = escrow
        .payees
        .get(0)
        .ok_or(ContractError::IndexOutOfBounds)?;
    if caller != &primary_payee.address {
        return Err(ContractError::NotAuthorizedSeller);
    }
    Ok(())
}

/// Authorizes `caller` as a resolver eligible to resolve *now*.
///
/// For `Fallback` resolvers, checks `now` against the `dispute_deadline`:
/// the primary is always authorized, but the backup is only authorized
/// from the deadline onward.
///
/// Returns `NotAuthorized` if the caller is not an authorized resolver.
pub fn require_resolver(
    escrow: &EscrowData,
    caller: &Address,
    now: u64,
) -> Result<(), ContractError> {
    if escrow
        .resolvers
        .can_resolve_now(caller, now)
    {
        Ok(())
    } else {
        Err(ContractError::NotAuthorized)
    }
}

/// Authorizes `caller` as a payee (any payee, not just primary).
///
/// Returns `NotAuthorized` if the caller is not in the payees list.
pub fn require_payee(escrow: &EscrowData, caller: &Address) -> Result<(), ContractError> {
    for payee in escrow.payees.inner.iter() {
        if caller == &payee.address {
            return Ok(());
        }
    }
    Err(ContractError::NotAuthorized)
}

/// Authorizes `caller` as the escrow's buyer or any payee.
///
/// Returns `NotAuthorized` if the caller is neither.
pub fn require_buyer_or_payee(
    escrow: &EscrowData,
    caller: &Address,
) -> Result<(), ContractError> {
    if let Ok(()) = require_buyer(escrow, caller) {
        return Ok(());
    }
    require_payee(escrow, caller)
}
