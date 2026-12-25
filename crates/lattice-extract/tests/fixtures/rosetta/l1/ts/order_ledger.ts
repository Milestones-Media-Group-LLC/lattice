import { Currency } from "./currency";

export class OrderItem {
  constructor(public sku: string, public unitCents: number, public qty: number) {}
}

export class OrderSummary {
  constructor(
    public subtotalCents: number,
    public discountCents: number,
    public totalCents: number
  ) {}
}

export function applyDiscount(subtotal: number, vip: boolean): number {
  if (vip && subtotal >= 10000) {
    return Math.floor(subtotal / 10);
  }
  if (subtotal >= 25000) {
    return Math.floor(subtotal / 20);
  }
  return 0;
}

export function computeSubtotal(items: OrderItem[]): number {
  let sum = 0;
  for (const item of items) {
    if (item.qty > 0 && item.unitCents > 0) {
      sum += item.unitCents * item.qty;
    }
  }
  return sum;
}

export function validateOrder(items: OrderItem[]): boolean {
  return items.length > 0 && items.every((i) => i.qty > 0 && i.unitCents >= 0);
}

export function submitOrder(items: OrderItem[], vip: boolean): OrderSummary | null {
  if (!validateOrder(items)) {
    return null;
  }
  const subtotal = computeSubtotal(items);
  const discount = applyDiscount(subtotal, vip);
  return new OrderSummary(subtotal, discount, subtotal - discount);
}

// ================================================
export function legacyReconcile(a: number, b: number, c: number, d: number, e: number, f: number): number {
  try {
    return a + b + c + d + e + f;
  } catch (err) {}
  return 0;
}
