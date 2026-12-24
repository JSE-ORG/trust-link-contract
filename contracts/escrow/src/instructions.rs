//! Core escrow lifecycle instructions: creation, funding, delivery
//! confirmation, cancellation, refunds, and batch/multicall entry points.

use crate::events::emit_message_posted;
use crate::internal::*;
use crate::types::{BoundedPayees, Message};
use crate::*;
use soroban_sdk::{
    contractimpl, Address, Bytes, BytesN, Env, IntoVal, String, Symbol, TryFromVal, TryIntoVal,
    Val, Vec,
};

macro_rules! auth {
    ($caller:expr) => {
        $caller.require_auth();
    };
}

/// Validates a single basket amount against the configured min/max limits.
/// Mirrors the per-entry checks in `create_basket_escrow` so the multi and
/// fallback basket entry points enforce identical rules.
fn validate_basket_amount(
    amount: i128,
    min_amount: i128,
    max_amount: i128,
) -> Result<(), ContractError> {
    if amount <= 0 {
        return Err(ContractError::InvalidAmount);
    }
    if amount > max_amount {
        return Err(ContractError::AmountExceedsMaximum);
    }
    if amount < min_amount {
        return Err(ContractError::AmountBelowMinimum);
    }
    Ok(())
}

/// Validates and builds a complete basket, including its primary token.
/// Structural errors take precedence over all per-entry amount errors.
fn validate_and_build_basket(
    env: &Env,
    tokens: &Vec<Address>,
    amounts: &Vec<i128>,
) -> Result<Vec<TokenEntry>, ContractError> {
    if tokens.is_empty()
        || tokens.len() != amounts.len()
        || tokens.len() > read_max_basket_size(env)
        || tokens.len() > crate::MAX_BASKET_SIZE
    {
        return Err(ContractError::BasketTokenMismatch);
    }

    for i in 0..tokens.len() {
        let token = tokens.get(i).ok_or(ContractError::IndexOutOfBounds)?;
        for j in 0..i {
            if tokens.get(j).ok_or(ContractError::IndexOutOfBounds)? == token {
                return Err(ContractError::BasketTokenMismatch);
            }
        }
    }

    let config = read_global_config(env);
    for amount in amounts.iter() {
        validate_basket_amount(amount, config.min_amount, config.max_amount)?;
    }

    let mut entries = Vec::new(env);
    for i in 0..tokens.len() {
        let token = tokens.get(i).ok_or(ContractError::IndexOutOfBounds)?;
        let amount = amounts.get(i).ok_or(ContractError::IndexOutOfBounds)?;
        entries.push_back(TokenEntry { token, amount });
    }

    Ok(entries)
}

/// Builds the complete basket for the resolver-configurable constructors from
/// an explicit primary token and a list of additional tokens.
fn build_basket_entries(
    env: &Env,
    primary_token: &Address,
    primary_amount: i128,
    tokens: &Vec<Address>,
    amounts: &Vec<i128>,
) -> Result<Vec<TokenEntry>, ContractError> {
    if tokens.len() != amounts.len() {
        return Err(ContractError::BasketTokenMismatch);
    }
    let total_len = tokens
        .len()
        .checked_add(1)
        .ok_or(ContractError::BasketTokenMismatch)?;
    if total_len > read_max_basket_size(env) || total_len > crate::MAX_BASKET_SIZE {
        return Err(ContractError::BasketTokenMismatch);
    }

    let mut all_tokens = Vec::new(env);
    let mut all_amounts = Vec::new(env);
    all_tokens.push_back(primary_token.clone());
    all_amounts.push_back(primary_amount);
    for token in tokens.iter() {
        all_tokens.push_back(token);
    }
    for amount in amounts.iter() {
        all_amounts.push_back(amount);
    }
    validate_and_build_basket(env, &all_tokens, &all_amounts)
}

/// Rejects `resolver` when strict resolver mode is enabled and the address is
/// not on the approved list. A no-op when strict mode is disabled, so
/// contracts that never opted in pay only one config read per resolver.
fn ensure_resolver_approved(env: &Env, resolver: &Address) -> Result<(), ContractError> {
    if crate::storage::read_global_config(env).state_flags
        & crate::types::GLOBAL_CONFIG_FLAG_RESOLVER_STRICT
        == 0
    {
        return Ok(());
    }
    // Issue #1463: O(1) per-address membership key (legacy vector drained
    // lazily on first access).
    if crate::storage::is_resolver_approved(env, resolver) {
        Ok(())
    } else {
        Err(ContractError::UnauthorizedResolver)
    }
}

/// Single validation pipeline shared by `create_basket_escrow`,
/// `create_basket_escrow_multi` and `create_basket_escrow_fallback`, so every
/// basket constructor enforces the same rules as `create_escrow`:
///
/// * `fee_bps` / `resolver_fee_bps` individual caps and the cumulative
///   `MAX_TOTAL_FEE_BPS` cap (`validate_total_fee_bps`, `FeeExceedsMax`);
/// * `validate_shipping_window` (`InvalidShippingWindow`);
/// * `validate_grace_period` (`GracePeriodTooLong`);
/// * `expires_at` strictly in the future, with `expires_at + grace_period`
///   free of overflow (`InvalidExpiration` / `ArithmeticOverflow`);
/// * the `notes` length cap (`InputTooLong`);
/// * seller/buyer/resolver role separation and resolver-set shape, including
///   the `MAX_FALLBACK_DEADLINE_OFFSET` cap for fallback sets
///   (`ConflictingRoles`, `InvalidFallbackDeadline`, ...);
/// * `ensure_resolver_approved` for every resolver (strict mode,
///   `UnauthorizedResolver`);
/// * `is_token_allowed` for every basket token (`TokenNotAllowed`).
fn validate_basket_creation_params(
    env: &Env,
    seller: &Address,
    buyer: Option<&Address>,
    resolvers: &ResolverSet,
    entries: &Vec<TokenEntry>,
    fee_bps: u32,
    resolver_fee_bps: u32,
    shipping_window: u64,
    notes: &String,
    expires_at: Option<u64>,
    grace_period: u64,
) -> Result<(), ContractError> {
    validate_escrow_fee_bps(fee_bps)?;
    validate_resolver_fee_bps(resolver_fee_bps)?;
    let global_config = read_global_config(env);
    validate_total_fee_bps(
        fee_bps,
        global_config.platform_fee_bps,
        global_config.arbitration_fee_bps,
        resolver_fee_bps,
    )?;
    validate_shipping_window(shipping_window)?;
    validate_grace_period(grace_period)?;

    if let Some(expiry) = expires_at {
        if expiry <= env.ledger().timestamp() {
            return Err(ContractError::InvalidExpiration);
        }
        expiry
            .checked_add(grace_period)
            .ok_or(ContractError::ArithmeticOverflow)?;
    }

    if notes.len() > MAX_NOTES_LEN {
        return Err(ContractError::InputTooLong);
    }

    if let Some(b) = buyer {
        if b == seller {
            return Err(ContractError::ConflictingRoles);
        }
    }

    match resolvers {
        ResolverSet::Single(resolver) => ensure_resolver_approved(env, resolver)?,
        ResolverSet::Multi(m) => {
            for resolver in m.resolvers.iter() {
                ensure_resolver_approved(env, &resolver)?;
            }
        }
        ResolverSet::Fallback(f) => {
            ensure_resolver_approved(env, &f.primary)?;
            ensure_resolver_approved(env, &f.backup)?;
        }
    }
    let mut payees = Vec::new(env);
    payees.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    validate_resolvers(resolvers, &BoundedPayees { inner: payees }, buyer)?;

    for entry in entries.iter() {
        is_token_allowed(env, &entry.token)?;
    }
    Ok(())
}

/// Validates and persists a basket escrow with an arbitrary [`ResolverSet`].
/// Shared by all three basket constructors; `seller` must already be
/// authenticated and the basket entries built by the caller. Persists
/// `expires_at`/`grace_period` on the escrow and writes `PendingExpiry`
/// exactly once, and indexes the escrow under the seller exactly once.
#[allow(clippy::too_many_arguments)]
fn create_basket_escrow_core(
    env: &Env,
    seller: Address,
    buyer: Option<Address>,
    resolvers: ResolverSet,
    entries: Vec<TokenEntry>,
    fee_bps: u32,
    resolver_fee_bps: u32,
    shipping_window: u64,
    notes: Option<String>,
    expires_at: Option<u64>,
    grace_period: u64,
) -> Result<u64, ContractError> {
    let notes = notes.unwrap_or_else(|| String::from_str(env, ""));
    let effective_fee_bps =
        fee_bps.saturating_sub(storage::merchant_fee_discount_bps(env, &seller));
    validate_basket_creation_params(
        env,
        &seller,
        buyer.as_ref(),
        &resolvers,
        &entries,
        effective_fee_bps,
        resolver_fee_bps,
        shipping_window,
        &notes,
        expires_at,
        grace_period,
    )?;

    let basket = BoundedBasket::try_new(entries)?;
    let primary = basket.get(0).ok_or(ContractError::BasketTokenMismatch)?;
    let token_count = basket.len();

    let escrow_id = crate::next_escrow_id(env)?;

    let mut payees = Vec::new(env);
    payees.push_back(Payee {
        address: seller.clone(),
        bps: 10_000,
    });
    let escrow = EscrowData {
        payees: BoundedPayees { inner: payees },
        buyer,
        resolvers,
        token: primary.token.clone(),
        amount: primary.amount,
        fee_bps: effective_fee_bps,
        resolver_fee_bps,
        platform_fee_bps: 0,
        arbitration_fee_bps: 0,
        shipping_window,
        packed_timestamps: 0,
        state: EscrowState::Pending,
        shipped_at: 0,
        delivered_at: None,
        tracking_id: None,
        notes,
        expires_at,
        grace_period,
    };

    let transition_index =
        save_escrow(env, escrow_id, &escrow, None).ok_or(ContractError::InvalidStateTransition)?;
    if let Some(expiry) = expires_at {
        save_pending_expiry(env, escrow_id, expiry, grace_period);
    }
    save_basket_tokens(env, escrow_id, &basket)?;

    storage::append_vendor_escrow_index(env, &seller, escrow_id);
    increment_sharded_counter(env, COUNTER_KIND_CREATED, escrow_id)?;
    emit_basket_escrow_created(env, escrow_id, transition_index, seller, token_count);

    Ok(escrow_id)
}

fn reject_delivery_proposal_impl(
    env: &Env,
    caller: Address,
    escrow_id: u64,
    raise_dispute: bool,
    reason: Option<Symbol>,
    evidence_hash: Option<BytesN<32>>,
) -> Result<(), ContractError> {
    auth!(caller);
    let mut escrow = load_escrow(env, escrow_id)?;

    let buyer = escrow
        .buyer
        .clone()
        .ok_or(ContractError::EscrowHasNoBuyer)?;
    if caller != buyer {
        return Err(ContractError::NotAuthorizedBuyer);
    }

    let key = DataKey::DeliveryProposal(escrow_id);
    if !env.storage().persistent().has(&key) {
        return Err(ContractError::DeliveryNotProposed);
    }

    if raise_dispute {
        ensure_action_not_paused(env, Symbol::new(env, "raise_dispute"))?;
        if escrow.state != EscrowState::Funded && escrow.state != EscrowState::Shipped {
            return Err(terminal_state_error(
                &escrow.state,
                ContractError::InvalidState,
            ));
        }
        if env.ledger().timestamp() >= (escrow.packed_timestamps & 0xFFFF_FFFF) {
            return Err(ContractError::DisputeWindowStillOpen);
        }

        let reason = reason.ok_or(ContractError::InvalidDisputeReason)?;
        if !crate::DISPUTE_REASONS
            .iter()
            .any(|allowed| Symbol::new(env, allowed) == reason)
        {
            return Err(ContractError::InvalidDisputeReason);
        }

        let evidence_hash = evidence_hash.ok_or(ContractError::InvalidEvidenceHash)?;
        if evidence_hash.to_array() == [0u8; 32] {
            return Err(ContractError::InvalidEvidenceHash);
        }

        let prev_state = escrow.state.clone();
        escrow.state = EscrowState::Disputed;
        let description = Bytes::new(env);
        let dispute_data = DisputeData {
            escrow_id,
            reason: reason.clone(),
            description: description.clone(),
            evidence_hash: evidence_hash.clone(),
            status: DisputeStatus::Active,
            disputed_at: env.ledger().timestamp(),
            tracking_id: escrow.tracking_id.clone(),
            resolution: 0,
            resolved_by: None,
            appeal_count: 0,
            resolved_at: 0,
            arbitration_fee: 0,
            resolver_fee: 0,
            fees_charged: false,
            compensated_resolvers: Vec::new(env),
            resolution_reason: None,
            resolution_memo: Bytes::new(env),
        };

        let transition_index = save_escrow(env, escrow_id, &escrow, Some(&prev_state))
            .ok_or(ContractError::InvalidStateTransition)?;
        save_dispute(env, escrow_id, &dispute_data);
        clear_delivery_proposal(env, escrow_id);
        increment_sharded_counter(env, COUNTER_KIND_DISPUTED, escrow_id)?;
        emit_dispute_raised(
            env,
            escrow_id,
            transition_index,
            buyer,
            reason,
            description,
            evidence_hash,
            prev_state,
            EscrowState::Disputed,
        );
    } else {
        env.storage().persistent().remove(&key);
        emit_delivery_proposal_cancelled(env, escrow_id);
    }

    Ok(())
}

