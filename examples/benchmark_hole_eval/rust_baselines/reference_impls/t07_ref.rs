// Reference Rust implementation for T07 (`reserve_margin` + `execute_margin_flow`).
// Matches the exact ABI emitted by `axiom emit-rust`.

pub type Decimal = i64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Portfolio {
    pub id: i64,
    pub available: Decimal,
    pub locked_margin: Decimal,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MarginOutcome {
    Reserved(Decimal),
    Rejected,
}

pub trait AuditLog {
    fn record_event(&mut self, account_id: i64, amount: Decimal, approved: bool);
}

pub trait RiskFeed {
    fn fetch_score(&mut self, account_id: i64) -> i64;
}

pub fn reserve_margin(p: Portfolio, margin: Decimal, risk_score: i64) -> Option<Portfolio> {
    if margin <= 0
        || risk_score >= 80
        || (p.locked_margin + margin) * 2 > p.available + p.locked_margin
    {
        None
    } else {
        Some(Portfolio {
            id: p.id,
            available: p.available - margin,
            locked_margin: p.locked_margin + margin,
        })
    }
}

pub fn execute_margin_flow(
    p: Portfolio,
    margin: Decimal,
    audit_log: &mut impl AuditLog,
    risk_feed: &mut impl RiskFeed,
) -> MarginOutcome {
    let raw_score = risk_feed.fetch_score(p.id);
    let clamped_score = if !(0..=100).contains(&raw_score) {
        100
    } else {
        raw_score
    };
    let clamped_margin = if margin < 0 {
        0
    } else if margin > 1_000_000_000_000_000_i64 {
        1_000_000_000_000_000_i64
    } else {
        margin
    };
    match reserve_margin(p, clamped_margin, clamped_score) {
        Some(next) => {
            audit_log.record_event(p.id, clamped_margin, true);
            MarginOutcome::Reserved(next.locked_margin)
        }
        None => {
            audit_log.record_event(p.id, clamped_margin, false);
            MarginOutcome::Rejected
        }
    }
}
