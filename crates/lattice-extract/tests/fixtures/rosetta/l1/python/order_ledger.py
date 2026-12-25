from dataclasses import dataclass

@dataclass
class OrderItem:
    sku: str
    unit_cents: int
    qty: int

@dataclass
class OrderSummary:
    subtotal_cents: int
    discount_cents: int
    total_cents: int

def apply_discount(subtotal: int, vip: bool) -> int:
    if vip and subtotal >= 10000:
        return subtotal // 10
    if subtotal >= 25000:
        return subtotal // 20
    return 0

def compute_subtotal(items: list[OrderItem]) -> int:
    total = 0
    for item in items:
        if item.qty > 0 and item.unit_cents > 0:
            total += item.unit_cents * item.qty
    return total

def validate_order(items: list[OrderItem]) -> bool:
    return bool(items) and all(i.qty > 0 and i.unit_cents >= 0 for i in items)

def submit_order(items: list[OrderItem], vip: bool) -> OrderSummary | None:
    if not validate_order(items):
        return None
    subtotal = compute_subtotal(items)
    discount = apply_discount(subtotal, vip)
    return OrderSummary(subtotal, discount, subtotal - discount)

# ================================================
def legacy_reconcile(a: int, b: int, c: int, d: int, e: int, f: int) -> int:
    try:
        return a + b + c + d + e + f
    except Exception:
        pass
    return 0
