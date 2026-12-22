use crate::types::{BoundedPayees, Escrow, ResolutionType};
use crate::{ContractError, BASIS_POINTS};
use soroban_sdk::{contracttype, Address, Env, Vec};

/// Computes `floor(amount * bps / 10_000)` without overflowing the
/// intermediate `amount * bps` product.
pub(crate) fn bps_floor_mul(amount: i128, bps: u32) -> Result<i128, ContractError> {
    if amount < 0 {
        return Err(ContractError::InvalidAmount);
    }
    if bps > BASIS_POINTS {
        return Err(ContractError::FeeExceedsMax);
    }

    let denom = i128::from(BASIS_POINTS);
    let part1 = amount
        .checked_div(denom)
        .ok_or(ContractError::FeeCalculationOverflow)?
        .checked_mul(i128::from(bps))
        .ok_or(ContractError::FeeCalculationOverflow)?;
    let part2 = (amount % denom)
        .checked_mul(i128::from(bps))
        .ok_or(ContractError::FeeCalculationOverflow)?
        .checked_div(denom)
        .ok_or(ContractError::FeeCalculationOverflow)?;
    part1
        .checked_add(part2)
        .ok_or(ContractError::FeeCalculationOverflow)
}

/// Floor of `amount * bps / BASIS_POINTS` (matches [`crate::internal::distribute_to_payees`]).
pub fn floored_payee_share(amount: i128, bps: u32) -> Result<i128, ContractError> {
    bps_floor_mul(amount, bps)
}

/// Settlement simulation for multi-payee escrows: mirrors on-chain distribution
/// but lists only payees that would receive a strictly positive transfer.
pub fn calculate_multi_payee_allocations(
    env: &Env,
    payees: &BoundedPayees,
    amount: i128,
) -> Result<Vec<TransferInstruction>, ContractError> {
    if amount < 0 {
        return Err(ContractError::InvalidAmount);
    }

    let mut remaining = amount;
    let mut transfers = Vec::new(env);

    for i in 1..payees.inner.len() {
        let payee = payees
            .inner
            .get(i)
            .ok_or(ContractError::PayeeIndexOutOfBounds)?;
        let payee_amount = floored_payee_share(amount, payee.bps)?;
        if payee_amount > 0 {
            transfers.push_back(TransferInstruction {
                recipient: payee.address.clone(),
                amount: payee_amount,
            });
        }
        remaining = remaining
            .checked_sub(payee_amount)
            .ok_or(ContractError::ArithmeticError)?;
    }

    let first_payee = payees
        .inner
        .get(0)
        .ok_or(ContractError::PayeeIndexOutOfBounds)?;
    if remaining > 0 {
        transfers.push_back(TransferInstruction {
            recipient: first_payee.address.clone(),
            amount: remaining,
        });
    }

    Ok(transfers)
}