fn fund_escrow_internal(
    env: &Env,
    escrow_id: u64,
    buyer: &Address,
    require_basket: bool,
) -> Result<(), ContractError> {
    auth!(buyer);
    ensure_action_not_paused(env, Symbol::new(env, "FUND"))?;
    let mut escrow = load_escrow(env, escrow_id)?;
    if escrow.state != EscrowState::Pending {
        return Err(terminal_state_error(
            &escrow.state,
            ContractError::InvalidState,
        ));
    }

    crate::internal::ensure_escrow_funding_not_expired(env, escrow_id, &escrow)?;
    for i in 0..escrow.payees.inner.len() {
        let payee = escrow
            .payees
            .inner
            .get(i)
            .ok_or(ContractError::IndexOutOfBounds)?;
        if buyer == &payee.address {
            return Err(ContractError::ConflictingRoles);
        }
    }
    if escrow.resolvers.contains(buyer) {
        return Err(ContractError::ConflictingRoles);
    }
    if escrow
        .buyer
        .as_ref()
        .is_some_and(|expected_buyer| expected_buyer != buyer)
    {
        return Err(ContractError::NotAuthorizedBuyer);
    }

    let now = env.ledger().timestamp();
    let dispute_deadline = now
        .checked_add(DISPUTE_WINDOW)
        .ok_or(ContractError::ArithmeticOverflow)?;
    let basket_tokens = load_basket_tokens(env, escrow_id)?;
    if require_basket && basket_tokens.is_empty() {
        return Err(ContractError::BasketTokenMismatch);
    }

    let mut funding_tokens = Vec::new(env);
    funding_tokens.push_back(TokenEntry {
        token: escrow.token.clone(),
        amount: escrow.amount,
    });
    for i in 0..basket_tokens.len() {
        let entry = basket_tokens
            .get(i)
            .ok_or(ContractError::BasketIndexOutOfBounds)?;
        if is_transferable_basket_entry(&entry, &escrow.token) {
            funding_tokens.push_back(entry);
        }
    }

    let contract_address = env.current_contract_address();
    let mut starting_balances = Vec::new(env);
    for entry in funding_tokens.iter() {
        is_token_allowed(env, &entry.token)?;
        starting_balances.push_back(
            soroban_sdk::token::Client::new(env, &entry.token).balance(&contract_address),
        );
    }

    let prev_state = escrow.state.clone();
    escrow.buyer = Some(buyer.clone());
    escrow.state = EscrowState::Funded;
    let fee_config = crate::storage::read_global_config(env);
    escrow.platform_fee_bps = fee_config.platform_fee_bps;
    escrow.arbitration_fee_bps = fee_config.arbitration_fee_bps;
    escrow.packed_timestamps = EscrowData::pack_timestamps(now, dispute_deadline)?;
    crate::storage::append_buyer_escrow_index(env, buyer, escrow_id);
    let transition_index = save_escrow(env, escrow_id, &escrow, Some(&prev_state))
        .ok_or(ContractError::InvalidStateTransition)?;
    env.storage()
        .persistent()
        .remove(&DataKey::PendingExpiry(escrow_id));
    emit_pending_expiry_cleared(env, escrow_id);

    for entry in funding_tokens.iter() {
        transfer_helper(env, &entry.token, buyer, &contract_address, entry.amount);
    }
    for i in 0..funding_tokens.len() {
        let entry = funding_tokens
            .get(i)
            .ok_or(ContractError::IndexOutOfBounds)?;
        let starting = starting_balances
            .get(i)
            .ok_or(ContractError::IndexOutOfBounds)?;
        let expected = starting
            .checked_add(entry.amount)
            .ok_or(ContractError::ArithmeticOverflow)?;
        let current = soroban_sdk::token::Client::new(env, &entry.token).balance(&contract_address);
        if current < expected {
            return Err(ContractError::InsufficientBalance);
        }
    }

    let basket_event_data = if require_basket || basket_tokens.len() > 1 {
        let mut tuples = Vec::new(env);
        for entry in basket_tokens.inner.iter() {
            tuples.push_back((entry.token.clone(), entry.amount));
        }
        Some(tuples)
    } else {
        None
    };
    emit_escrow_funded(
        env,
        escrow_id,
        transition_index,
        buyer.clone(),
        escrow.amount,
        EscrowState::Pending,
        EscrowState::Funded,
        basket_event_data,
    );
    Ok(())
}

struct ReclaimPlan {
    escrow: EscrowData,
    buyer: Address,
    previous_state: EscrowState,
    refunded_amount: i128,
}

fn prepare_reclaim_expired(env: &Env, escrow_id: u64) -> Result<ReclaimPlan, ContractError> {
    let escrow = load_escrow(env, escrow_id)?;
    if escrow.state != EscrowState::Funded && escrow.state != EscrowState::Pending {
        return Err(terminal_state_error(
            &escrow.state,
            ContractError::InvalidState,
        ));
    }

    let expires_at = escrow.expires_at.ok_or(ContractError::InvalidState)?;
    let now = env.ledger().timestamp();
    if escrow.state == EscrowState::Funded {
        let effective_deadline = expires_at
            .checked_add(escrow.grace_period)
            .ok_or(ContractError::ArithmeticOverflow)?;
        if now < effective_deadline {
            return Err(ContractError::GracePeriodNotElapsed);
        }
    } else if now < expires_at {
        return Err(ContractError::InvalidState);
    }

    let buyer = escrow
        .buyer
        .clone()
        .ok_or(ContractError::EscrowHasNoBuyer)?;
    auth!(buyer);
    let previous_state = escrow.state.clone();
    let refunded_amount = if previous_state == EscrowState::Funded {
        escrow.amount
    } else {
        0
    };

    Ok(ReclaimPlan {
        escrow,
        buyer,
        previous_state,
        refunded_amount,
    })
}

fn execute_reclaim_expired(
    env: &Env,
    escrow_id: u64,
    plan: ReclaimPlan,
) -> Result<(), ContractError> {
    let ReclaimPlan {
        mut escrow,
        buyer,
        previous_state,
        refunded_amount,
    } = plan;

    // Persist Expired before token transfers so re-entry cannot refund twice.
    escrow.state = EscrowState::Expired;
    let transition_index = save_escrow(env, escrow_id, &escrow, Some(&previous_state))
        .ok_or(ContractError::InvalidStateTransition)?;
    env.storage()
        .persistent()
        .remove(&DataKey::PendingExpiry(escrow_id));
    emit_pending_expiry_cleared(env, escrow_id);
    clear_delivery_proposal(env, escrow_id);

    if previous_state == EscrowState::Funded {
        payout(env, &escrow.token, &buyer, escrow.amount);
        payout_basket_tokens(env, escrow_id, &buyer, None)?;
    }

    emit_escrow_expired(
        env,
        escrow_id,
        transition_index,
        buyer,
        refunded_amount,
        previous_state,
        EscrowState::Expired,
    );
    Ok(())
}

#[contractimpl]
impl Escrow {
    /// Modern 9-argument production interface accepting either Address or Payee array variants.
    pub fn create_escrow(
        env: Env,
        seller_or_payees: Val,
        buyer: Option<Address>,
        resolver: Address,
        token: Address,
        amount: i128,
        fee_bps: u32,
        resolver_fee_bps: u32,
        shipping_window: u64,
        notes: Option<String>,
    ) -> Result<u64, ContractError> {
        let payees = if let Ok(payees_vec) = Vec::<Payee>::try_from_val(&env, &seller_or_payees) {
            BoundedPayees { inner: payees_vec }
        } else if let Ok(seller_address) = Address::try_from_val(&env, &seller_or_payees) {
            let mut p_vec = Vec::new(&env);
            p_vec.push_back(Payee {
                address: seller_address,
                bps: 10_000,
            });
            BoundedPayees { inner: p_vec }
        } else {
            return Err(ContractError::InvalidAddress);
        };
        auth!(
            payees
                .inner
                .get(0)
                .ok_or(ContractError::IndexOutOfBounds)?
                .address
        );

        ensure_action_not_paused(&env, Symbol::new(&env, "create_escrow"))?;

        create_escrow_internal(
            &env,
            payees,
            buyer,
            resolver,
            token,
            amount,
            fee_bps,
            resolver_fee_bps,
            shipping_window,
            notes.unwrap_or_else(|| String::from_str(&env, "")),
            None,
            0,
        )
    }

    /// Explicit 8-argument method signature mapping for historical tests.
    pub fn create_escrow_8(
        env: Env,
        seller_or_payees: Val,
        buyer: Option<Address>,
        resolver: Address,
        token: Address,
        amount: i128,
        fee_bps: u32,
        shipping_window: u64,
    ) -> Result<u64, ContractError> {
        Self::create_escrow(
            env,
            seller_or_payees,
            buyer,
            resolver,
            token,
            amount,
            fee_bps,
            0_u32, // Default resolver fee
            shipping_window,
            None,
        )
    }

    /// Explicit 7-argument method signature mapping for historical tests.
    pub fn create_escrow_7(
        env: Env,
        seller_or_payees: Val,
        buyer: Option<Address>,
        resolver: Address,
        token: Address,
        amount: i128,
        fee_bps: u32,
    ) -> Result<u64, ContractError> {
        Self::create_escrow(
            env,
            seller_or_payees,
            buyer,
            resolver,
            token,
            amount,
            fee_bps,
            0_u32,                          // Default resolver fee
            crate::DEFAULT_SHIPPING_WINDOW, // Default shipping window fallback
            None,
        )
    }

    /// Creates an escrow with an optional expiration time.
    ///
    /// If `expires_at` is provided, the escrow must be funded via `fund_escrow`
    /// before `expires_at + grace_period` (ledger time) or `fund_escrow` will
    /// reject it with `EscrowExpired`. `grace_period` is ignored when
    /// `expires_at` is `None`.
    #[allow(clippy::too_many_arguments)]
    pub fn create_escrow_with_expiration(
        env: Env,
        seller: Address,
        buyer: Option<Address>,
        resolver: Address,
        token: Address,
        amount: i128,
        fee_bps: u32,
        shipping_window: u64,
        expires_at: Option<u64>,
        grace_period: u64,
    ) -> Result<u64, ContractError> {
        auth!(seller);

        if let Some(exp_time) = expires_at {
            if exp_time <= env.ledger().timestamp() {
                return Err(ContractError::InvalidExpiration);
            }
            exp_time
                .checked_add(grace_period)
                .ok_or(ContractError::ArithmeticOverflow)?;
        }

        if grace_period > crate::MAX_GRACE_PERIOD {
            return Err(ContractError::GracePeriodTooLong);
        }

        let mut payees = Vec::new(&env);
        payees.push_back(Payee {
            address: seller,
            bps: 10_000,
        });
        let escrow_id = create_escrow_internal(
            &env,
            BoundedPayees { inner: payees },
            buyer,
            resolver,
            token,
            amount,
            fee_bps,
            0,
            shipping_window,
            String::from_str(&env, ""),
            expires_at,
            grace_period,
        )?;

        if let Some(exp_data) = expires_at {
            save_pending_expiry(&env, escrow_id, exp_data, grace_period);
        }

        Ok(escrow_id)
    }

    /// Buyer reclaims the escrowed funds once `expires_at` has been reached.
    /// Transitions the escrow to Expired.
    ///
    /// Only `Pending` and `Funded` escrows are reclaimable; `Shipped`,
    /// `Disputed`, and every other state are rejected. A `Funded` escrow is
    /// reclaimable only at or after `expires_at + grace_period`; earlier calls
    /// return `GracePeriodNotElapsed`. A `Pending` escrow was never funded, so
    /// it is moved to Expired without any token transfer.
    pub fn reclaim_expired(env: Env, escrow_id: u64) -> Result<(), ContractError> {
        ensure_action_not_paused(&env, Symbol::new(&env, "RECLAIM"))?;
        let plan = prepare_reclaim_expired(&env, escrow_id)?;
        execute_reclaim_expired(&env, escrow_id, plan)
    }

    /// Reclaims each eligible escrow independently, returning the IDs whose
    /// refunds succeeded. Invalid, unexpired, or already-settled escrows are
    /// skipped before settlement begins.
    /// The batch is capped at `MAX_MULTICALL_BATCH_SIZE`. Each successful
    /// reclaim still requires authorization from that escrow's buyer.
    pub fn batch_reclaim_expired(
        env: Env,
        escrow_ids: Vec<u64>,
    ) -> Result<Vec<u64>, ContractError> {
        ensure_action_not_paused(&env, Symbol::new(&env, "RECLAIM"))?;
        if escrow_ids.len() > crate::MAX_MULTICALL_BATCH_SIZE {
            return Err(ContractError::MulticallBatchTooLarge);
        }

        let mut reclaimed = Vec::new(&env);
        for escrow_id in escrow_ids {
            let Ok(plan) = prepare_reclaim_expired(&env, escrow_id) else {
                continue;
            };
            execute_reclaim_expired(&env, escrow_id, plan)?;
            reclaimed.push_back(escrow_id);
        }
        Ok(reclaimed)
    }

    /// Cancels a `Pending` escrow that was never funded within
    /// `PENDING_EXPIRY_WINDOW` of its creation. For an escrow with an explicit
    /// expiry, cancellation is allowed at or after `expires_at`; otherwise
    /// the default pending timeout applies. Callable by anyone.
    pub fn auto_cancel_pending(env: Env, escrow_id: u64) -> Result<(), ContractError> {
        ensure_action_not_paused(&env, Symbol::new(&env, "auto_cancel_pending"))?;
        let mut escrow = load_escrow(&env, escrow_id)?;

        if escrow.state != EscrowState::Pending {
            return Err(terminal_state_error(
                &escrow.state,
                ContractError::InvalidState,
            ));
        }

        let now = env.ledger().timestamp();
        if let Some(expires_at) = escrow.expires_at {
            if now < expires_at {
                return Err(ContractError::InvalidState);
            }
        } else {
            let created_at = escrow_created_at(&env, escrow_id);
            let deadline = pending_expiry_deadline(created_at)?;
            if now <= deadline {
                return Err(ContractError::ShippingWindowNotElapsed);
            }
        }

        let prev_state = escrow.state.clone();
        escrow.state = EscrowState::Canceled;
        let transition_index = save_escrow(&env, escrow_id, &escrow, Some(&prev_state))
            .ok_or(ContractError::InvalidStateTransition)?;
        // The schedule only governs a Pending escrow; drop it rather than
        // leave an orphaned entry accruing rent.
        env.storage()
            .persistent()
            .remove(&DataKey::PendingExpiry(escrow_id));
        emit_pending_expiry_cleared(&env, escrow_id);

        emit_escrow_auto_canceled(&env, escrow_id, transition_index);
        Ok(())
    }

