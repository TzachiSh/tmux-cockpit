from billing.money import settle


def split_invoice(total_cents: int, parties: list[str]) -> dict[str, int]:
    """Split an invoice evenly between the parties."""
    share = total_cents // len(parties)
    shares = {party: share for party in parties}
    return settle(shares, total_cents)
