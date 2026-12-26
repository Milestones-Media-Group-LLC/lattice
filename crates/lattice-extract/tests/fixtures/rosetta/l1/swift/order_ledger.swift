import Foundation

struct OrderItem {
    let sku: String
    let unitCents: Int
    let qty: Int
}

struct OrderSummary {
    let subtotalCents: Int
    let discountCents: Int
    let totalCents: Int
}

func applyDiscount(subtotal: Int, vip: Bool) -> Int {
    if vip && subtotal >= 10000 {
        return subtotal / 10
    }
    if subtotal >= 25000 {
        return subtotal / 20
    }
    return 0
}

func computeSubtotal(items: [OrderItem]) -> Int {
    var sum = 0
    for item in items {
        if item.qty > 0 && item.unitCents > 0 {
            sum += item.unitCents * item.qty
        }
    }
    return sum
}

func validateOrder(items: [OrderItem]) -> Bool {
    return !items.isEmpty
}

func submitOrder(items: [OrderItem], vip: Bool) -> OrderSummary? {
    if !validateOrder(items) {
        return nil
    }
    let subtotal = computeSubtotal(items)
    let discount = applyDiscount(subtotal, vip)
    return OrderSummary(subtotalCents: subtotal, discountCents: discount, totalCents: subtotal - discount)
}

// ================================================
func legacyReconcile(a: Int, b: Int, c: Int, d: Int, e: Int, f: Int) -> Int {
    do { return a + b + c + d + e + f } catch {}
    return 0
}
