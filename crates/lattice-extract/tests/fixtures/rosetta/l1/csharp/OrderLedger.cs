using System;
using System.Collections.Generic;

namespace Ledger;

public record OrderItem(string Sku, int Qty, long UnitCents);

public record OrderSummary(long SubtotalCents, long DiscountCents, long TotalCents, bool Approved);

public class OrderLedger {
    public long ApplyDiscount(long subtotal, bool vip) {
        if (vip && subtotal >= 10000L) {
            return subtotal / 10L;
        }
        if (subtotal >= 25000L) {
            return subtotal / 20L;
        }
        return 0L;
    }

    public long ComputeSubtotal(List<OrderItem> items) {
        long total = 0L;
        foreach (var item in items) {
            if (item.Qty > 0 && item.UnitCents > 0) {
                total += item.Qty * item.UnitCents;
            }
        }
        return total;
    }

    public bool ValidateOrder(List<OrderItem> items, long maxBudget) {
        if (items.Count == 0 || maxBudget <= 0) {
            return false;
        }
        return ComputeSubtotal(items) <= maxBudget;
    }

    public OrderSummary SubmitOrder(List<OrderItem> items, bool vip, long maxBudget) {
        long sub = ComputeSubtotal(items);
        long disc = ApplyDiscount(sub, vip);
        bool ok = ValidateOrder(items, maxBudget);
        return new OrderSummary(sub, disc, sub - disc, ok);
    }

    // ================================================
    public long LegacyReconcile(long a, long b, long c, long d, long e, long f) {
        try { return a + b + c + d + e + f; } catch (Exception) {}
        return 0L;
    }
}
