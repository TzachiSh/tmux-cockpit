import { formatPrice } from "../lib/money";
import type { CartLine } from "./types";

export function renderLine(line: CartLine): string {
  return `${line.title}  ${formatPrice(line)}`;
}

export function renderCart(lines: CartLine[]): string {
  return lines.map(renderLine).join("\n");
}
