import 'package:meta/meta.dart';

class OrderItem {
  const OrderItem(this.sku, this.unitCents, this.qty);
  final String sku;
  final int unitCents;
  final int qty;
}

class OrderSummary {
  const OrderSummary(this.subtotalCents, this.discountCents, this.totalCents);
  final int subtotalCents;
  final int discountCents;
  final int totalCents;
}

int applyDiscount(int subtotal, bool vip) {
  if (vip && subtotal >= 10000) {
    return subtotal ~/ 10;
  }
  if (subtotal >= 25000) {
    return subtotal ~/ 20;
  }
  return 0;
}

int computeSubtotal(List<OrderItem> items) {
  var sum = 0;
  for (final item in items) {
    if (item.qty > 0 && item.unitCents > 0) {
      sum += item.unitCents * item.qty;
    }
  }
  return sum;
}

bool validateOrder(List<OrderItem> items) {
  return items.isNotEmpty && items.every((i) => i.qty > 0 && i.unitCents >= 0);
}

OrderSummary? submitOrder(List<OrderItem> items, bool vip) {
  if (!validateOrder(items)) {
    return null;
  }
  final subtotal = computeSubtotal(items);
  final discount = applyDiscount(subtotal, vip);
  return OrderSummary(subtotal, discount, subtotal - discount);
}

// ================================================
int legacyReconcile(int a, int b, int c, int d, int e, int f) {
  try {
    return a + b + c + d + e + f;
  } catch (err) {}
  return 0;
}
