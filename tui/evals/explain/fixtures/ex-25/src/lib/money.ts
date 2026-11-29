import type { CartLine, ProductLine } from "../cart/types";

export function formatPrice(line: CartLine): string {
  const price = (line as ProductLine).price;
  return new Intl.NumberFormat("en-US", {
    style: "currency",
    currency: price.currency,
  }).format(price.amount / 100);
}
