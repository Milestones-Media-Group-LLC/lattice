package ledger

import "fmt"

type OrderItem struct {
	Sku       string
	UnitCents int64
	Qty       int64
}

type OrderSummary struct {
	SubtotalCents int64
	DiscountCents int64
	TotalCents    int64
}

func applyDiscount(subtotal int64, vip bool) int64 {
	if vip && subtotal >= 10000 {
		return subtotal / 10
	}
	if subtotal >= 25000 {
		return subtotal / 20
	}
	return 0
}

func computeSubtotal(items []OrderItem) int64 {
	var sum int64
	for _, item := range items {
		if item.Qty > 0 && item.UnitCents > 0 {
			sum += item.UnitCents * item.Qty
		}
	}
	return sum
}

func validateOrder(items []OrderItem) bool {
	if len(items) == 0 {
		return false
	}
	for _, item := range items {
		if item.Qty <= 0 || item.UnitCents < 0 {
			return false
		}
	}
	return true
}

func submitOrder(items []OrderItem, vip bool) (*OrderSummary, error) {
	if !validateOrder(items) {
		return nil, fmt.Errorf("invalid order")
	}
	subtotal := computeSubtotal(items)
	discount := applyDiscount(subtotal, vip)
	return &OrderSummary{
		SubtotalCents: subtotal,
		DiscountCents: discount,
		TotalCents:    subtotal - discount,
	}, nil
}

// ================================================
func legacyReconcile(a int64, b int64, c int64, d int64, e int64, f int64) int64 {
	return a + b + c + d + e + f
}