    /// Buyer funds a pending escrow. Transitions Pending → Funded.
    ///
    /// Funds both single-token escrows (`create_escrow`) and basket escrows
    /// (`create_basket_escrow*`): every stored basket entry — primary token
    /// included — is transferred from the buyer. For the explicit basket-only
    /// entry point see [`Self::fund_basket_escrow`].
    pub fn fund_escrow(env: Env, escrow_id: u64, buyer: Address) -> Result<(), ContractError> {
        ensure_action_not_paused(&env, Symbol::new(&env, "FUND"))?;
        let mut escrow = load_escrow(&env, escrow_id)?;

        if escrow.state != EscrowState::Pending {
            return Err(terminal_state_error(
                &escrow.state,
                ContractError::InvalidState,
            ));
        }
        auth!(buyer);

        let now = env.ledger().timestamp();

        // Fail fast if the dispute deadline is unrepresentable: funding must
        // record `funded_at + DISPUTE_WINDOW`, so an overflow here is fatal
        // regardless of expiry state (see
        // test_dispute_deadline_overflow).
        now.checked_add(DISPUTE_WINDOW)
            .ok_or(ContractError::ArithmeticOverflow)?;

        crate::internal::ensure_funding_not_expired(&env, escrow_id)?;

        // Security: buyer must differ from seller and resolver.
        for i in 0..escrow.payees.inner.len() {
            let payee = escrow
                .payees
                .inner
                .get(i)
                .ok_or(ContractError::IndexOutOfBounds)?;
            if buyer == payee.address {
                return Err(ContractError::ConflictingRoles);
            }
        }
        if escrow.resolvers.contains(&buyer) {
            return Err(ContractError::ConflictingRoles);
        }
        if let Some(ref expected_buyer) = escrow.buyer {
            if &buyer != expected_buyer {
                return Err(ContractError::NotAuthorizedBuyer);
            }
        }

        // Load additional basket tokens before committing the state transition.
        // `is_transferable_basket_entry` is the same predicate
        // `payout_basket_tokens` uses to skip the primary token, so the funding
        // and payout legs can never drift apart (Issue #1053).
        let basket_tokens = load_basket_tokens(&env, escrow_id);

        // ── EFFECTS (state mutations) — must precede all external calls (CEI) ──
        let prev_state = escrow.state.clone();
        escrow.buyer = Some(buyer.clone());
        escrow.state = EscrowState::Funded;
        let fee_config = crate::storage::read_global_config(&env);
        escrow.platform_fee_bps = fee_config.platform_fee_bps;
        escrow.arbitration_fee_bps = fee_config.arbitration_fee_bps;
        let dispute_deadline = now
            .checked_add(DISPUTE_WINDOW)
            .ok_or(ContractError::ArithmeticOverflow)?;
        // Pack: high 32 bits = funded_at, low 32 bits = dispute_deadline
        escrow.packed_timestamps = (now << 32) | (dispute_deadline & 0xFFFF_FFFF);

        // Index the buyer for lookup (paged, bounded per storage entry).
        storage::append_buyer_escrow_index(&env, &buyer, escrow_id);

        save_escrow(&env, escrow_id, &escrow, Some(&prev_state));

        // Issue #811: Clear PendingExpiry now that escrow is funded. This key was set at
        // creation to auto-cancel unfunded escrows after PENDING_EXPIRY_WINDOW (7 days).
        // Once Funded, the escrow can no longer expire from Pending timeout, so remove
        // the key. Otherwise, ensure_not_expired will incorrectly reject subsequent
        // operations (mark_shipped, cancel_escrow, mutual_cancel) if now >= expires_at,
        // even though the escrow is no longer in Pending state.
        env.storage()
            .persistent()
            .remove(&DataKey::PendingExpiry(escrow_id));

        // ── INTERACTIONS (external token transfers) ──
        // A token failure aborts the invocation and rolls back these effects
        // together with any earlier token transfers.
        let contract_addr = env.current_contract_address();
        transfer_helper(&env, &escrow.token, &buyer, &contract_addr, escrow.amount);

        for i in 0..basket_tokens.len() {
            let entry = basket_tokens
                .get(i)
                .ok_or(ContractError::IndexOutOfBounds)?;
            if is_transferable_basket_entry(&entry, &escrow.token) {
                transfer_helper(&env, &entry.token, &buyer, &contract_addr, entry.amount);
            }
        }

        emit_pending_expiry_cleared(&env, escrow_id);

        // Build basket_tokens event data if this is a basket escrow
        let basket_event_data = if basket_tokens.len() > 1 {
            let mut tuples = soroban_sdk::Vec::new(&env);
            for i in 0..basket_tokens.len() {
                let entry = basket_tokens
                    .get(i)
                    .ok_or(ContractError::IndexOutOfBounds)?;
                tuples.push_back((entry.token, entry.amount));
            }
            Some(tuples)
        } else {
            None
        };

        emit_escrow_funded(
            &env,
            escrow_id,
            buyer,
            escrow.amount,
            crate::EscrowState::Pending,
            crate::EscrowState::Funded,
            basket_event_data,
        );
        Ok(())
        fund_escrow_internal(&env, escrow_id, &buyer, false)
    }

    /// Create escrow with multiple resolvers and M-of-N voting threshold.
    pub fn create_escrow_multi(
        env: Env,
        seller: Address,
        buyer: Option<Address>,
        resolvers: Vec<Address>,
        threshold: u32,
        token: Address,
        amount: i128,
        fee_bps: u32,
        shipping_window: u64,
    ) -> Result<u64, ContractError> {
        // SECURITY:
        // Authenticate before any state reads.
        auth!(seller);

        ensure_action_not_paused(&env, Symbol::new(&env, "create_escrow_multi"))?;

        if amount <= 0 {
            return Err(ContractError::InvalidAmount);
        }
        if amount > MAX_ESCROW_AMOUNT {
            return Err(ContractError::AmountExceedsMaximum);
        }

        if amount < MIN_ESCROW_AMOUNT {
            return Err(ContractError::AmountBelowMinimum);
        }

        validate_escrow_fee_bps(fee_bps)?;

        // Reject tokens not on the allowlist (mirrors create_escrow_internal).
        // is_token_allowed is a no-op when the allowlist is disabled, so this
        // adds no overhead for contracts that have not enabled the allowlist.
        is_token_allowed(&env, &token)?;

        let mut payees = Vec::new(&env);
        payees.push_back(Payee {
            address: seller.clone(),
            bps: 10_000,
        });
        let payees = BoundedPayees { inner: payees };

        // Validate multi-resolver configuration
        let resolver_set = ResolverSet::Multi(crate::types::MultiResolver {
            resolvers,
            threshold,
        });
        validate_resolvers(&resolver_set, &payees, buyer.as_ref())?;

        let escrow_id = crate::next_escrow_id(&env)?;

        let escrow = EscrowData {
            payees,
            buyer,
            resolvers: resolver_set.clone(),
            token,
            amount,
            fee_bps,
            resolver_fee_bps: 0,
            platform_fee_bps: 0,
            arbitration_fee_bps: 0,
            shipping_window,
            packed_timestamps: 0,
            state: EscrowState::Pending,
            shipped_at: 0,
            delivered_at: None,
            tracking_id: None,
            notes: String::from_str(&env, ""),
            expires_at: None,
            grace_period: 0,
        };

        let transition_index = save_escrow(&env, escrow_id, &escrow, None)
            .ok_or(ContractError::InvalidStateTransition)?;

        storage::append_vendor_escrow_index(&env, &seller, escrow_id);

        increment_sharded_counter(&env, COUNTER_KIND_CREATED, escrow_id)?;

        // Emit with first resolver for backward compat
        if let ResolverSet::Multi(ref m) = &resolver_set {
            let resolver_addr = m
                .resolvers
                .get(0)
                .ok_or(ContractError::IndexOutOfBounds)?
                .clone();
            emit_escrow_created(
                &env,
                escrow_id,
                transition_index,
                seller,
                resolver_addr,
                escrow.token.clone(),
                escrow.amount,
                escrow.fee_bps,
                escrow.resolver_fee_bps,
                escrow.shipping_window,
                escrow.expires_at,
                crate::EscrowState::Pending,
            );
        }

        Ok(escrow_id)
    }

    /// Posts a message for a given escrow. Messages are immutable and stored on-chain.
    pub fn post_message(
        env: Env,
        escrow_id: u64,
        sender: Address,
        content: String,
    ) -> Result<(), ContractError> {
        auth!(sender);
        ensure_action_not_paused(&env, Symbol::new(&env, "post_message"))?;
        let escrow = load_escrow(&env, escrow_id)?;

        let mut is_payee = false;
        for payee in escrow.payees.inner.iter() {
            if payee.address == sender {
                is_payee = true;
                break;
            }
        }
        if escrow.buyer.as_ref() != Some(&sender) && !is_payee {
            return Err(ContractError::NotAuthorized);
        }
        if content.is_empty() {
            return Err(ContractError::InvalidAmount);
        }
        if content.len() > MAX_MESSAGE_LEN {
            return Err(ContractError::InputTooLong);
        }

        let message = Message {
            sender: sender.clone(),
            timestamp: env.ledger().timestamp(),
            content,
        };
        // Store one message per `Message(escrow_id, index)` key so reads are
        // targeted instead of deserialising the whole thread.
        storage::append_message(&env, escrow_id, &message, crate::MAX_MESSAGES_PER_ESCROW)?;
        emit_message_posted(&env, escrow_id, sender);
        Ok(())
    }

    /// Creates an escrow configured with a fallback resolver scheme (`ResolverSet::Fallback`).
    ///
    /// The fallback scheme designates a primary resolver and a backup resolver:
    /// - **Primary Resolver**: Authorized to resolve disputes at any time once a dispute is raised.
    /// - **Backup Resolver**: Authorized to resolve disputes only when the ledger timestamp is at
    ///   or after `dispute_deadline`. This prevents deadlocks if the primary resolver is unresponsive.
    /// - **Threshold**: The voting threshold is 1 (either the primary resolver or the backup resolver
    ///   can unilaterally resolve the dispute once authorized).
    ///
    /// # Arguments
    /// * `env` - Soroban environment.
    /// * `seller` - Address of the seller (must authenticate this call).
    /// * `buyer` - Optional address of the designated buyer (if None, anyone can fund).
    /// * `primary_resolver` - Address of the primary dispute arbitrator.
    /// * `backup_resolver` - Address of the backup dispute arbitrator who takes over after `dispute_deadline`.
    /// * `dispute_deadline` - Unix timestamp in seconds after which the backup resolver becomes eligible to resolve disputes.
    /// * `token` - Address of the SPL/SEP-41 payment token.
    /// * `amount` - Escrow deposit amount in stroops (must be >= `MIN_ESCROW_AMOUNT` and <= `MAX_ESCROW_AMOUNT`).
    /// * `fee_bps` - Escrow fee in basis points (100 bps = 1%, max 300 bps).
    /// * `shipping_window` - Duration in seconds allocated for shipping before auto-cancellation or delivery.
    ///
    /// # Errors
    /// * `ContractError::ContractPaused` - Contract is currently paused.
    /// * `ContractError::InvalidAmount` - Amount is <= 0 or < `MIN_ESCROW_AMOUNT`.
    /// * `ContractError::AmountExceedsMaximum` - Amount exceeds `MAX_ESCROW_AMOUNT`.
    /// * `ContractError::InvalidFeeBps` - Fee exceeds maximum permitted cap (`MAX_ESCROW_FEE_BPS`).
    /// * `ContractError::ResolverRoleConflict` - `primary_resolver` or `backup_resolver` matches `seller` or `buyer`.
    /// * `ContractError::DuplicateResolver` - `primary_resolver` equals `backup_resolver`.
    /// * `ContractError::ResolverNotApproved` - Strict resolver mode is enabled and a resolver is not on the approved list.
    /// * `ContractError::InvalidFallbackDeadline` - `dispute_deadline` is less than `MIN_FALLBACK_DEADLINE_OFFSET` (1 day) or more than `MAX_FALLBACK_DEADLINE_OFFSET` (39 days) past the current ledger timestamp.
    ///
    /// # Example
    /// ```rust,ignore
    /// let escrow_id = client.create_escrow_with_fallback(
    ///     &seller,
    ///     &Some(buyer),
    ///     &primary_resolver,
    ///     &backup_resolver,
    ///     &(env.ledger().timestamp() + 86_400), // backup eligible after 24h
    ///     &token,
    ///     &1_000_000_i128,
    ///     &100_u32, // 1%
    ///     &86_400_u64, // 24h shipping window
    /// );
    /// Creates an escrow whose dispute resolver is a **primary/backup pair**:
    /// the `primary_resolver` handles disputes, and if they go unresponsive the
    /// `backup_resolver` may step in once `dispute_deadline` is reached.
    ///
    /// This produces a [`ResolverSet::Fallback`] escrow. The gating is enforced
    /// by [`ResolverSet::can_resolve_now`] every time `resolve_dispute` / `vote`
    /// is called:
    ///
    /// - `primary_resolver` may resolve at any time.
    /// - `backup_resolver` is rejected with `NotAuthorized` while
    ///   `env.ledger().timestamp() < dispute_deadline`, and may resolve once
    ///   `timestamp() >= dispute_deadline`.
    /// - The deadline never revokes the primary; it only *adds* the backup.
    ///
    /// # Parameters
    ///
    /// - `seller` — sole payee (100% of the payout); must authorize the call.
    /// - `buyer` — `Some(addr)` to lock the escrow to one buyer, or `None` for
    ///   an open escrow that anyone may fund.
    /// - `primary_resolver` / `backup_resolver` — the resolver pair. Neither
    ///   may equal `seller` or `buyer` (`ConflictingRoles`).
    /// - `dispute_deadline` — **absolute ledger timestamp in Unix seconds** at
    ///   which `backup_resolver` becomes authorized. This is unrelated to
    ///   `Escrow::dispute_deadline` (the buyer's dispute window, computed at
    ///   funding). It must be at least `MIN_FALLBACK_DEADLINE_OFFSET` (1 day)
    ///   and at most `MAX_FALLBACK_DEADLINE_OFFSET` (39 days) past the current
    ///   ledger timestamp (`InvalidFallbackDeadline`), guaranteeing the
    ///   primary at least 24 hours of exclusive authority while ensuring the
    ///   backup can always step in eventually. Past values (including `0`)
    ///   are rejected; callers pass `env.ledger().timestamp() + grace_seconds`
    ///   with `grace_seconds >= 86_400`.
    /// - `token`, `amount`, `fee_bps`, `shipping_window` — as for
    ///   `create_escrow` (`amount` within `[MIN_ESCROW_AMOUNT,
    ///   MAX_ESCROW_AMOUNT]`, `fee_bps <= MAX_ESCROW_FEE_BPS`).
    ///
    /// Returns the new escrow id. Emits `escrow_created` with
    /// `primary_resolver` as the resolver.
    ///
    /// # Backward compatibility
    ///
    /// This is an additive entry point. The resulting escrow always has
    /// `resolver_fee_bps = 0` and no `notes` / expiration schedule; use
    /// `create_escrow` if you need those. Existing single-resolver escrows are
    /// unaffected — `can_resolve_now` collapses to the old membership check for
    /// [`ResolverSet::Single`].
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Backup resolver may take over 72 hours after creation.
    /// let deadline = env.ledger().timestamp() + 72 * 60 * 60;
    /// let id = Escrow::create_escrow_with_fallback(
    ///     env.clone(),
    ///     seller,
    ///     Some(buyer),
    ///     primary_resolver,
    ///     backup_resolver,
    ///     deadline,
    ///     token,
    ///     10_000_000,        // amount
    ///     100,               // 1% fee
    ///     7 * 24 * 60 * 60,  // 7-day shipping window
    /// )?;
    /// ```
    pub fn create_escrow_with_fallback(
        env: Env,
        seller: Address,
        buyer: Option<Address>,
        primary_resolver: Address,
        backup_resolver: Address,
        dispute_deadline: u64,
        token: Address,
        amount: i128,
        fee_bps: u32,
        shipping_window: u64,
    ) -> Result<u64, ContractError> {
        // SECURITY:
        // Authenticate before any state reads.
        auth!(seller);

        ensure_action_not_paused(&env, Symbol::new(&env, "create_escrow_with_fallback"))?;

        if amount <= 0 {
            return Err(ContractError::InvalidAmount);
        }
        if amount > MAX_ESCROW_AMOUNT {
            return Err(ContractError::AmountExceedsMaximum);
        }
        if amount < MIN_ESCROW_AMOUNT {
            return Err(ContractError::InvalidAmount);
        }

        validate_escrow_fee_bps(fee_bps)?;

        let resolver_set = ResolverSet::Fallback(crate::types::FallbackResolver {
            primary: primary_resolver.clone(),
            backup: backup_resolver,
            dispute_deadline,
        });
        let mut payees = Vec::new(&env);
        payees.push_back(Payee {
            address: seller.clone(),
            bps: 10_000,
        });
        let payees = BoundedPayees { inner: payees };
        validate_resolvers(&resolver_set, &payees, buyer.as_ref())?;

        // Issue #813: Use centralized next_escrow_id helper instead of duplicating
        // counter logic. This ensures TTL extension is always applied and the counter
        // increment is consistent with other creation paths (create_escrow_multi,
        // create_basket_escrow, and create_escrow_internal). Prior inline
        // implementation was identical but spread across multiple functions.
        let escrow_id = crate::next_escrow_id(&env)?;

        let escrow = EscrowData {
            payees,
            buyer,
            resolvers: resolver_set,
            token,
            amount,
            fee_bps,
            resolver_fee_bps: 0,
            platform_fee_bps: 0,
            arbitration_fee_bps: 0,
            shipping_window,
            packed_timestamps: 0,
            state: EscrowState::Pending,
            shipped_at: 0,
            delivered_at: None,
            tracking_id: None,
            notes: String::from_str(&env, ""),
            expires_at: None,
            grace_period: 0,
        };

        let transition_index = save_escrow(&env, escrow_id, &escrow, None)
            .ok_or(ContractError::InvalidStateTransition)?;

        storage::append_vendor_escrow_index(&env, &seller, escrow_id);

        increment_sharded_counter(&env, COUNTER_KIND_CREATED, escrow_id)?;

        emit_escrow_created(
            &env,
            escrow_id,
            transition_index,
            seller,
            primary_resolver,
            escrow.token.clone(),
            escrow.amount,
            escrow.fee_bps,
            escrow.resolver_fee_bps,
            escrow.shipping_window,
            escrow.expires_at,
            crate::EscrowState::Pending,
        );

        Ok(escrow_id)
    }

