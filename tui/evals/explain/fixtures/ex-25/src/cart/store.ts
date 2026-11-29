import type { IncomingMessage } from "node:http";
import type { CartLine } from "./types";

const carts = new Map<string, CartLine[]>();

export async function loadCart(req: IncomingMessage): Promise<CartLine[]> {
  const id = req.headers["x-cart-id"];
  return typeof id === "string" ? (carts.get(id) ?? []) : [];
}

export function saveCart(id: string, lines: CartLine[]): void {
  carts.set(id, lines);
}
