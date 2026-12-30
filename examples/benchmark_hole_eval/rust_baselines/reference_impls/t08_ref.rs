// Reference Rust implementation for T08 (6-function 3-layer DAG).
// Matches the exact ABI emitted by `axiom emit-rust`.

pub type Decimal = i64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CustomerTier {
    Standard,
    Vip,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OrderError {
    QuotaExceeded,
    InsufficientBalance,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrderRecord {
    pub order_id: i64,
    pub subtotal: Decimal,
    pub tier: CustomerTier,
    pub used_today: i64,
    pub daily_quota: i64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wallet {
    pub id: i64,
    pub balance: Decimal,
}

pub fn calc_base_fee(subtotal: Decimal) -> Decimal {
    if subtotal == 0 {
        0
    } else if subtotal < 100_000_000_i64 {
        4_000_000_i64
    } else {
        subtotal / 20
    }
}

pub fn calc_vip_discount(fee: Decimal, tier: CustomerTier) -> Decimal {
    match tier {
        CustomerTier::Vip => fee / 2,
        CustomerTier::Standard => 0,
    }
}

pub fn validate_quota(used_today: i64, daily_quota: i64) -> bool {
    used_today < daily_quota
}

pub fn quote_net_charge(subtotal: Decimal, tier: CustomerTier) -> Decimal {
    let fee = calc_base_fee(subtotal);
    subtotal + fee - calc_vip_discount(fee, tier)
}

pub fn apply_order_debit(wallet: Wallet, order: OrderRecord) -> Result<Wallet, OrderError> {
    if !validate_quota(order.used_today, order.daily_quota) {
        Err(OrderError::QuotaExceeded)
    } else {
        let charge = quote_net_charge(order.subtotal, order.tier);
        if charge > wallet.balance {
            Err(OrderError::InsufficientBalance)
        } else {
            Ok(Wallet {
                id: wallet.id,
                balance: wallet.balance - charge,
            })
        }
    }
}

pub fn batch_orders_valid(wallet: Wallet, orders: Vec<OrderRecord>) -> bool {
    orders.iter().all(|o| {
        validate_quota(o.used_today, o.daily_quota)
            && quote_net_charge(o.subtotal, o.tier) <= wallet.balance
    })
}