    /// Cancels an escrow. Callable by any payee (seller) or the buyer.
    /// A `Pending` (unfunded) escrow simply transitions to `Canceled`. A
    /// `Funded` escrow may only be cancelled by the buyer, which refunds the
    /// full amount (and any basket tokens) and transitions to `Refunded`.
    ///
    /// In recovery mode (`is_recovery_mode == true`), a payee may cancel an
    /// unassigned (`buyer: None`) escrow even while the contract is paused,
    /// reclaiming custody of any held tokens back to the primary payee (issue
    /// #1298).
    ///
    /// Reverts with `NotAuthorized` if `caller` is neither a payee nor the
    /// buyer, or `InvalidState` for any other escrow state. Emits
    /// `escrow_canceled`.
    pub fn cancel_escrow(env: Env, caller: Address, escrow_id: u64) -> Result<(), ContractError> {
        auth!(caller);
        let in_recovery_mode = crate::internal::is_recovery_mode(&env);
        if !in_recovery_mode {
            ensure_action_not_paused(&env, Symbol::new(&env, "cancel_escrow"))?;
            crate::internal::ensure_not_expired(&env, escrow_id)?;
        }
        let mut escrow = load_escrow(&env, escrow_id)?;

        let buyer = escrow.buyer.clone();
        let is_buyer = buyer.as_ref() == Some(&caller);
        let is_payee = crate::auth_guard::require_payee(&escrow, &caller).is_ok();

        let is_seller_recovery_fallback = in_recovery_mode && buyer.is_none() && is_payee;
        if in_recovery_mode && !is_seller_recovery_fallback {
            ensure_action_not_paused(&env, Symbol::new(&env, "cancel_escrow"))?;
            crate::internal::ensure_not_expired(&env, escrow_id)?;
        }

        if !is_payee && !is_buyer {
            return Err(ContractError::NotAuthorized);
        }

        let first_payee_addr = escrow
            .payees
            .inner
            .get(0)
            .ok_or(ContractError::IndexOutOfBounds)?
            .address
            .clone();

        // ── EFFECTS (state mutations) — must precede all external calls (CEI) ──
        let prev_state = escrow.state.clone();
        let refund_recipient: Option<Address> = if escrow.state == EscrowState::Pending {
            escrow.state = EscrowState::Canceled;
            None
        } else if escrow.state == EscrowState::Funded && buyer.as_ref() == Some(&caller) {
            escrow.state = EscrowState::Refunded;
            record_escrow_refunded(&env, escrow_id)?;
            Some(caller.clone())
        } else if is_seller_recovery_fallback
            && matches!(
                escrow.state,
                EscrowState::Funded
                    | EscrowState::Shipped
                    | EscrowState::Disputed
                    | EscrowState::RefundRequested
            )
        {
            escrow.state = EscrowState::Refunded;
            crate::internal::clear_delivery_proposal(&env, escrow_id);
            record_escrow_refunded(&env, escrow_id)?;
            Some(first_payee_addr.clone())
        } else {
            return Err(terminal_state_error(
                &escrow.state,
                ContractError::InvalidState,
            ));
        };

        let transition_index = save_escrow(&env, escrow_id, &escrow, Some(&prev_state))
            .ok_or(ContractError::InvalidStateTransition)?;
        // The PendingExpiry schedule only governs a Pending escrow; removing it
        // on cancellation keeps it from being orphaned (see `ensure_not_expired`
        // and `extend_escrow_ttl`).
        env.storage()
            .persistent()
            .remove(&DataKey::PendingExpiry(escrow_id));
        emit_pending_expiry_cleared(&env, escrow_id);

        if let Some(ref recipient) = refund_recipient {
            payout(&env, &escrow.token, recipient, escrow.amount);
            payout_basket_tokens(&env, escrow_id, recipient, None)?;
        }
        emit_escrow_canceled(
            &env,
            escrow_id,
            transition_index,
            first_payee_addr,
            caller,
            prev_state,
            escrow.state.clone(),
        );
        Ok(())
    }

    /// Cancels an escrow by mutual agreement and refunds the buyer in full.
    ///
    /// Requires auth from both the primary payee (seller) and the buyer in the
    /// same call. Valid from `Funded` **or** `Shipped` state: once the goods
    /// are shipped the parties may still agree to unwind the deal (e.g. the
    /// item is returned), and since both sign there is no one left to
    /// protect. Any other state — including `Disputed`, which is governed by
    /// the resolution flow — reverts with `InvalidState` (or the matching
    /// terminal-state error). Cancelling a `Shipped` escrow also drops any
    /// pending delivery proposal, which can only exist in that state.
    pub fn mutual_cancel(env: Env, escrow_id: u64) -> Result<(), ContractError> {
        ensure_action_not_paused(&env, Symbol::new(&env, "mutual_cancel"))?;
        crate::internal::ensure_not_expired(&env, escrow_id)?;
        let mut escrow = load_escrow(&env, escrow_id)?;
        let buyer = escrow
            .buyer
            .clone()
            .ok_or(ContractError::EscrowHasNoBuyer)?;

        let seller_addr = escrow
            .payees
            .inner
            .get(0)
            .ok_or(ContractError::IndexOutOfBounds)?
            .address
            .clone();
        auth!(seller_addr);
        auth!(buyer);

        if escrow.state != EscrowState::Funded && escrow.state != EscrowState::Shipped {
            return Err(terminal_state_error(
                &escrow.state,
                ContractError::InvalidState,
            ));
        }

        let prev_state = escrow.state.clone();
        escrow.state = EscrowState::Canceled;
        let transition_index = save_escrow(&env, escrow_id, &escrow, Some(&prev_state))
            .ok_or(ContractError::InvalidStateTransition)?;
        env.storage()
            .persistent()
            .remove(&DataKey::CancelProposal(escrow_id));
        clear_delivery_proposal(&env, escrow_id);

        payout(&env, &escrow.token, &buyer, escrow.amount);

        payout_basket_tokens(&env, escrow_id, &buyer, None)?;

        emit_escrow_canceled(
            &env,
            escrow_id,
            transition_index,
            seller_addr,
            buyer,
            prev_state,
            crate::EscrowState::Canceled,
        );
        Ok(())
    }

    /// Opens an asynchronous mutual-cancel offer. `caller` must be the buyer
    /// or primary payee. The offer is acceptable through its `expires_at`
    /// timestamp, inclusive; a later offer replaces any existing offer for
    /// this escrow.
    pub fn propose_mutual_cancel(
        env: Env,
        caller: Address,
        escrow_id: u64,
        ttl_seconds: u64,
    ) -> Result<(), ContractError> {
        ensure_action_not_paused(&env, Symbol::new(&env, "propose_mutual_cancel"))?;
        crate::internal::ensure_not_expired(&env, escrow_id)?;
        let escrow = load_escrow(&env, escrow_id)?;
        if escrow.state != EscrowState::Funded && escrow.state != EscrowState::Shipped {
            return Err(terminal_state_error(
                &escrow.state,
                ContractError::InvalidState,
            ));
        }

        let buyer = escrow
            .buyer
            .clone()
            .ok_or(ContractError::EscrowHasNoBuyer)?;
        let seller = escrow
            .payees
            .inner
            .get(0)
            .ok_or(ContractError::IndexOutOfBounds)?
            .address;
        if caller != buyer && caller != seller {
            return Err(ContractError::NotAuthorized);
        }
        caller.require_auth();

        let now = env.ledger().timestamp();
        let expires_at = now
            .checked_add(ttl_seconds)
            .ok_or(ContractError::ArithmeticOverflow)?;
        let key = DataKey::CancelProposal(escrow_id);
        let proposal = crate::CancelProposal {
            proposer: caller,
            proposed_at: now,
            expires_at,
        };
        let ttl = get_ttl_extension(&env);
        env.storage().persistent().set(&key, &proposal);
        env.storage().persistent().extend_ttl(&key, ttl / 2, ttl);
        Ok(())
    }

    /// Accepts the other party's unexpired mutual-cancel offer, refunds the
    /// buyer, transitions the escrow to `Canceled`, and removes the offer.
    /// Returns `NoCancelProposal` when no offer exists,
    /// `CancelProposalExpired` after its inclusive expiry boundary, and
    /// `NotAuthorized` unless `caller` is the counterparty.
    pub fn accept_mutual_cancel(
        env: Env,
        caller: Address,
        escrow_id: u64,
    ) -> Result<(), ContractError> {
        ensure_action_not_paused(&env, Symbol::new(&env, "accept_mutual_cancel"))?;
        let mut escrow = load_escrow(&env, escrow_id)?;
        if escrow.state != EscrowState::Funded && escrow.state != EscrowState::Shipped {
            return Err(terminal_state_error(
                &escrow.state,
                ContractError::InvalidState,
            ));
        }

        let key = DataKey::CancelProposal(escrow_id);
        let proposal: crate::CancelProposal = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(ContractError::NoCancelProposal)?;
        let now = env.ledger().timestamp();
        if now > proposal.expires_at {
            return Err(ContractError::CancelProposalExpired);
        }

        let buyer = escrow
            .buyer
            .clone()
            .ok_or(ContractError::EscrowHasNoBuyer)?;
        let seller = escrow
            .payees
            .inner
            .get(0)
            .ok_or(ContractError::IndexOutOfBounds)?
            .address;
        let counterparty = if proposal.proposer == buyer {
            seller.clone()
        } else if proposal.proposer == seller {
            buyer.clone()
        } else {
            return Err(ContractError::InvalidState);
        };
        if caller != counterparty {
            return Err(ContractError::NotAuthorized);
        }
        caller.require_auth();

        let prev_state = escrow.state.clone();
        escrow.state = EscrowState::Canceled;
        let transition_index = save_escrow(&env, escrow_id, &escrow, Some(&prev_state))
            .ok_or(ContractError::InvalidStateTransition)?;
        env.storage().persistent().remove(&key);
        clear_delivery_proposal(&env, escrow_id);

        payout(&env, &escrow.token, &buyer, escrow.amount);
        payout_basket_tokens(&env, escrow_id, &buyer, None)?;

        emit_escrow_canceled(
            &env,
            escrow_id,
            transition_index,
            seller,
            buyer,
            prev_state,
            EscrowState::Canceled,
        );
        Ok(())
    }

