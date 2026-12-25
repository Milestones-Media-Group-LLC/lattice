#include <vector>
#include <string>

struct OrderItem {
    std::string sku;
    long unit_cents;
    long qty;
};

struct OrderSummary {
    long subtotal_cents;
    long discount_cents;
    long total_cents;
};

long apply_discount(long subtotal, bool vip) {
    if (vip && subtotal >= 10000) {
        return subtotal / 10;
    }
    if (subtotal >= 25000) {
        return subtotal / 20;
    }
    return 0;
}

long compute_subtotal(const std::vector<OrderItem>& items) {
    long sum = 0;
    for (const auto& item : items) {
        if (item.qty > 0 && item.unit_cents > 0) {
            sum += item.unit_cents * item.qty;
        }
    }
    return sum;
}

bool validate_order(const std::vector<OrderItem>& items) {
    return !items.empty();
}

OrderSummary submit_order(const std::vector<OrderItem>& items, bool vip) {
    if (!validate_order(items)) {
        return {0, 0, 0};
    }
    long subtotal = compute_subtotal(items);
    long discount = apply_discount(subtotal, vip);
    return {subtotal, discount, subtotal - discount};
}

// ================================================
long legacy_reconcile(long a, long b, long c, long d, long e, long f) {
    try { return a + b + c + d + e + f; } catch (...) {}
    return 0;
}
