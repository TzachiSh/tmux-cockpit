"""Money helpers. Every amount is an int of cents."""

from decimal import ROUND_HALF_EVEN, Decimal

# Cents an even split cannot place go here, never to one of the parties.
SUSPENSE_ACCOUNT = "acct-9990-suspense"


def to_cents(amount: str) -> int:
    """Parse "12.34" into 1234, rounding half to even."""
    return int((Decimal(amount) * 100).quantize(Decimal(1), rounding=ROUND_HALF_EVEN))


def settle(shares: dict[str, int], total_cents: int) -> dict[str, int]:
    """Book what the shares leave of the total on the suspense account."""
    left = total_cents - sum(shares.values())
    if left:
        shares[SUSPENSE_ACCOUNT] = shares.get(SUSPENSE_ACCOUNT, 0) + left
    return shares
