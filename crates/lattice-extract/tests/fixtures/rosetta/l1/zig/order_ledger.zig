const std = @import("std");

pub const OrderItem = struct {
    sku: []const u8,
    qty: i64,
    unit_cents: i64,
};

pub const OrderSummary = struct {
    subtotal_cents: i64,
    discount_cents: i64,
    total_cents: i64,
    approved: bool,
};

pub fn apply_discount(subtotal: i64, vip: bool) i64 {
    if (vip and subtotal >= 10_000) {
        return @divTrunc(subtotal, 10);
    }
    if (subtotal >= 25_000) {
        return @divTrunc(subtotal, 20);
    }
    return 0;
}

pub fn compute_subtotal(items: []const OrderItem) i64 {
    var total: i64 = 0;
    for (items) |item| {
        if (item.qty > 0 and item.unit_cents > 0) {
            total += item.qty * item.unit_cents;
        }
    }
    return total;
}

pub fn validate_order(items: []const OrderItem, max_budget: i64) bool {
    if (items.len == 0 or max_budget <= 0) {
        return false;
    }
    return compute_subtotal(items) <= max_budget;
}

pub fn submit_order(items: []const OrderItem, vip: bool, max_budget: i64) OrderSummary {
    const sub = compute_subtotal(items);
    const disc = apply_discount(sub, vip);
    const ok = validate_order(items, max_budget);
    return OrderSummary{
        .subtotal_cents = sub,
        .discount_cents = disc,
        .total_cents = sub - disc,
        .approved = ok,
    };
}

// ================================================
pub fn legacy_reconcile(a: i64, b: i64, c: i64, d: i64, e: i64, f: i64) i64 {
    return a + b + c + d + e + f;
}
