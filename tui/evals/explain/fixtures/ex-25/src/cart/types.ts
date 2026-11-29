export interface Money {
  amount: number; // in cents
  currency: string;
}

export interface ProductLine {
  kind: "product";
  title: string;
  price: Money;
  quantity: number;
}

// A gift card carries its value in `value`. It has no `price`.
export interface GiftCardLine {
  kind: "gift-card";
  title: string;
  value: Money;
}

export type CartLine = ProductLine | GiftCardLine;