/// Computes the protocol fee for `amount` at `fee_bps` basis points.
///
/// # Rounding policy: floor (round toward zero)
///
/// The fee is `floor(amount * fee_bps / 10_000)`. Integer division truncates,
/// so any sub-stroop remainder is dropped from the fee. Crucially, callers
/// derive the payout as `net = amount - fee` (see [`calculate_protocol_fee`]),
/// which means the truncated remainder is **not** lost — it stays in `net` and
/// is paid to the recipient (seller on release, buyer on refund). The `fee` is
/// accumulated for the configured fee collector rather than paid out
/// immediately. The invariant `net + fee == amount` therefore always holds
/// and no stroop is ever stranded.
///
/// Consequence of flooring: for amounts where `amount * fee_bps < 10_000` the
/// fee rounds down to `0` and is effectively waived. The `MIN_ESCROW_AMOUNT`
/// guard (`1_000_000` stroops) in `create_escrow` keeps escrows large enough that
/// a non-zero `fee_bps` always yields a meaningful, non-zero fee.
///
/// Floor is chosen deliberately over ceiling/round-half-up: it guarantees the
/// contract never owes more than it custodies and never over-collects fees at
/// the recipient's expense.
///
/// The computation is split (`amount / 10_000 * fee_bps` plus the remainder
/// term) to avoid overflowing `i128` for large amounts.
///
/// `fee_bps` beyond `BASIS_POINTS` (over 100%) is rejected with
/// `FeeExceedsMax`: without this bound the split-div trick that avoids i128
/// overflow can still yield a `fee` greater than `amount`, breaking the
/// fee-boundedness invariant every caller relies on.
pub fn calculate_fee(amount: i128, fee_bps: u32) -> Result<i128, ContractError> {
    bps_floor_mul(amount, fee_bps)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FeeBreakdown {
    pub protocol_fee: i128,
    pub platform_fee: i128,
    pub net_amount: i128,
}

pub(crate) fn compute_fee_breakdown(
    gross: i128,
    protocol_bps: u32,
    platform_bps: u32,
) -> Result<FeeBreakdown, ContractError> {
    let protocol_fee = calculate_fee(gross, protocol_bps)?;
    let platform_fee = calculate_fee(gross, platform_bps)?;
    let combined_bps = protocol_bps
        .checked_add(platform_bps)
        .ok_or(ContractError::FeeExceedsMax)?;
    if combined_bps > BASIS_POINTS {
        return Err(ContractError::FeeExceedsMax);
    }

    let net_amount = gross
        .checked_sub(protocol_fee)
        .and_then(|amount| amount.checked_sub(platform_fee))
        .ok_or(ContractError::AmountCalculationOverflow)?;
    let breakdown = FeeBreakdown {
        protocol_fee,
        platform_fee,
        net_amount,
    };
    let accounted = breakdown
        .protocol_fee
        .checked_add(breakdown.platform_fee)
        .and_then(|fees| fees.checked_add(breakdown.net_amount))
        .ok_or(ContractError::AmountCalculationOverflow)?;
    if accounted != gross {
        return Err(ContractError::AmountCalculationOverflow);
    }
    debug_assert_eq!(accounted, gross);
    Ok(breakdown)
}

/// Splits `net` between the payee and the buyer for a `Split(split_bps)`
/// resolution: `payee_net = net * split_bps / 10_000` (floored) and
/// `buyer_net = net - payee_net`, so `payee_net + buyer_net == net` always
/// holds and no stroop is stranded (the rounding remainder goes to the buyer).
///
/// Computed as `net / 10_000 * bps + (net % 10_000) * bps / 10_000`, which is
/// the exact floor of `net * bps / 10_000` without risking an overflow of the
/// intermediate product for very large `net`.
pub fn split_net(net: i128, split_bps: u32) -> Result<(i128, i128), ContractError> {
    if split_bps > BASIS_POINTS {
        return Err(ContractError::InvalidSplitBps);
    }
    if net < 0 {
        return Err(ContractError::InvalidAmount);
    }
    let payee_net =
        bps_floor_mul(net, split_bps).map_err(|_| ContractError::AmountCalculationOverflow)?;
    let buyer_net = net
        .checked_sub(payee_net)
        .ok_or(ContractError::AmountCalculationOverflow)?;
    Ok((payee_net, buyer_net))
}

pub fn calculate_protocol_fee(amount: i128, fee_bps: u32) -> Result<(i128, i128), ContractError> {
    let breakdown = compute_fee_breakdown(amount, fee_bps, 0)?;
    Ok((breakdown.protocol_fee, breakdown.net_amount))
}

/// Transfers `amount` from the contract to `recipient` after deducting the
/// protocol fee at `fee_bps` basis points, forwarding the fee to
/// `fee_collector`.
///
/// Returns `(fee, net)` where `fee + net == amount`.
pub(crate) fn transfer_with_protocol_fee(
    env: &Env,
    token_addr: &Address,
    recipient: &Address,
    fee_collector: &Address,
    amount: i128,
    fee_bps: u32,
) -> Result<(i128, i128), ContractError> {
    let (fee, net) = calculate_protocol_fee(amount, fee_bps)?;
    payout(env, token_addr, recipient, net);
    payout(env, token_addr, fee_collector, fee);
    Ok((fee, net))
}

/// Transfers one basket token entry to `recipient` after deducting the
/// protocol fee (`fee_bps`) and — only when a `treasury` is configured — the
/// platform fee (`platform_fee_bps`).
///
/// The recipient receives exactly `amount - protocol_fee - platform_fee`; the
/// protocol fee is accumulated for the fee collector to claim and the platform
/// fee is sent to `treasury`. This mirrors the fees charged on the escrow's
/// primary token so a large secondary basket balance cannot be used to evade
/// them (Issue #1219). Both fees are computed independently on the gross
/// `amount` (no compounding), and `payout` skips any fee that rounds to zero.
///
/// Returns `(net_amount, total_fee)`.
pub(crate) fn transfer_basket_with_fees(
    env: &Env,
    escrow_id: u64,
    token_addr: &Address,
    recipient: &Address,
    amount: i128,
    fee_bps: u32,
    platform_fee_bps: u32,
    fee_collector: Option<&Address>,
    treasury: Option<&Address>,
) -> Result<(i128, i128), ContractError> {
    let protocol_fee = calculate_fee(amount, fee_bps)?;
    if protocol_fee > 0 && fee_collector.is_none() {
        crate::storage::require_fee_collector(env)?;
    }
    let platform_fee = match treasury {
        Some(_) => calculate_fee(amount, platform_fee_bps)?,
        None => 0,
    };
    let net_amount = amount
        .checked_sub(protocol_fee)
        .ok_or(ContractError::AmountCalculationOverflow)?
        .checked_sub(platform_fee)
        .ok_or(ContractError::AmountCalculationOverflow)?;
    let total_fee = protocol_fee
        .checked_add(platform_fee)
        .ok_or(ContractError::AmountCalculationOverflow)?;

    payout(env, token_addr, recipient, fees.net_amount);
    crate::storage::add_accumulated_fee(env, token_addr, fees.protocol_fee)?;
    if let Some(treasury_addr) = treasury {
        payout_platform_fee(env, escrow_id, token_addr, treasury_addr, fees.platform_fee);
    }
    Ok((fees.net_amount, total_fee))
}

/// Transfers a platform fee to `treasury` and publishes the matching
/// `PlatformFeeCollected` telemetry event. A fee that rounds down to zero is
/// not disbursed and therefore produces no event.
pub(crate) fn payout_platform_fee(
    env: &Env,
    escrow_id: u64,
    token_addr: &Address,
    treasury: &Address,
    fee_amount: i128,
) {
    if fee_amount <= 0 {
        return;
    }
    payout(env, token_addr, treasury, fee_amount);
    crate::events::emit_platform_fee_collected(
        env,
        escrow_id,
        token_addr.clone(),
        treasury.clone(),
        fee_amount,
    );
}

/// Transfers `amount` of `token_addr` from this contract to `recipient`.
///
/// This is the single choke point every payout path shares — protocol and
/// arbitration fees, treasury platform fees, payee distributions, basket
/// tokens, refunds, and emergency drains — so the "only move funds when there
/// is actually something to move" rule lives in exactly one place. Non-positive
/// amounts (a fee that rounded down to zero, a zero-share basket entry, an
/// already-fully-deducted remainder) are skipped instead of issuing a
/// zero-value `transfer`, which keeps the emitted token events clean and saves
/// the cross-contract call.
///
/// A failing transfer panics, which reverts the whole invocation: there is no
/// partial-payout path, and callers are expected to have persisted their
/// `EscrowState` transition *before* calling this helper (see the CEI ordering
/// in `settle_escrow_to_payees`, `reclaim_expired`, and `finalize_dispute`).
pub(crate) fn payout(env: &Env, token_addr: &Address, recipient: &Address, amount: i128) {
    if amount <= 0 {
        return;
    }
    crate::internal::transfer_helper(
        env,
        token_addr,
        &env.current_contract_address(),
        recipient,
        amount,
    );
}

/// Like [`transfer_basket_with_fees`], but for a `Split(split_bps)` dispute
/// resolution: the gross `amount` is divided between `payee` (`split_bps`)
/// and `buyer` (the remainder) via [`split_net`], and the protocol and
/// platform fees — computed on the gross `amount` exactly as for a full
/// settlement — are deducted from the *payee* share first (issue #1416).
///
/// The buyer's split share is fee-free whenever the payee share can cover the
/// fees; only when `payee_gross < protocol_fee + platform_fee` does the
/// unavoidable shortfall spill onto the buyer share, which keeps
/// `payee_net + buyer_net + protocol_fee + platform_fee == amount` exact for
/// every input (a `Split(0)` resolution therefore degrades to a taxed refund
/// instead of reverting). `payout` skips any zero share, so strict tokens
/// that reject zero-value transfers are never called with one.
pub(crate) fn transfer_basket_split_with_fees(
    env: &Env,
    escrow_id: u64,
    token_addr: &Address,
    payee: &Address,
    buyer: &Address,
    amount: i128,
    split_bps: u32,
    fee_bps: u32,
    platform_fee_bps: u32,
    fee_collector: Option<&Address>,
    treasury: Option<&Address>,
) -> Result<(i128, i128), ContractError> {
    let protocol_fee = calculate_fee(amount, fee_bps)?;
    if protocol_fee > 0 && fee_collector.is_none() {
        crate::storage::require_fee_collector(env)?;
    }
    let platform_fee = match treasury {
        Some(_) => calculate_fee(amount, platform_fee_bps)?,
        None => 0,
    };
    let total_fee = protocol_fee
        .checked_add(platform_fee)
        .ok_or(ContractError::AmountCalculationOverflow)?;

    let (payee_gross, buyer_gross) = split_net(amount, split_bps)?;

    let payee_fee = total_fee.min(payee_gross);
    let buyer_fee = total_fee
        .checked_sub(payee_fee)
        .ok_or(ContractError::AmountCalculationOverflow)?;
    let payee_net = payee_gross
        .checked_sub(payee_fee)
        .ok_or(ContractError::AmountCalculationOverflow)?;
    let buyer_net = buyer_gross
        .checked_sub(buyer_fee)
        .ok_or(ContractError::AmountCalculationOverflow)?;

    let accounted = payee_net
        .checked_add(buyer_net)
        .and_then(|v| v.checked_add(total_fee))
        .ok_or(ContractError::AmountCalculationOverflow)?;
    if accounted != amount {
        return Err(ContractError::AmountCalculationOverflow);
    }

    payout(env, token_addr, payee, payee_net);
    payout(env, token_addr, buyer, buyer_net);
    crate::storage::add_accumulated_fee(env, token_addr, fees.protocol_fee)?;
    if let Some(treasury_addr) = treasury {
        payout_platform_fee(env, escrow_id, token_addr, treasury_addr, fees.platform_fee);
    }
    Ok((payee_net, buyer_net))
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransferInstruction {
    pub recipient: Address,
    pub amount: i128,
}

/// Shared calculation result for dispute settlement.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DisputeSettlementAllocation {
    pub protocol_fee: i128,
    pub platform_fee: i128,
    pub arbitration_fee: i128,
    pub resolver_fee: i128,
    pub payee_allocations: Vec<TransferInstruction>,
    pub buyer_amount: i128,
}

/// Calculates every primary-token amount in a dispute settlement.
///
/// Refund resolutions are fee-free. Platform fees apply only when a treasury
/// is configured, matching `finalize_dispute`.
pub fn calculate_dispute_settlement_allocations(
    env: &Env,
    escrow: &Escrow,
    resolution: &ResolutionType,
    arbitration_fee: i128,
    resolver_fee: i128,
    treasury_is_configured: bool,
) -> Result<DisputeSettlementAllocation, ContractError> {
    if escrow.amount < 0 || arbitration_fee < 0 || resolver_fee < 0 {
        return Err(ContractError::InvalidAmount);
    }

    let fee_basis = escrow
        .amount
        .checked_add(arbitration_fee)
        .ok_or(ContractError::AmountCalculationOverflow)?
        .checked_add(resolver_fee)
        .ok_or(ContractError::AmountCalculationOverflow)?;

    let is_refund = matches!(resolution, ResolutionType::Refund);
    let protocol_fee = if is_refund {
        0
    } else {
        calculate_fee(fee_basis, escrow.fee_bps)?
    };
    let platform_fee = if !is_refund && treasury_is_configured && escrow.platform_fee_bps > 0 {
        calculate_fee(fee_basis, escrow.platform_fee_bps)?
    } else {
        0
    };
    let total_fees = protocol_fee
        .checked_add(platform_fee)
        .ok_or(ContractError::AmountCalculationOverflow)?;

    if total_fees > escrow.amount {
        return Err(ContractError::InsufficientBalance);
    }

    let mut payee_allocations = Vec::new(env);
    let buyer_amount = match resolution {
        ResolutionType::Refund => escrow.amount,
        ResolutionType::Release => {
            let payout_amount = escrow
                .amount
                .checked_sub(total_fees)
                .ok_or(ContractError::InsufficientBalance)?;
            payee_allocations =
                calculate_multi_payee_allocations(env, &escrow.payees, payout_amount)?;
            0
        }
        ResolutionType::Split(split_bps) => {
            let (payee_gross, _) = split_net(escrow.amount, *split_bps)?;
            let payee_net = payee_gross.saturating_sub(total_fees).max(0);
            let buyer_net = escrow
                .amount
                .checked_sub(payee_net)
                .ok_or(ContractError::AmountCalculationOverflow)?
                .checked_sub(total_fees)
                .ok_or(ContractError::AmountCalculationOverflow)?;
            payee_allocations = calculate_multi_payee_allocations(env, &escrow.payees, payee_net)?;
            buyer_net
        }
    };

    Ok(DisputeSettlementAllocation {
        protocol_fee,
        platform_fee,
        arbitration_fee,
        resolver_fee,
        payee_allocations,
        buyer_amount,
    })
}

/// Computes the transfer allocations for a resolved dispute.
///
/// # Fee Basis Alignment (#1250)
///
/// `finalize_dispute` computes protocol fees on the **full funded principal**
/// (`escrow.amount + arbitration_fee + resolver_fee`), reconstructing it from
/// the already-reduced `escrow.amount`. This function mirrors that basis so
/// that simulation outputs match on-chain settlement exactly:
///
///   fee_basis = escrow.amount + arbitration_fee + resolver_fee
///   protocol_fee = fee_basis * escrow.fee_bps / 10_000
///   net = escrow.amount - platform_fee - protocol_fee
///   `fee_basis = escrow.amount + arbitration_fee + resolver_fee`
///   `protocol_fee = fee_basis * escrow.fee_bps / 10_000`
///   `net = escrow.amount - platform_fee - protocol_fee`
///
/// The invariant `net + protocol_fee + arbitration_fee + resolver_fee + platform_fee
/// == fee_basis` holds by construction.
pub fn calculate_dispute_allocations(
    env: &Env,
    escrow: &Escrow,
    resolution: &ResolutionType,
    arbitration_fee: i128,
    resolver_fee: i128,
    fee_collector: &Address,
) -> Result<Vec<TransferInstruction>, ContractError> {
    let allocation = calculate_dispute_settlement_allocations(
        env,
        escrow,
        resolution,
        arbitration_fee,
        resolver_fee,
        escrow.platform_fee_bps > 0,
    )?;
    let mut transfers = allocation.payee_allocations;

    if matches!(resolution, ResolutionType::Refund)
        || matches!(resolution, ResolutionType::Split(_))
    {
        let buyer = escrow
            .buyer
            .clone()
            .ok_or(ContractError::EscrowHasNoBuyer)?;
        if allocation.buyer_amount > 0 {
            transfers.push_back(TransferInstruction {
                recipient: buyer,
                amount: allocation.buyer_amount,
            });
        }
    }

    if allocation.protocol_fee > 0 {
        transfers.push_back(TransferInstruction {
            recipient: fee_collector.clone(),
            amount: allocation.protocol_fee,
        });
    }
    if allocation.platform_fee > 0 {
        transfers.push_back(TransferInstruction {
            recipient: fee_collector.clone(),
            amount: allocation.platform_fee,
        });
    }
    if allocation.arbitration_fee > 0 {
        transfers.push_back(TransferInstruction {
            recipient: fee_collector.clone(),
            amount: allocation.arbitration_fee,
        });
    }
    if allocation.resolver_fee > 0 {
        transfers.push_back(TransferInstruction {
            recipient: fee_collector.clone(),
            amount: allocation.resolver_fee,
        });
    }

    Ok(transfers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use soroban_sdk::{testutils::Address as _, Address, Env};

    #[test]
    fn fee_breakdown_conserves_gross_for_zero_and_odd_amounts() {
        assert_eq!(
            compute_fee_breakdown(101, 0, 0).unwrap(),
            FeeBreakdown {
                protocol_fee: 0,
                platform_fee: 0,
                net_amount: 101,
            }
        );
        assert_eq!(
            compute_fee_breakdown(101, 300, 150).unwrap(),
            FeeBreakdown {
                protocol_fee: 3,
                platform_fee: 1,
                net_amount: 97,
            }
        );
    }

    #[test]
    fn fee_breakdown_caps_combined_rates_at_one_hundred_percent() {
        assert_eq!(
            compute_fee_breakdown(101, 5_000, 5_000).unwrap(),
            FeeBreakdown {
                protocol_fee: 50,
                platform_fee: 50,
                net_amount: 1,
            }
        );
        assert_eq!(
            compute_fee_breakdown(101, 5_001, 5_000),
            Err(ContractError::FeeExceedsMax)
        );
        let maximum = compute_fee_breakdown(crate::MAX_ESCROW_AMOUNT, 5_000, 5_000).unwrap();
        assert_eq!(
            maximum.protocol_fee + maximum.platform_fee + maximum.net_amount,
            crate::MAX_ESCROW_AMOUNT
        );
    }

    #[test]
    fn calculate_dispute_allocations_returns_insufficient_balance_when_fees_exceed_amount() {
        let env = Env::default();
        let payee = Address::generate(&env);
        let buyer = Address::generate(&env);
        let resolver = Address::generate(&env);
        let token = Address::generate(&env);
        let fee_collector = Address::generate(&env);

        let mut payees = Vec::new(&env);
        payees.push_back(crate::types::Payee {
            address: payee,
            bps: BASIS_POINTS,
        });

        let escrow = Escrow {
            payees: crate::types::BoundedPayees { inner: payees },
            buyer: Some(buyer),
            resolvers: crate::types::ResolverSet::Single(resolver),
            token,
            amount: 100,
            fee_bps: 300,
            resolver_fee_bps: 0,
            platform_fee_bps: 0,
            arbitration_fee_bps: 0,
            shipping_window: 100,
            packed_timestamps: 0,
            shipped_at: 0,
            delivered_at: None,
            tracking_id: None,
            state: crate::types::EscrowState::PendingFinalization,
            notes: soroban_sdk::String::from_str(&env, ""),
            expires_at: None,
            grace_period: 0,
        };

        // fee_basis = 100 + 100_000 = 100_100; protocol_fee = 3_003 > escrow.amount (100)
        let res = calculate_dispute_allocations(
            &env,
            &escrow,
            &ResolutionType::Release,
            100_000,
            0,
            &fee_collector,
        );
        assert_eq!(res, Err(ContractError::InsufficientBalance));
    }

    fn dispute_test_escrow(env: &Env, amount: i128, fee_bps: u32, platform_fee_bps: u32) -> Escrow {
        let mut payees = Vec::new(env);
        payees.push_back(crate::types::Payee {
            address: Address::generate(env),
            bps: 6_000,
        });
        payees.push_back(crate::types::Payee {
            address: Address::generate(env),
            bps: 4_000,
        });
        Escrow {
            payees: crate::types::BoundedPayees { inner: payees },
            buyer: Some(Address::generate(env)),
            resolvers: crate::types::ResolverSet::Single(Address::generate(env)),
            token: Address::generate(env),
            amount,
            fee_bps,
            resolver_fee_bps: 0,
            platform_fee_bps,
            arbitration_fee_bps: 0,
            shipping_window: 100,
            packed_timestamps: 0,
            shipped_at: 0,
            delivered_at: None,
            tracking_id: None,
            state: crate::types::EscrowState::PendingFinalization,
            notes: soroban_sdk::String::from_str(env, ""),
            expires_at: None,
            grace_period: 0,
        }
    }

    #[test]
    fn dispute_allocations_decompose_release_and_split_multi_payees() {
        let env = Env::default();
        let escrow = dispute_test_escrow(&env, 1_000_000, 100, 100);
        let release = calculate_dispute_settlement_allocations(
            &env,
            &escrow,
            &ResolutionType::Release,
            50_000,
            10_000,
            true,
        )
        .unwrap();

        let protocol = calculate_fee(1_060_000, 100).unwrap();
        let platform = calculate_fee(1_060_000, 100).unwrap();
        let net = 1_000_000 - protocol - platform;
        assert_eq!(release.protocol_fee, protocol);
        assert_eq!(release.platform_fee, platform);
        assert_eq!(release.payee_allocations.len(), 2);
        assert_eq!(
            release
                .payee_allocations
                .iter()
                .map(|transfer| transfer.amount)
                .fold(0_i128, |sum, amount| sum + amount),
            net
        );

        let split = calculate_dispute_settlement_allocations(
            &env,
            &escrow,
            &ResolutionType::Split(3_000),
            50_000,
            10_000,
            true,
        )
        .unwrap();
        let payee_total = split
            .payee_allocations
            .iter()
            .map(|transfer| transfer.amount)
            .fold(0_i128, |sum, amount| sum + amount);
        let total_fees = split.protocol_fee + split.platform_fee;
        let expected_payee = 300_000_i128.saturating_sub(total_fees).max(0);
        assert_eq!(payee_total, expected_payee);
        assert!(split.buyer_amount >= 0);
    }

    #[test]
    fn dispute_refund_has_zero_settlement_fees() {
        let env = Env::default();
        let escrow = dispute_test_escrow(&env, 1_000_000, 300, 200);
        let allocation = calculate_dispute_settlement_allocations(
            &env,
            &escrow,
            &ResolutionType::Refund,
            50_000,
            10_000,
            true,
        )
        .unwrap();
        assert_eq!(allocation.protocol_fee, 0);
        assert_eq!(allocation.platform_fee, 0);
        assert_eq!(allocation.buyer_amount, 1_000_000);
        assert!(allocation.payee_allocations.is_empty());
    }

    #[test]
    fn extreme_multi_payee_split_sums_to_net_amount() {
        let env = Env::default();
        let amount = i128::MAX / 2;
        let mut payees = Vec::new(&env);
        payees.push_back(crate::types::Payee {
            address: Address::generate(&env),
            bps: 6_000,
        });
        payees.push_back(crate::types::Payee {
            address: Address::generate(&env),
            bps: 4_000,
        });

        let allocations =
            calculate_multi_payee_allocations(&env, &BoundedPayees { inner: payees }, amount)
                .unwrap();

        let sum = allocations
            .iter()
            .map(|transfer| transfer.amount)
            .fold(0_i128, |total, amount| total + amount);
        assert_eq!(sum, amount);
    }
}
