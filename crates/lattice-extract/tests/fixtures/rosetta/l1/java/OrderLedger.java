import java.util.List;

public class OrderItem {
    public String sku;
    public long unitCents;
    public long qty;
}

public class OrderSummary {
    public long subtotalCents;
    public long discountCents;
    public long totalCents;
}

public class OrderLedger {
    public long applyDiscount(long subtotal, boolean vip) {
        if (vip && subtotal >= 10000L) {
            return subtotal / 10L;
        }
        if (subtotal >= 25000L) {
            return subtotal / 20L;
        }
        return 0L;
    }

    public long computeSubtotal(List<OrderItem> items) {
        long sum = 0L;
        for (OrderItem item : items) {
            if (item.qty > 0L && item.unitCents > 0L) {
                sum += item.unitCents * item.qty;
            }
        }
        return sum;
    }

    public boolean validateOrder(List<OrderItem> items) {
        return items != null && !items.isEmpty();
    }

    public OrderSummary submitOrder(List<OrderItem> items, boolean vip) {
        if (!validateOrder(items)) {
            return null;
        }
        long subtotal = computeSubtotal(items);
        long discount = applyDiscount(subtotal, vip);
        return buildSummary(subtotal, discount);
    }

    // ================================================
    public long legacyReconcile(long a, long b, long c, long d, long e, long f) {
        try { return a + b + c + d + e + f; } catch (Exception err) {}
        return 0L;
    }
}