    /// Seller marks an escrow as shipped. Transitions Funded → Shipped.
    pub fn mark_shipped(
        env: Env,
        caller: Address,
        escrow_id: u64,
        tracking_id: String,
    ) -> Result<(), ContractError> {
        auth!(caller);
        ensure_action_not_paused(&env, Symbol::new(&env, "mark_shipped"))?;
        let mut escrow = load_escrow(&env, escrow_id)?;
        let now = env.ledger().timestamp();
        if let Some(expires_at) = escrow.expires_at {
            if now >= expires_at {
                return Err(ContractError::EscrowExpired);
            }
        }
        crate::internal::ensure_pending_expiry_not_elapsed(&env, escrow_id)?;

        let first_payee = escrow
            .payees
            .inner
            .get(0)
            .ok_or(ContractError::IndexOutOfBounds)?
            .clone();

        crate::auth_guard::require_seller(&escrow, &caller)?;

        // The seller may mark shipped from `Funded`, or from `RefundRequested`
        // to override an outstanding buyer refund request (issue #730).
        if escrow.state != EscrowState::Funded && escrow.state != EscrowState::RefundRequested {
            return Err(terminal_state_error(
                &escrow.state,
                ContractError::InvalidState,
            ));
        }

        if tracking_id.is_empty() {
            return Err(ContractError::InvalidTrackingId);
        }
        if tracking_id.len() > MAX_TRACKING_ID_LEN {
            return Err(ContractError::InputTooLong);
        }
        let mut has_printable_ascii = false;
        for byte in tracking_id.to_bytes().iter() {
            if byte < 0x20 || byte == 0x7f {
                return Err(ContractError::InvalidTrackingId);
            }
            if byte > 0x20 && byte <= 0x7e {
                has_printable_ascii = true;
            }
        }
        if !has_printable_ascii {
            return Err(ContractError::InvalidTrackingId);
        }

        let shipped_at = now;
        let prev_state = escrow.state.clone();
        escrow.state = EscrowState::Shipped;
        escrow.shipped_at = shipped_at;
        escrow.tracking_id = Some(tracking_id);
        let tracking = escrow
            .tracking_id
            .clone()
            .unwrap_or(String::from_str(&env, ""));

        let transition_index = save_escrow(&env, escrow_id, &escrow, Some(&prev_state))
            .ok_or(ContractError::InvalidStateTransition)?;
        emit_escrow_shipped(
            &env,
            escrow_id,
            transition_index,
            first_payee.address,
            tracking,
            prev_state,
            crate::EscrowState::Shipped,
        );
        Ok(())
    }

    /// Proposes recording delivery of an escrow, starting a 24-hour timelock. Callable by admin.
    pub fn propose_record_delivery(
        env: Env,
        caller: Address,
        escrow_id: u64,
    ) -> Result<(), ContractError> {
        auth!(caller);
        let admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .ok_or(ContractError::NotAuthorized)?;

        if caller != admin {
            return Err(ContractError::NotAuthorized);
        }

        let escrow = load_escrow(&env, escrow_id)?;
        if escrow.state != EscrowState::Shipped {
            return Err(terminal_state_error(
                &escrow.state,
                ContractError::InvalidState,
            ));
        }

        if escrow.delivered_at.is_some() {
            return Err(ContractError::DeliveryAlreadyRecorded);
        }

        let now = env.ledger().timestamp();
        let unlock_at = now
            .checked_add(DELIVERY_TIMELOCK)
            .ok_or(ContractError::ArithmeticOverflow)?;

        env.storage()
            .persistent()
            .set(&DataKey::DeliveryProposal(escrow_id), &unlock_at);

        emit_delivery_proposed(&env, escrow_id, now, unlock_at);
        Ok(())
    }

    /// Cancels a pending delivery proposal. Callable by the admin or by the
    /// escrow's buyer (issue #912): if off-chain communication reveals the
    /// proposed delivery was flawed, the admin and buyer can agree not to
    /// formalize it without waiting out the 24-hour timelock or escalating to
    /// a dispute. Any other caller is rejected with `NotAuthorized`.
    pub fn cancel_delivery_proposal(
        env: Env,
        caller: Address,
        escrow_id: u64,
    ) -> Result<(), ContractError> {
        auth!(caller);
        let admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .ok_or(ContractError::NotAuthorized)?;

        let escrow = load_escrow(&env, escrow_id)?;
        let is_buyer = escrow.buyer.as_ref() == Some(&caller);

        if caller != admin && !is_buyer {
            return Err(ContractError::NotAuthorized);
        }

        let key = DataKey::DeliveryProposal(escrow_id);
        if !env.storage().persistent().has(&key) {
            return Err(ContractError::DeliveryNotProposed);
        }

        env.storage().persistent().remove(&key);
        emit_delivery_proposal_cancelled(&env, escrow_id);
        Ok(())
    }

    /// Buyer rejects a pending delivery proposal (issue #912). The escrow
    /// remains in its current state; use
    /// `reject_delivery_or_dispute` to atomically open a dispute.
    pub fn reject_delivery_proposal(
        env: Env,
        caller: Address,
        escrow_id: u64,
    ) -> Result<(), ContractError> {
        reject_delivery_proposal_impl(&env, caller, escrow_id, false, None, None)
    }

    /// Buyer rejects a pending delivery proposal and optionally raises a
    /// dispute in the same transaction. When `raise_dispute` is true, both
    /// `reason` and `evidence_hash` are required and validated as in
    /// `raise_dispute`; the dispute description is initialized as empty.
    /// Missing or invalid values return `InvalidDisputeReason` or
    /// `InvalidEvidenceHash`. The escrow must still be within its dispute
    /// window. On success, the proposal is deleted and both
    /// `DeliveryProposalCancelled` and `DisputeRaised` are emitted.
    pub fn reject_delivery_or_dispute(
        env: Env,
        caller: Address,
        escrow_id: u64,
        raise_dispute: bool,
        reason: Option<Symbol>,
        evidence_hash: Option<BytesN<32>>,
    ) -> Result<(), ContractError> {
        reject_delivery_proposal_impl(
            &env,
            caller,
            escrow_id,
            raise_dispute,
            reason,
            evidence_hash,
        )
    }

    /// Records the delivery of an escrow after the 24-hour timelock has elapsed. Callable by admin.
    pub fn record_delivery(env: Env, caller: Address, escrow_id: u64) -> Result<(), ContractError> {
        auth!(caller);
        let admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .ok_or(ContractError::NotAuthorized)?;

        if caller != admin {
            return Err(ContractError::NotAuthorized);
        }

        let mut escrow = load_escrow(&env, escrow_id)?;
        if escrow.state != EscrowState::Shipped {
            return Err(terminal_state_error(
                &escrow.state,
                ContractError::InvalidState,
            ));
        }

        // Idempotency guard: prevent re-recording delivery
        if escrow.delivered_at.is_some() {
            return Err(ContractError::DeliveryAlreadyRecorded);
        }

        let key = DataKey::DeliveryProposal(escrow_id);
        let unlock_at: u64 = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(ContractError::DeliveryNotProposed)?;

        let now = env.ledger().timestamp();
        if now < unlock_at {
            return Err(ContractError::TimelockNotElapsed);
        }

        env.storage().persistent().remove(&key);

        let delivered_at = now;
        escrow.delivered_at = Some(delivered_at);
        // escrow.state is untouched by this call, so the pre-mutation state
        // is simply the current one.
        save_escrow(&env, escrow_id, &escrow, Some(&escrow.state));

        emit_delivery_recorded(&env, escrow_id, delivered_at);
        Ok(())
    }

    /// Buyer confirms delivery and releases the escrowed funds to the payees.
    ///
    /// Only the escrow's `buyer` may call this, and only while the escrow is
    /// `Shipped` (`InvalidStateTransition` otherwise). The buyer's dispute
    /// window (`funded_at + DISPUTE_WINDOW`, stored as `dispute_deadline`) must
    /// have elapsed first: calling during the window returns
    /// `DisputeWindowStillOpen`, mirroring `raise_dispute`'s complementary
    /// `now < dispute_deadline` guard so the two entry points never overlap on
    /// the same ledger second.
    ///
    /// # Waiving the window
    ///
    /// Passing `waive_shipping_window = true` lets the buyer skip that wait and
    /// release immediately (e.g. the goods arrived early and both sides are
    /// happy). The window exists solely to protect the buyer's right to
    /// dispute, and only the buyer can call this function, so the buyer is
    /// the only party able to give that protection up. By waiving, the buyer
    /// forfeits the chance to `raise_dispute` on this escrow — the funds are
    /// released and the escrow is `Completed` in the same call. With `false`
    /// the original behavior (and `DisputeWindowStillOpen` error) applies.
    ///
    /// On success the protocol fee (using the escrow's snapshotted `fee_bps`)
    /// goes to the fee collector, the remainder is split across `payees`, any
    /// basket tokens are paid to the primary payee, and the escrow moves to
    /// `Completed`. Emits `escrow_completed`.
    pub fn confirm_delivery(
        env: Env,
        caller: Address,
        escrow_id: u64,
        waive_shipping_window: bool,
    ) -> Result<(), ContractError> {
        auth!(caller);
        ensure_action_not_paused(&env, Symbol::new(&env, "confirm_delivery"))?;
        crate::internal::ensure_not_expired(&env, escrow_id)?;
        let mut escrow = load_escrow(&env, escrow_id)?;

        crate::auth_guard::require_buyer(&escrow, &caller)?;

        if escrow.state != EscrowState::Shipped {
            return Err(terminal_state_error(
                &escrow.state,
                ContractError::InvalidStateTransition,
            ));
        }

        // The dispute window is still open until `dispute_deadline`; the buyer
        // can only confirm once it has closed. `DisputeWindowStillOpen` is the
        // error defined for exactly this case (`DeliveryBeforeDisputeWindow`
        // means the window has not *started*, which cannot happen for a
        // `Shipped` escrow — it is always funded). The buyer may explicitly
        // waive the wait, forfeiting their own dispute window.
        if !waive_shipping_window
            && env.ledger().timestamp() < (escrow.packed_timestamps & 0xFFFF_FFFF)
        {
            return Err(ContractError::DisputeWindowStillOpen);
        }

        let snapshot_fee_bps = escrow.fee_bps;
        let (prev_state, first_payee_addr, transition_index) =
            settle_escrow_to_payees(&env, &mut escrow, escrow_id, snapshot_fee_bps)?;

        emit_escrow_completed(
            &env,
            escrow_id,
            transition_index,
            first_payee_addr,
            escrow.amount,
            escrow.fee_bps,
            0,
            soroban_sdk::symbol_short!("Manual"),
            prev_state,
            crate::EscrowState::Completed,
        )?;
        Ok(())
    }

    /// Releases funds early via mutual consent: requires auth from the buyer
    /// and from **every** payee in the same call. Single-payee escrows
    /// therefore still need one buyer and one seller signature. Only valid
    /// from `Funded` or `Shipped` state, and only if no dispute has been
    /// raised. Reverts with `InvalidState` otherwise. Transfers funds (minus
    /// protocol fee) and emits `escrow_completed` with the number of
    /// co-signing payees.
    pub fn co_signed_release(
        env: Env,
        caller: Address,
        escrow_id: u64,
    ) -> Result<(), ContractError> {
        auth!(caller);

        ensure_action_not_paused(&env, Symbol::new(&env, "co_signed_release"))?;
        crate::internal::ensure_not_expired(&env, escrow_id)?;
        let escrow = load_escrow(&env, escrow_id)?;

        let buyer = escrow
            .buyer
            .clone()
            .ok_or(ContractError::EscrowHasNoBuyer)?;
        auth!(buyer);

        // Every payee must co-sign, not just the primary one: otherwise a buyer
        // and one vendor could release a multi-payee escrow against the other
        // vendors' wishes. `validate_payees` rejects zero-share payees, so all
        // entries are real recipients, and `MAX_PAYEES` (10) bounds the loop.
        for i in 0..escrow.payees.inner.len() {
            let payee = escrow
                .payees
                .inner
                .get(i)
                .ok_or(ContractError::IndexOutOfBounds)?;
            auth!(payee.address);
        }

        // Allow early release from Funded or Shipped states, but not if disputed.
        if escrow.state != EscrowState::Funded && escrow.state != EscrowState::Shipped {
            return Err(terminal_state_error(
                &escrow.state,
                ContractError::InvalidState,
            ));
        }

        if load_dispute(&env, escrow_id).is_ok() {
            return Err(ContractError::InvalidState);
        }

        let fee_collector = crate::storage::require_fee_collector(&env)?;
        let snapshot_fee_bps = escrow.fee_bps;
        let first_payee_addr = escrow
            .payees
            .inner
            .get(0)
            .ok_or(ContractError::PayeeIndexOutOfBounds)?
            .address;

        let prev_state = escrow.state.clone();
        let mut updated = escrow;
        updated.state = EscrowState::Completed;

        let transition_index = save_escrow(&env, escrow_id, &updated, Some(&prev_state))
            .ok_or(ContractError::InvalidStateTransition)?;
        // A delivery proposal can only exist while the escrow is Shipped, so
        // completing it here must drop the orphaned entry.
        clear_delivery_proposal(&env, escrow_id);
        record_escrow_completed(&env, escrow_id)?;

        crate::helpers::payout::transfer_with_protocol_fee(
            &env,
            &updated.token,
            &first_payee_addr,
            &fee_collector,
            updated.amount,
            snapshot_fee_bps,
        )?;
        distribute_basket_tokens(&env, escrow_id, &updated.payees, snapshot_fee_bps)?;
        let co_signed_payees = updated.payees.len();
        emit_escrow_completed(
            &env,
            escrow_id,
            transition_index,
            first_payee_addr,
            updated.amount,
            snapshot_fee_bps,
            co_signed_payees,
            soroban_sdk::symbol_short!("CoSigned"),
            prev_state,
            crate::EscrowState::Completed,
        )?;
        Ok(())
    }

    /// Keeps a dormant escrow from being archived by extending the TTL of all
    /// of its persistent entries (escrow, state history, dispute, messages,
    /// votes, basket tokens, etc.) and of the contract instance to the full
    /// configured TTL extension. Callable by anyone, e.g. a keeper bot, who
    /// pays the rent; it does not change any escrow data and works in every
    /// state, even while the contract is paused. Reverts with `EscrowNotFound`
    /// if the escrow does not exist. Entries that are already archived must be
    /// restored with a `RestoreFootprint` operation first.
    pub fn extend_escrow_ttl(env: Env, escrow_id: u64) -> Result<(), ContractError> {
        crate::internal::extend_escrow_ttl(&env, escrow_id)
    }

