import com.acme.Currency

class OrderItem(val sku: String, val unitCents: Long, val qty: Long)

class OrderSummary(val subtotalCents: Long, val discountCents: Long, val totalCents: Long)

fun applyDiscount(subtotal: Long, vip: Boolean): Long {
    if (vip && subtotal >= 10000L) {
        return subtotal / 10L
    }
    if (subtotal >= 25000L) {
        return subtotal / 20L
    }
    return 0L
}

fun computeSubtotal(items: List<OrderItem>): Long {
    var sum = 0L
    for (item in items) {
        if (item.qty > 0L && item.unitCents > 0L) {
            sum += item.unitCents * item.qty
        }
    }
    return sum
}

fun validateOrder(items: List<OrderItem>): Boolean {
    return items.isNotEmpty() && items.all { it.qty > 0L && it.unitCents >= 0L }
}

fun submitOrder(items: List<OrderItem>, vip: Boolean): OrderSummary? {
    if (!validateOrder(items)) {
        return null
    }
    val subtotal = computeSubtotal(items)
    val discount = applyDiscount(subtotal, vip)
    return OrderSummary(subtotal, discount, subtotal - discount)
}

// ================================================
fun legacyReconcile(a: Long, b: Long, c: Long, d: Long, e: Long, f: Long): Long {
    try { return a + b + c + d + e + f } catch (err: Exception) {}
    return 0L
}
