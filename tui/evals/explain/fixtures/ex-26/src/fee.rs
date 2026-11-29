//! Payment fees. Amounts are in euro cents.

/// Basis points in one percent.
pub const BPS_PER_PERCENT: u64 = 1000;

/// Basis points in the whole amount.
const BPS_WHOLE: u64 = 10_000;

/// Card payments above this many cents pay the card fee.
pub const CARD_FEE_THRESHOLD_CENTS: u64 = 10_000;

/// The card fee, 2.5%, in basis points.
pub const CARD_FEE_BPS: u64 = 25 * BPS_PER_PERCENT / 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Card,
    Transfer,
}

/// The fee in cents for a payment of `amount_cents` made with `method`.
pub fn fee_cents(method: Method, amount_cents: u64) -> u64 {
    match method {
        Method::Card if amount_cents > CARD_FEE_THRESHOLD_CENTS => {
            amount_cents * CARD_FEE_BPS / BPS_WHOLE
        }
        _ => 0,
    }
}

/// The amount the customer pays, fee included.
pub fn total_cents(method: Method, amount_cents: u64) -> u64 {
    amount_cents + fee_cents(method, amount_cents)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_fee_for_transfers() {
        assert_eq!(fee_cents(Method::Transfer, 50_000), 0);
    }

    #[test]
    fn no_fee_at_the_threshold() {
        assert_eq!(fee_cents(Method::Card, 10_000), 0);
    }

    #[test]
    fn no_fee_under_threshold() {
        assert_eq!(fee_cents(Method::Card, 4_999), 0);
    }

    #[test]
    fn card_fee_over_threshold() {
        assert_eq!(fee_cents(Method::Card, 12_000), 300);
    }

    #[test]
    fn total_includes_the_fee() {
        assert_eq!(total_cents(Method::Card, 12_000), 12_300);
    }
}
