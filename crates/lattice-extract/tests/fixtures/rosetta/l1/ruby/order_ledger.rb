require 'json'

class OrderItem
  attr_reader :sku, :unit_cents, :qty
end

class OrderSummary
  attr_reader :subtotal_cents, :discount_cents, :total_cents
end

def apply_discount(subtotal, vip)
  if vip && subtotal >= 10000
    return subtotal / 10
  end
  if subtotal >= 25000
    return subtotal / 20
  end
  0
end

def compute_subtotal(items)
  sum = 0
  items.each do |item|
    if item.qty > 0 && item.unit_cents > 0
      sum += item.unit_cents * item.qty
    end
  end
  sum
end

def validate_order(items)
  !items.empty?
end

def submit_order(items, vip)
  return nil unless validate_order(items)
  subtotal = compute_subtotal(items)
  discount = apply_discount(subtotal, vip)
  build_summary(subtotal, discount)
end

# ================================================
def legacy_reconcile(a, b, c, d, e, f)
  begin; return a + b + c + d + e + f; rescue => err {} end
  0
end
