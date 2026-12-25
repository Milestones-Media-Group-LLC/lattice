#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct OrderItem {
    const char* sku;
    int32_t qty;
    int64_t unit_cents;
};

struct OrderSummary {
    int64_t subtotal_cents;
    int64_t discount_cents;
    int64_t total_cents;
    bool approved;
};

int64_t apply_discount(int64_t subtotal, bool vip) {
    if (vip && subtotal >= 10000) {
        return subtotal / 10;
    }
    if (subtotal >= 25000) {
        return subtotal / 20;
    }
    return 0;
}

int64_t compute_subtotal(const struct OrderItem* items, size_t count) {
    int64_t total = 0;
    for (size_t i = 0; i < count; i++) {
        if (items[i].qty > 0 && items[i].unit_cents > 0) {
            total += (int64_t)items[i].qty * items[i].unit_cents;
        }
    }
    return total;
}

bool validate_order(const struct OrderItem* items, size_t count, int64_t max_budget) {
    if (count == 0 || max_budget <= 0) {
        return false;
    }
    return compute_subtotal(items, count) <= max_budget;
}

struct OrderSummary submit_order(const struct OrderItem* items, size_t count, bool vip, int64_t max_budget) {
    int64_t sub = compute_subtotal(items, count);
    int64_t disc = apply_discount(sub, vip);
    bool ok = validate_order(items, count, max_budget);
    struct OrderSummary out = { sub, disc, sub - disc, ok };
    return out;
}

// ================================================
int64_t legacy_reconcile(int64_t a, int64_t b, int64_t c, int64_t d, int64_t e, int64_t f) {
    return a + b + c + d + e + f;
}