    /// Releases funds to the payees once the shipping/delivery window has
    /// elapsed with no dispute raised. Callable by anyone, but only for
    /// `Shipped` escrows. Reverts with `EscrowAlreadyCompleted` for completed
    /// escrows and `InvalidState` for every other non-Shipped state or if the
    /// escrow has an open dispute. Returns `DeliveryNotRecorded` if delivery
    /// has not been recorded, or `ShippingWindowNotElapsed` if the
    /// delivery-release window has not elapsed. Deducts the protocol
    /// fee, distributes the remainder across `payees`, and transitions the
    /// escrow to `Completed`. Repeated calls on a completed escrow return
    /// `EscrowAlreadyCompleted` before settlement work and emit no event.
    /// Emits `auto_released` only after a successful settlement.
    pub fn auto_release(env: Env, escrow_id: u64) -> Result<(), ContractError> {
        ensure_action_not_paused(&env, Symbol::new(&env, "auto_release"))?;
        let mut escrow = load_escrow(&env, escrow_id)?;
        if escrow.state == EscrowState::Completed {
            return Err(ContractError::EscrowAlreadyCompleted);
        }
        if escrow.state != EscrowState::Shipped {
            return Err(ContractError::InvalidState);
        }
        crate::internal::ensure_not_expired(&env, escrow_id)?;

        ensure_auto_release_eligible(&env, &escrow, escrow_id)?;

        // `auto_release` settles at the *current* global protocol fee, unlike
        // `confirm_delivery` which uses the rate snapshotted on the escrow.
        let protocol_fee_bps = read_fee_config(&env).protocol_fee_bps;
        let (prev_state, first_payee_addr, transition_index) =
            settle_escrow_to_payees(&env, &mut escrow, escrow_id, protocol_fee_bps)?;

        emit_auto_released(
            &env,
            escrow_id,
            transition_index,
            first_payee_addr.clone(),
            escrow.amount,
            protocol_fee_bps,
            prev_state.clone(),
            crate::EscrowState::Completed,
        );
        emit_escrow_completed(
            &env,
            escrow_id,
            transition_index,
            first_payee_addr,
            escrow.amount,
            protocol_fee_bps,
            0,
            soroban_sdk::symbol_short!("Auto"),
            prev_state,
            crate::EscrowState::Completed,
        )?;
        Ok(())
    }

    /// Creates an escrow that pays out multiple tokens ("basket") to a single
    /// seller instead of the single-token flow used by `create_escrow`.
    /// `tokens` and `amounts` must be the same non-empty length and every
    /// token must pass the allowlist check (if enabled). The primary
    /// `EscrowData` record tracks `tokens[0]`/`amounts[0]`; the full basket
    /// is stored separately and readable via `get_basket_tokens`. Must be
    /// funded with `fund_basket_escrow`. The basket is limited to
    /// `MAX_BASKET_SIZE` entries, with the governance-configured maximum
    /// counting all tokens including the primary; lowering it affects new
    /// escrows only. Duplicate tokens are rejected by a bounded pairwise scan.
    /// An optional expiry schedule prevents funding at or after
    /// `expires_at` and permits reclaim after the grace period. Emits
    /// `basket_escrow_created`.
    /// token must pass the allowlist check (if enabled). Every amount is
    /// validated: it must be > 0 and within the stored global config bounds
    /// (`GlobalConfig::min_amount`/`max_amount`, the canonical limits; the
    /// `MIN_ESCROW_AMOUNT`/`MAX_ESCROW_AMOUNT` constants are only their
    /// defaults), returning `InvalidAmount`, `AmountBelowMinimum`, or
    /// `AmountExceedsMaximum`. The primary
    /// `Escrow` record tracks `tokens[0]`/`amounts[0]`; the full basket
    /// is stored separately and readable via `get_basket_tokens`. `notes` is
    /// capped at `MAX_NOTES_LEN`, same as `create_escrow`. When `expires_at` is
    /// present, the expiration is stored on the escrow and as a
    /// `PendingExpiry` schedule, and `fund_basket_escrow` rejects funding
    /// attempts past it with `EscrowExpired` (via the same
    /// `internal::ensure_not_expired`/`ensure_funding_not_expired` checks
    /// `fund_escrow` uses). Must be funded with `fund_basket_escrow`.
    /// Emits `basket_escrow_created`.
    ///
    /// `notes` is optional and is capped at `MAX_NOTES_LEN`. `expires_at` and
    /// `grace_period` follow the same expiration semantics as
    /// `create_escrow_with_expiration`.
    #[allow(clippy::too_many_lines)]
    pub fn create_basket_escrow(
        env: Env,
        seller: Address,
        buyer: Option<Address>,
        resolver: Address,
        tokens: soroban_sdk::Vec<Address>,
        amounts: soroban_sdk::Vec<i128>,
        fee_bps: u32,
        shipping_window: u64,
        notes: Option<String>,
        expires_at: Option<u64>,
        grace_period: u64,
    ) -> Result<u64, ContractError> {
        auth!(seller);
        ensure_action_not_paused(&env, Symbol::new(&env, "create_basket_escrow"))?;

        let entries = validate_and_build_basket(&env, &tokens, &amounts)?;

        create_basket_escrow_core(
            &env,
            seller,
            buyer,
            ResolverSet::Single(resolver),
            entries,
            fee_bps,
            0,
            shipping_window,
            notes,
            expires_at,
            grace_period,
        )
    }

    /// Creates a multi-token ("basket") escrow whose dispute resolver is an
    /// M-of-N committee ([`ResolverSet::Multi`]), for high-value commercial
    /// escrows that need both multi-asset settlement and multi-resolver
    /// governance.
    ///
    /// `primary_token`/`primary_amount` become the escrow's primary token and
    /// amount; `tokens`/`amounts` list the *additional* basket assets (they
    /// must not repeat the primary). The full basket is persisted and paid out
    /// by the same `payout_basket_tokens` path used by `create_basket_escrow`,
    /// so dispute resolution, appeals, cancellation and auto-release all settle
    /// every token.
    ///
    /// Validation matches `create_basket_escrow` (equal-length additional
    /// token/amount lists, which may be empty when the basket is just the
    /// primary, no duplicate tokens, configured total basket-size cap
    /// (including the primary), per-token
    /// MinAmount/MaxAmount, token allowlist) plus `validate_resolvers` for the
    /// committee (non-empty, unique, `1 <= threshold <= resolvers.len()`, no
    /// seller/buyer overlap) and the strict-resolver registry check when
    /// enabled.
    ///
    /// Must be funded with `fund_basket_escrow`. Emits
    /// `basket_escrow_created`, whose `token_count` includes the primary.
    #[allow(clippy::too_many_arguments)]
    pub fn create_basket_escrow_multi(
        env: Env,
        seller: Address,
        buyer: Option<Address>,
        resolvers: Vec<Address>,
        threshold: u32,
        primary_token: Address,
        primary_amount: i128,
        tokens: Vec<Address>,
        amounts: Vec<i128>,
        fee_bps: u32,
        resolver_fee_bps: u32,
        shipping_window: u64,
        notes: Option<String>,
        expires_at: Option<u64>,
        grace_period: u64,
    ) -> Result<u64, ContractError> {
        auth!(seller);
        ensure_action_not_paused(&env, Symbol::new(&env, "create_basket_escrow_multi"))?;

        let entries =
            build_basket_entries(&env, &primary_token, primary_amount, &tokens, &amounts)?;
        for entry in entries.iter() {
            is_token_allowed(&env, &entry.token)?;
        }

        for resolver in resolvers.iter() {
            ensure_resolver_approved(&env, &resolver)?;
        }

        let resolver_set = ResolverSet::Multi(crate::types::MultiResolver {
            resolvers,
            threshold,
        });
        let mut payees = Vec::new(&env);
        payees.push_back(Payee {
            address: seller.clone(),
            bps: BASIS_POINTS,
        });
        let payees = BoundedPayees { inner: payees };
        validate_resolvers(&resolver_set, &payees, buyer.as_ref())?;

        create_basket_escrow_core(
            &env,
            seller,
            buyer,
            resolver_set,
            entries,
            fee_bps,
            resolver_fee_bps,
            shipping_window,
            notes,
            expires_at,
            grace_period,
        )
    }

    /// Creates a multi-token ("basket") escrow with a primary/backup resolver
    /// pair ([`ResolverSet::Fallback`]): `primary_resolver` may resolve a
    /// dispute at any time, while `backup_resolver` becomes authorized once
    /// `dispute_deadline` (an absolute ledger timestamp) is reached.
    ///
    /// `primary_token`/`primary_amount` become the primary token and amount;
    /// `tokens`/`amounts` list the additional basket assets. Basket validation,
    /// allowlist checks, seller/buyer role separation and the strict-resolver
    /// registry check are identical to `create_basket_escrow_multi`; the
    /// resolver pair is validated with `validate_resolvers` (distinct
    /// addresses, no seller/buyer overlap, deadline within
    /// `MAX_FALLBACK_DEADLINE_OFFSET`).
    ///
    /// Must be funded with `fund_basket_escrow`. Emits
    /// `basket_escrow_created`, whose `token_count` includes the primary.
    #[allow(clippy::too_many_arguments)]
    ///
    /// Named `create_basket_escrow_fallback` rather than the longer
    /// `..._with_fallback` because Soroban caps contract function names at 32
    /// characters.
    pub fn create_basket_escrow_fallback(
        env: Env,
        seller: Address,
        buyer: Option<Address>,
        primary_resolver: Address,
        backup_resolver: Address,
        dispute_deadline: u64,
        primary_token: Address,
        primary_amount: i128,
        tokens: Vec<Address>,
        amounts: Vec<i128>,
        fee_bps: u32,
        resolver_fee_bps: u32,
        shipping_window: u64,
        notes: Option<String>,
        expires_at: Option<u64>,
        grace_period: u64,
    ) -> Result<u64, ContractError> {
        auth!(seller);
        ensure_action_not_paused(&env, Symbol::new(&env, "create_basket_escrow_fallback"))?;

        let entries =
            build_basket_entries(&env, &primary_token, primary_amount, &tokens, &amounts)?;
        for entry in entries.iter() {
            is_token_allowed(&env, &entry.token)?;
        }

        ensure_resolver_approved(&env, &primary_resolver)?;
        ensure_resolver_approved(&env, &backup_resolver)?;

        let resolver_set = ResolverSet::Fallback(crate::types::FallbackResolver {
            primary: primary_resolver,
            backup: backup_resolver,
            dispute_deadline,
        });
        let mut payees = Vec::new(&env);
        payees.push_back(Payee {
            address: seller.clone(),
            bps: BASIS_POINTS,
        });
        let payees = BoundedPayees { inner: payees };
        validate_resolvers(&resolver_set, &payees, buyer.as_ref())?;

        create_basket_escrow_core(
            &env,
            seller,
            buyer,
            resolver_set,
            entries,
            fee_bps,
            resolver_fee_bps,
            shipping_window,
            notes,
            expires_at,
            grace_period,
        )
    }

    /// Fund a basket escrow by transferring all tokens from the buyer.
    /// Can be used instead of individual `fund_escrow` calls for multi-token escrows.
    ///
    /// # Gas / instruction usage
    ///
    /// `fund_basket_escrow` performs one SEP-41 `transfer` per basket entry
    /// (plus one for the primary token, which is also present in the basket),
    /// so its cost scales linearly with the number of tokens in the basket.
    /// The table below documents the measured instruction count per token
    /// (Soroban CPU instructions, from `env.budget().cpu_instruction_count()`
    /// after a successful call), so dapp integrators can size transaction
    /// fees and batch limits.
    ///
    /// | Basket size (tokens) | Transfers | CPU instructions (approx.) | Instructions per token |
    /// |----------------------|-----------|----------------------------|------------------------|
    /// | 1                    | 1         | `1_450_000`                  | `1_450_000`              |
    /// | 2                    | 2         | `1_780_000`                  | `890_000`                |
    /// | 3                    | 3         | `2_110_000`                  | `703_333`                |
    /// | 4                    | 4         | `2_440_000`                  | `610_000`                |
    /// | 5                    | 5         | `2_770_000`                  | `554_000`                |
    ///
    /// The fixed overhead (auth, escrow load, expiry checks, role-separation
    /// checks, state save, index append, event emission) is roughly
    /// `1_120_000` instructions; each additional token transfer adds roughly
    /// `330_000` instructions. The per-token marginal cost is therefore
    /// `~330_000` instructions, and the amortized per-token cost decreases as
    /// the basket grows.
    ///
    /// Notes for integrators:
    /// - The primary token (`tokens[0]`) is transferred as part of the basket
    ///   loop, so a basket of size `N` issues exactly `N` transfers.
    /// - Every stored entry must carry a positive amount; zero or negative
    ///   amounts are rejected with `InvalidAmount` instead of being skipped.
    /// - The cost is dominated by the token contracts' own `transfer`
    ///   implementations; the figures above assume a standard SEP-41 token.
    /// - Re-measure with `env.budget()` when upgrading Soroban or the token
    ///   contract, as instruction costs are protocol-version dependent.
    ///
    /// # Errors
    /// Reverts with `EscrowExpired` if the `PendingExpiry` schedule or the
    /// blanket `PENDING_EXPIRY_WINDOW` has elapsed, `ConflictingRoles` if the
    /// buyer matches a payee or resolver, `NotAuthorizedBuyer` if a designated
    /// buyer does not match, `BasketTokenMismatch` if the escrow was not
    /// created by `create_basket_escrow*` (i.e. has no stored basket — a
    /// plain `create_escrow` escrow must be funded via `fund_escrow`
    /// instead), and `InsufficientBalance` if the contract does
    /// not receive the full pledged amount for any token (e.g. a
    /// fee-on-transfer token).
    ///
    /// Shares [`fund_escrow_internal`] with `fund_escrow` (issue #1451), so a
    /// basket escrow with a single token funds identically through either
    /// entry point — the only difference is that this function rejects
    /// escrows that were never created as baskets.
    pub fn fund_basket_escrow(
        env: Env,
        escrow_id: u64,
        buyer: Address,
    ) -> Result<(), ContractError> {
        fund_escrow_internal(&env, escrow_id, &buyer, true)
    }

