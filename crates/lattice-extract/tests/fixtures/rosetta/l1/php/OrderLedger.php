<?php
declare(strict_types=1);

namespace Ledger;

use RuntimeException;

class OrderItem {
    public string $sku;
    public int $qty;
    public int $unitCents;
}

class OrderSummary {
    public int $subtotalCents;
    public int $discountCents;
    public int $totalCents;
    public bool $approved;
}

class OrderLedger {
    public function applyDiscount(int $subtotal, bool $vip): int {
        if ($vip && $subtotal >= 10000) {
            return intdiv($subtotal, 10);
        }
        if ($subtotal >= 25000) {
            return intdiv($subtotal, 20);
        }
        return 0;
    }

    public function computeSubtotal(array $items): int {
        $total = 0;
        foreach ($items as $item) {
            if ($item->qty > 0 && $item->unitCents > 0) {
                $total += $item->qty * $item->unitCents;
            }
        }
        return $total;
    }

    public function validateOrder(array $items, int $maxBudget): bool {
        if (count($items) === 0 || $maxBudget <= 0) {
            return false;
        }
        return $this->computeSubtotal($items) <= $maxBudget;
    }

    public function submitOrder(array $items, bool $vip, int $maxBudget): OrderSummary {
        $sub = $this->computeSubtotal($items);
        $disc = $this->applyDiscount($sub, $vip);
        $ok = $this->validateOrder($items, $maxBudget);
        $summary = new OrderSummary();
        $summary->subtotalCents = $sub;
        $summary->discountCents = $disc;
        $summary->totalCents = $sub - $disc;
        $summary->approved = $ok;
        return $summary;
    }

    // ================================================
    public function legacyReconcile(int $a, int $b, int $c, int $d, int $e, int $f): int {
        try { return $a + $b + $c + $d + $e + $f; } catch (RuntimeException $err) {}
        return 0;
    }
}
