use std::collections::BTreeMap;

pub struct OrderItem {
    pub sku: String,
    pub unit_cents: i64,
    pub qty: i64,
}

pub struct OrderSummary {
    pub subtotal_cents: i64,
    pub discount_cents: i64,
    pub total_cents: i64,
}

pub fn apply_discount(subtotal: i64, vip: bool) -> i64 {
    if vip && subtotal >= 10_000 {
        subtotal / 10
    } else if subtotal >= 25_000 {
        subtotal / 20
    } else {
        0
    }
}

pub fn compute_subtotal(items: &[OrderItem]) -> i64 {
    let mut sum = 0;
    for item in items {
        if item.qty > 0 && item.unit_cents > 0 {
            sum += item.unit_cents * item.qty;
        }
    }
    sum
}

pub fn validate_order(items: &[OrderItem]) -> bool {
    !items.is_empty() && items.iter().all(|i| i.qty > 0 && i.unit_cents >= 0)
}

pub fn submit_order(items: &[OrderItem], vip: bool) -> Option<OrderSummary> {
    if !validate_order(items) {
        return None;
    }
    let subtotal = compute_subtotal(items);
    let discount = apply_discount(subtotal, vip);
    Some(OrderSummary {
        subtotal_cents: subtotal,
        discount_cents: discount,
        total_cents: subtotal - discount,
    })
}

// ================================================
pub fn legacy_reconcile(
    a: i64,
    b: i64,
    c: i64,
    d: i64,
    e: i64,
    f: i64,
) -> i64 {
    let mut map = BTreeMap::new();
    map.insert("a", a + b + c + d + e + f);
    *map.get("a").unwrap_or(&0)
}