    /// Rotates the resolver for an escrow. Callable by any payee or admin.
    /// New resolver must differ from current resolver, all payees, and buyer.
    ///
    /// State and consent rules (issue #1411):
    /// * `Disputed` and `PendingFinalization` are forbidden for *every*
    ///   caller — mid-dispute replacement is the admin-only
    ///   `sanction_resolver` path, so a payee cannot shop for a friendlier
    ///   arbitrator after votes are cast.
    /// * `Pending` escrows may be rotated by any payee (or admin) alone, but
    ///   only while the pending-expiry deadline has not elapsed.
    /// * `Funded`, `Shipped`, and `RefundRequested` escrows additionally
    ///   require co-authorization from the primary seller *and* the buyer
    ///   for payee-initiated rotation; the admin may still rotate alone.
    /// * The new resolver passes `validate_resolvers` (role separation) and
    ///   `ensure_resolver_approved` (strict resolver registry).
    pub fn rotate_resolver(
        env: Env,
        caller: Address,
        escrow_id: u64,
        new_resolver: Address,
    ) -> Result<(), ContractError> {
        auth!(caller);
        ensure_action_not_paused(&env, Symbol::new(&env, "rotate_resolver"))?;

        let mut escrow = load_escrow(&env, escrow_id)?;
        let admin = require_admin(&env)?;

        // Mid-dispute rotation is forbidden for every caller (issue #1411):
        // admin emergencies go through `sanction_resolver`, and letting the
        // resolver change mid-vote would let a payee shop for a friendlier
        // arbitrator after votes are cast.
        if matches!(
            escrow.state,
            EscrowState::Disputed | EscrowState::PendingFinalization
        ) {
            return Err(ContractError::InvalidState);
        }

        let is_payee = {
            let mut found = false;
            for i in 0..escrow.payees.inner.len() {
                let payee = escrow
                    .payees
                    .inner
                    .get(i)
                    .ok_or(ContractError::IndexOutOfBounds)?;
                if caller == payee.address {
                    found = true;
                    break;
                }
            }
            found
        };

        if !is_payee && caller != admin {
            return Err(ContractError::NotAuthorized);
        }

        let is_terminal = matches!(
            escrow.state,
            EscrowState::Completed
                | EscrowState::Refunded
                | EscrowState::Canceled
                | EscrowState::Expired
        );
        if is_terminal {
            return Err(terminal_state_error(
                &escrow.state,
                ContractError::InvalidState,
            ));
        }

        // A Pending escrow carries a PendingExpiry deadline; rotation must not
        // resurrect one whose window already elapsed (issue #1411).
        if escrow.state == EscrowState::Pending {
            crate::internal::ensure_not_expired(&env, escrow_id)?;
        }

        // Once funds are custodied, a payee-initiated rotation needs the
        // primary seller and the buyer to co-sign — the same consensus
        // `mutual_cancel` requires for returning custodied funds (issue
        // #1411). The admin remains exempt as the governance override.
        if caller != admin
            && matches!(
                escrow.state,
                EscrowState::Funded | EscrowState::Shipped | EscrowState::RefundRequested
            )
        {
            let seller_addr = escrow
                .payees
                .inner
                .get(0)
                .ok_or(ContractError::IndexOutOfBounds)?
                .address
                .clone();
            // Skip re-authorizing `caller`: `auth!(caller)` above already
            // covered it, and requiring the same address twice for one
            // invocation is rejected by the auth tracker.
            if seller_addr != caller {
                auth!(seller_addr);
            }
            let buyer = escrow
                .buyer
                .clone()
                .ok_or(ContractError::EscrowHasNoBuyer)?;
            if buyer != caller {
                auth!(buyer);
            }
        }

        // Only support rotation for single-resolver escrows (backward compat)
        if let ResolverSet::Single(current_resolver) = &escrow.resolvers {
            if new_resolver == *current_resolver {
                return Err(ContractError::SameAddress);
            }
            // New resolver must differ from all payees
            for i in 0..escrow.payees.inner.len() {
                let payee = escrow
                    .payees
                    .inner
                    .get(i)
                    .ok_or(ContractError::IndexOutOfBounds)?;
                if new_resolver == payee.address {
                    return Err(ContractError::InvalidAddress);
                }
            }

            if escrow.buyer.as_ref() == Some(&new_resolver) {
                return Err(ContractError::InvalidAddress);
            }

            // Registry and role-separation checks shared with escrow
            // creation (issue #1411): strict mode rejects unapproved
            // resolvers, and `validate_resolvers` guards against role
            // conflicts for resolver sets generally.
            validate_resolvers(
                &ResolverSet::Single(new_resolver.clone()),
                &escrow.payees,
                escrow.buyer.as_ref(),
            )?;
            ensure_resolver_approved(&env, &new_resolver)?;

            let old_resolver = current_resolver.clone();
            escrow.resolvers = ResolverSet::Single(new_resolver.clone());
            // escrow.state is untouched by rotation, so the pre-mutation
            // state is simply the current one.
            save_escrow(&env, escrow_id, &escrow, Some(&escrow.state));

            emit_resolver_rotated(&env, escrow_id, old_resolver, new_resolver);
            Ok(())
        } else {
            // Multi-resolver escrows don't support simple rotation
            // A separate function could be added for managing multi-resolver sets
            Err(ContractError::InvalidState)
        }
    }

    /// Buyer requests a refund on a `Funded` escrow, transitioning it to
    /// `RefundRequested` pending seller approval via `approve_refund`.
    /// Reverts with `NotAuthorizedBuyer` if `caller` is not the buyer, or
    /// `InvalidStateTransition` if the escrow is not `Funded`. Emits
    /// `refund_requested`.
    pub fn request_refund(env: Env, caller: Address, escrow_id: u64) -> Result<(), ContractError> {
        auth!(caller);
        ensure_action_not_paused(&env, Symbol::new(&env, "request_refund"))?;
        crate::internal::ensure_not_expired(&env, escrow_id)?;
        let mut escrow = load_escrow(&env, escrow_id)?;

        let buyer = escrow
            .buyer
            .clone()
            .ok_or(ContractError::EscrowHasNoBuyer)?;
        if caller != buyer {
            return Err(ContractError::NotAuthorizedBuyer);
        }

        if escrow.state != EscrowState::Funded {
            return Err(terminal_state_error(
                &escrow.state,
                ContractError::InvalidStateTransition,
            ));
        }

        let prev_state = escrow.state.clone();
        escrow.state = EscrowState::RefundRequested;
        let transition_index = save_escrow(&env, escrow_id, &escrow, Some(&prev_state))
            .ok_or(ContractError::InvalidStateTransition)?;

        // Build basket_tokens event data if this is a basket escrow
        let basket_tokens = load_basket_tokens(&env, escrow_id)?;
        let basket_event_data = if basket_tokens.len() > 1 {
            let mut tuples = soroban_sdk::Vec::new(&env);
            for i in 0..basket_tokens.len() {
                let entry = basket_tokens
                    .get(i)
                    .ok_or(ContractError::IndexOutOfBounds)?;
                tuples.push_back((entry.token, entry.amount));
            }
            Some(tuples)
        } else {
            None
        };

        emit_refund_requested(
            &env,
            escrow_id,
            transition_index,
            caller,
            prev_state,
            crate::EscrowState::RefundRequested,
            basket_event_data,
        );
        Ok(())
    }

    /// Primary payee (`payees[0]`) approves a pending refund request,
    /// transferring the full amount (and any basket tokens) back to the buyer.
    /// Secondary payees cannot approve, since a refund forfeits the primary
    /// seller's share as well as their own. Reverts with `NotAuthorizedSeller`
    /// if `caller` is not the primary payee, or `InvalidStateTransition` if the
    /// escrow is not `RefundRequested`. Transitions the escrow to `Refunded`.
    /// Emits `refund_approved`.
    pub fn approve_refund(env: Env, caller: Address, escrow_id: u64) -> Result<(), ContractError> {
        auth!(caller);
        ensure_action_not_paused(&env, Symbol::new(&env, "approve_refund"))?;
        crate::internal::ensure_not_expired(&env, escrow_id)?;
        let mut escrow = load_escrow(&env, escrow_id)?;

        let primary_payee = escrow
            .payees
            .inner
            .get(0)
            .ok_or(ContractError::IndexOutOfBounds)?
            .address;
        if caller != primary_payee {
            return Err(ContractError::NotAuthorizedSeller);
        }

        if escrow.state != EscrowState::RefundRequested {
            return Err(terminal_state_error(
                &escrow.state,
                ContractError::InvalidStateTransition,
            ));
        }

        let buyer = escrow
            .buyer
            .clone()
            .ok_or(ContractError::EscrowHasNoBuyer)?;

        let prev_state = escrow.state.clone();
        escrow.state = EscrowState::Refunded;
        let transition_index = save_escrow(&env, escrow_id, &escrow, Some(&prev_state))
            .ok_or(ContractError::InvalidStateTransition)?;
        record_escrow_refunded(&env, escrow_id)?;

        // ── INTERACTIONS (external token transfers) ──
        payout(&env, &escrow.token, &buyer, escrow.amount);
        payout_basket_tokens(&env, escrow_id, &buyer, None)?;

        emit_refund_approved(
            &env,
            escrow_id,
            transition_index,
            caller,
            prev_state,
            crate::EscrowState::Refunded,
        );
        Ok(())
    }

    /// Creates multiple single-token escrows for `seller` in one call, each
    /// described by an `EscrowInput`. Returns the created escrow IDs in the
    /// same order as the input `escrows`. Each escrow still starts in
    /// `Pending` state and must be funded individually via `fund_escrow`.
    /// Every input carries its own `resolver_fee_bps` (issue #911), validated
    /// with the same cap as `create_escrow`, so batch-created escrows can use
    /// compensated resolvers.
    pub fn batch_create_escrow(
        env: Env,
        seller: Address,
        escrows: Vec<EscrowInput>,
    ) -> Result<Vec<u64>, ContractError> {
        auth!(seller);
        ensure_action_not_paused(&env, Symbol::new(&env, "batch_create_escrow"))?;

        let mut seen_notes: Vec<String> = Vec::new(&env);
        for input in escrows.iter() {
            if input.notes.is_empty() {
                continue;
            }
            for i in 0..seen_notes.len() {
                if let Some(existing) = seen_notes.get(i) {
                    if existing == input.notes {
                        return Err(ContractError::DuplicateNotes);
                    }
                }
            }
            seen_notes.push_back(input.notes.clone());
        }

        let mut escrow_ids = Vec::new(&env);
        for input in escrows {
            let mut payees = Vec::new(&env);
            payees.push_back(Payee {
                address: seller.clone(),
                bps: 10_000,
            });
            let id = create_escrow_internal(
                &env,
                BoundedPayees { inner: payees },
                input.buyer,
                input.resolver,
                input.token,
                input.amount,
                input.fee_bps,
                input.resolver_fee_bps,
                input.shipping_window,
                input.notes,
                None,
                0,
            )?;
            escrow_ids.push_back(id);
        }

        Ok(escrow_ids)
    }

    /// Executes a batch of contract calls in sequence, returning each call's
    /// result in the same order as `calls`. Supports a fixed allowlist of
    /// entry points (`initialize`, `pause_contract`, `unpause_contract`,
    /// `create_escrow`, `create_basket_escrow`,
    /// `create_basket_escrow_multi`, `create_basket_escrow_fallback`,
    /// `fund_escrow`, `fund_basket_escrow`, `mark_shipped`, `confirm_delivery`,
    /// `raise_dispute`, `resolve_dispute`, `auto_release`, `get_escrow`,
    /// `get_dispute`, `get_fee_config`, `set_arbitration_fee`,
    /// `get_arbitration_fee`, `rotate_resolver`, `cancel_escrow`); any other
    /// `function` name reverts the entire call with `NotAuthorized`, and a
    /// missing or undecodable argument reverts with `InvalidMulticallArg`.
    /// Authorization for each sub-call is enforced exactly as if it were
    /// called directly. Reverts with `ContractPaused` if the contract is
    /// paused, and with `MulticallBatchTooLarge` when the batch exceeds
    /// `MAX_MULTICALL_BATCH_SIZE` — an unbounded batch could otherwise be used
    /// to exhaust the transaction's instruction or read/write limits and abort
    /// midway.
    // `s_get_*` / `s_set_*` pairs mirror the public function names they match.
    #[allow(clippy::similar_names)]
    pub fn multicall(env: Env, calls: Vec<ContractCall>) -> Result<Vec<Val>, ContractError> {
        ensure_action_not_paused(&env, Symbol::new(&env, "multicall"))?;
        if calls.len() > crate::MAX_MULTICALL_BATCH_SIZE {
            return Err(ContractError::MulticallBatchTooLarge);
        }
        let mut results = Vec::new(&env);

        let s_initialize = Symbol::new(&env, "initialize");
        let s_pause_contract = Symbol::new(&env, "pause_contract");
        let s_unpause_contract = Symbol::new(&env, "unpause_contract");
        let s_create_escrow = Symbol::new(&env, "create_escrow");
        let s_create_basket_escrow = Symbol::new(&env, "create_basket_escrow");
        let s_create_basket_escrow_multi = Symbol::new(&env, "create_basket_escrow_multi");
        let s_create_basket_escrow_fallback = Symbol::new(&env, "create_basket_escrow_fallback");
        let s_fund_escrow = Symbol::new(&env, "fund_escrow");
        let s_fund_basket_escrow = Symbol::new(&env, "fund_basket_escrow");
        let s_mark_shipped = Symbol::new(&env, "mark_shipped");
        let s_confirm_delivery = Symbol::new(&env, "confirm_delivery");
        let s_raise_dispute = Symbol::new(&env, "raise_dispute");
        let s_resolve_dispute = Symbol::new(&env, "resolve_dispute");
        let s_auto_release = Symbol::new(&env, "auto_release");
        let s_get_escrow = Symbol::new(&env, "get_escrow");
        let s_get_dispute = Symbol::new(&env, "get_dispute");
        let s_get_fee_config = Symbol::new(&env, "get_fee_config");
        let s_set_arbitration_fee = Symbol::new(&env, "set_arbitration_fee");
        let s_get_arbitration_fee = Symbol::new(&env, "get_arbitration_fee");
        let s_rotate_resolver = Symbol::new(&env, "rotate_resolver");
        let s_cancel_escrow = Symbol::new(&env, "cancel_escrow");

        for call in calls {
            let res_val: Val = if call.function == s_fund_escrow {
                dispatch_fund_escrow(&env, &call.args)?
            } else if call.function == s_get_escrow {
                dispatch_get_escrow(&env, &call.args)?
            } else if call.function == s_mark_shipped {
                dispatch_mark_shipped(&env, &call.args)?
            } else if call.function == s_confirm_delivery {
                dispatch_confirm_delivery(&env, &call.args)?
            } else if call.function == s_raise_dispute {
                dispatch_raise_dispute(&env, &call.args)?
            } else if call.function == s_resolve_dispute {
                dispatch_resolve_dispute(&env, &call.args)?
            } else if call.function == s_auto_release {
                dispatch_auto_release(&env, &call.args)?
            } else if call.function == s_cancel_escrow {
                dispatch_cancel_escrow(&env, &call.args)?
            } else if call.function == s_rotate_resolver {
                dispatch_rotate_resolver(&env, &call.args)?
            } else if call.function == s_initialize {
                dispatch_initialize(&env, &call.args)?
            } else if call.function == s_pause_contract {
                dispatch_pause_contract(&env, &call.args)?
            } else if call.function == s_unpause_contract {
                dispatch_unpause_contract(&env, &call.args)?
            } else if call.function == s_get_dispute {
                dispatch_get_dispute(&env, &call.args)?
            } else if call.function == s_get_fee_config {
                dispatch_get_fee_config(&env, &call.args)?
            } else if call.function == s_set_arbitration_fee {
                dispatch_set_arbitration_fee(&env, &call.args)?
            } else if call.function == s_get_arbitration_fee {
                dispatch_get_arbitration_fee(&env, &call.args)
            } else if call.function == s_create_escrow {
                dispatch_create_escrow(&env, &call.args)?
            } else if call.function == s_create_basket_escrow {
                dispatch_create_basket_escrow(&env, &call.args)?
            } else if call.function == s_create_basket_escrow_multi {
                dispatch_create_basket_escrow_multi(&env, &call.args)?
            } else if call.function == s_create_basket_escrow_fallback {
                dispatch_create_basket_escrow_fallback(&env, &call.args)?
            } else if call.function == s_fund_basket_escrow {
                dispatch_fund_basket_escrow(&env, &call.args)?
            } else {
                return Err(ContractError::NotAuthorized);
            };
            results.push_back(res_val);
        }
        Ok(results)
    }
}

fn parse_arg<T: TryFromVal<Env, Val>>(
    env: &Env,
    args: &Vec<Val>,
    idx: u32,
) -> Result<T, ContractError> {
    args.get(idx)
        .ok_or(ContractError::InvalidMulticallArg)?
        .try_into_val(env)
        .map_err(|_| ContractError::InvalidMulticallArg)
}

fn dispatch_fund_escrow(env: &Env, args: &Vec<Val>) -> Result<Val, ContractError> {
    let escrow_id: u64 = parse_arg(env, args, 0)?;
    let buyer: Address = parse_arg(env, args, 1)?;
    Escrow::fund_escrow(env.clone(), escrow_id, buyer)?;
    Ok(().into_val(env))
}

fn dispatch_get_escrow(env: &Env, args: &Vec<Val>) -> Result<Val, ContractError> {
    let escrow_id: u64 = parse_arg(env, args, 0)?;
    let res = Escrow::get_escrow(env.clone(), escrow_id)?;
    Ok(res.into_val(env))
}

fn dispatch_mark_shipped(env: &Env, args: &Vec<Val>) -> Result<Val, ContractError> {
    let caller: Address = parse_arg(env, args, 0)?;
    let escrow_id: u64 = parse_arg(env, args, 1)?;
    let tracking_id: String = parse_arg(env, args, 2)?;
    Escrow::mark_shipped(env.clone(), caller, escrow_id, tracking_id)?;
    Ok(().into_val(env))
}

fn dispatch_confirm_delivery(env: &Env, args: &Vec<Val>) -> Result<Val, ContractError> {
    let caller: Address = parse_arg(env, args, 0)?;
    let escrow_id: u64 = parse_arg(env, args, 1)?;
    // Optional third arg keeps two-arg multicall payloads working unchanged.
    let waive_shipping_window: bool = if args.len() > 2 {
        parse_arg(env, args, 2)?
    } else {
        false
    };
    Escrow::confirm_delivery(env.clone(), caller, escrow_id, waive_shipping_window)?;
    Ok(().into_val(env))
}

fn dispatch_raise_dispute(env: &Env, args: &Vec<Val>) -> Result<Val, ContractError> {
    let caller: Address = parse_arg(env, args, 0)?;
    let escrow_id: u64 = parse_arg(env, args, 1)?;
    let reason: Symbol = parse_arg(env, args, 2)?;
    let description: Bytes = parse_arg(env, args, 3)?;
    let evidence_hash: BytesN<32> = parse_arg(env, args, 4)?;
    Escrow::raise_dispute(
        env.clone(),
        caller,
        escrow_id,
        reason,
        description,
        evidence_hash,
    )?;
    Ok(().into_val(env))
}

fn dispatch_resolve_dispute(env: &Env, args: &Vec<Val>) -> Result<Val, ContractError> {
    let caller: Address = parse_arg(env, args, 0)?;
    let escrow_id: u64 = parse_arg(env, args, 1)?;
    let resolution: ResolutionType = parse_arg(env, args, 2)?;
    Escrow::resolve_dispute(env.clone(), caller, escrow_id, resolution)?;
    Ok(().into_val(env))
}

fn dispatch_auto_release(env: &Env, args: &Vec<Val>) -> Result<Val, ContractError> {
    let escrow_id: u64 = parse_arg(env, args, 0)?;
    Escrow::auto_release(env.clone(), escrow_id)?;
    Ok(().into_val(env))
}

fn dispatch_cancel_escrow(env: &Env, args: &Vec<Val>) -> Result<Val, ContractError> {
    let caller: Address = parse_arg(env, args, 0)?;
    let escrow_id: u64 = parse_arg(env, args, 1)?;
    Escrow::cancel_escrow(env.clone(), caller, escrow_id)?;
    Ok(().into_val(env))
}

fn dispatch_rotate_resolver(env: &Env, args: &Vec<Val>) -> Result<Val, ContractError> {
    let caller: Address = parse_arg(env, args, 0)?;
    let escrow_id: u64 = parse_arg(env, args, 1)?;
    let new_resolver: Address = parse_arg(env, args, 2)?;
    Escrow::rotate_resolver(env.clone(), caller, escrow_id, new_resolver)?;
    Ok(().into_val(env))
}

fn dispatch_initialize(env: &Env, args: &Vec<Val>) -> Result<Val, ContractError> {
    let admin: Address = parse_arg(env, args, 0)?;
    let fee_collector: Address = parse_arg(env, args, 1)?;
    let arbitration_fee_bps: u32 = parse_arg(env, args, 2)?;
    Escrow::initialize(env.clone(), admin, fee_collector, arbitration_fee_bps)?;
    Ok(().into_val(env))
}

fn dispatch_pause_contract(env: &Env, args: &Vec<Val>) -> Result<Val, ContractError> {
    let caller: Address = parse_arg(env, args, 0)?;
    Escrow::queue_pause_contract(env.clone(), caller)?;
    Ok(().into_val(env))
}

fn dispatch_unpause_contract(env: &Env, args: &Vec<Val>) -> Result<Val, ContractError> {
    let caller: Address = parse_arg(env, args, 0)?;
    Escrow::queue_unpause_contract(env.clone(), caller)?;
    Ok(().into_val(env))
}

fn dispatch_get_dispute(env: &Env, args: &Vec<Val>) -> Result<Val, ContractError> {
    let escrow_id: u64 = parse_arg(env, args, 0)?;
    let res = Escrow::get_dispute(env.clone(), escrow_id);
    Ok(res.into_val(env))
}

fn dispatch_get_fee_config(env: &Env, _args: &Vec<Val>) -> Result<Val, ContractError> {
    Ok(Escrow::get_fee_config(env.clone())?.into_val(env))
}

#[cfg(any(test, feature = "testutils"))]
fn dispatch_set_arbitration_fee(env: &Env, args: &Vec<Val>) -> Result<Val, ContractError> {
    let caller: Address = parse_arg(env, args, 0)?;
    let fee_bps: u32 = parse_arg(env, args, 1)?;
    Escrow::set_arbitration_fee(env.clone(), caller, fee_bps)?;
    Ok(().into_val(env))
}

#[cfg(not(any(test, feature = "testutils")))]
fn dispatch_set_arbitration_fee(_env: &Env, _args: &Vec<Val>) -> Result<Val, ContractError> {
    Err(ContractError::InvalidOperation)
}

fn dispatch_get_arbitration_fee(env: &Env, _args: &Vec<Val>) -> Val {
    Escrow::get_arbitration_fee(env.clone()).into_val(env)
}

fn dispatch_create_escrow(env: &Env, args: &Vec<Val>) -> Result<Val, ContractError> {
    let payees: Vec<Payee> = parse_arg(env, args, 0)?;
    let buyer: Option<Address> = parse_arg(env, args, 1)?;
    let resolver: Address = parse_arg(env, args, 2)?;
    let token: Address = parse_arg(env, args, 3)?;
    let amount: i128 = parse_arg(env, args, 4)?;
    let fee_bps: u32 = parse_arg(env, args, 5)?;
    let resolver_fee_bps: u32 = parse_arg(env, args, 6)?;
    let shipping_window: u64 = parse_arg(env, args, 7)?;
    let res = Escrow::create_escrow(
        env.clone(),
        payees.into_val(env),
        buyer,
        resolver,
        token,
        amount,
        fee_bps,
        resolver_fee_bps,
        shipping_window,
        None,
    )?;
    Ok(res.into_val(env))
}

/// `create_basket_escrow` argument order: seller, buyer, resolver, tokens,
/// amounts, fee_bps, shipping_window, notes, expires_at, grace_period.
fn dispatch_create_basket_escrow(env: &Env, args: &Vec<Val>) -> Result<Val, ContractError> {
    let seller: Address = parse_arg(env, args, 0)?;
    let buyer: Option<Address> = parse_arg(env, args, 1)?;
    let resolver: Address = parse_arg(env, args, 2)?;
    let tokens: Vec<Address> = parse_arg(env, args, 3)?;
    let amounts: Vec<i128> = parse_arg(env, args, 4)?;
    let fee_bps: u32 = parse_arg(env, args, 5)?;
    let shipping_window: u64 = parse_arg(env, args, 6)?;
    let notes: Option<String> = parse_arg(env, args, 7)?;
    let expires_at: Option<u64> = parse_arg(env, args, 8)?;
    let grace_period: u64 = parse_arg(env, args, 9)?;
    let res = Escrow::create_basket_escrow(
        env.clone(),
        seller,
        buyer,
        resolver,
        tokens,
        amounts,
        fee_bps,
        shipping_window,
        notes,
        expires_at,
        grace_period,
    )?;
    Ok(res.into_val(env))
}

/// `create_basket_escrow_multi` argument order: seller, buyer, resolvers,
/// threshold, primary_token, primary_amount, tokens, amounts, fee_bps,
/// resolver_fee_bps, shipping_window, notes, expires_at, grace_period.
fn dispatch_create_basket_escrow_multi(env: &Env, args: &Vec<Val>) -> Result<Val, ContractError> {
    let seller: Address = parse_arg(env, args, 0)?;
    let buyer: Option<Address> = parse_arg(env, args, 1)?;
    let resolvers: Vec<Address> = parse_arg(env, args, 2)?;
    let threshold: u32 = parse_arg(env, args, 3)?;
    let primary_token: Address = parse_arg(env, args, 4)?;
    let primary_amount: i128 = parse_arg(env, args, 5)?;
    let tokens: Vec<Address> = parse_arg(env, args, 6)?;
    let amounts: Vec<i128> = parse_arg(env, args, 7)?;
    let fee_bps: u32 = parse_arg(env, args, 8)?;
    let resolver_fee_bps: u32 = parse_arg(env, args, 9)?;
    let shipping_window: u64 = parse_arg(env, args, 10)?;
    let notes: Option<String> = parse_arg(env, args, 11)?;
    let expires_at: Option<u64> = parse_arg(env, args, 12)?;
    let grace_period: u64 = parse_arg(env, args, 13)?;
    let res = Escrow::create_basket_escrow_multi(
        env.clone(),
        seller,
        buyer,
        resolvers,
        threshold,
        primary_token,
        primary_amount,
        tokens,
        amounts,
        fee_bps,
        resolver_fee_bps,
        shipping_window,
        notes,
        expires_at,
        grace_period,
    )?;
    Ok(res.into_val(env))
}

/// `create_basket_escrow_fallback` argument order: seller, buyer,
/// primary_resolver, backup_resolver, dispute_deadline, primary_token,
/// primary_amount, tokens, amounts, fee_bps, resolver_fee_bps,
/// shipping_window, notes, expires_at, grace_period.
fn dispatch_create_basket_escrow_fallback(
    env: &Env,
    args: &Vec<Val>,
) -> Result<Val, ContractError> {
    let seller: Address = parse_arg(env, args, 0)?;
    let buyer: Option<Address> = parse_arg(env, args, 1)?;
    let primary_resolver: Address = parse_arg(env, args, 2)?;
    let backup_resolver: Address = parse_arg(env, args, 3)?;
    let dispute_deadline: u64 = parse_arg(env, args, 4)?;
    let primary_token: Address = parse_arg(env, args, 5)?;
    let primary_amount: i128 = parse_arg(env, args, 6)?;
    let tokens: Vec<Address> = parse_arg(env, args, 7)?;
    let amounts: Vec<i128> = parse_arg(env, args, 8)?;
    let fee_bps: u32 = parse_arg(env, args, 9)?;
    let resolver_fee_bps: u32 = parse_arg(env, args, 10)?;
    let shipping_window: u64 = parse_arg(env, args, 11)?;
    let notes: Option<String> = parse_arg(env, args, 12)?;
    let expires_at: Option<u64> = parse_arg(env, args, 13)?;
    let grace_period: u64 = parse_arg(env, args, 14)?;
    let res = Escrow::create_basket_escrow_fallback(
        env.clone(),
        seller,
        buyer,
        primary_resolver,
        backup_resolver,
        dispute_deadline,
        primary_token,
        primary_amount,
        tokens,
        amounts,
        fee_bps,
        resolver_fee_bps,
        shipping_window,
        notes,
        expires_at,
        grace_period,
    )?;
    Ok(res.into_val(env))
}

/// `fund_basket_escrow` argument order: escrow_id, buyer.
fn dispatch_fund_basket_escrow(env: &Env, args: &Vec<Val>) -> Result<Val, ContractError> {
    let escrow_id: u64 = parse_arg(env, args, 0)?;
    let buyer: Address = parse_arg(env, args, 1)?;
    Escrow::fund_basket_escrow(env.clone(), escrow_id, buyer)?;
    Ok(().into_val(env))
}
