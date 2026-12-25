#!/usr/bin/env bash
set -euo pipefail
source ./common_math.sh

function apply_discount(subtotal, vip) {
    if [[ "$vip" == "true" && "$subtotal" -ge 10000 ]]; then
        echo $((subtotal / 10))
        return 0
    fi
    if [[ "$subtotal" -ge 25000 ]]; then
        echo $((subtotal / 20))
        return 0
    fi
    echo 0
}

function compute_subtotal(qty, unit_cents) {
    if [[ "$qty" -gt 0 && "$unit_cents" -gt 0 ]]; then
        echo $((qty * unit_cents))
    else
        echo 0
    fi
}

function validate_order(subtotal, max_budget) {
    if [[ "$max_budget" -le 0 ]]; then
        return 1
    fi
    [[ "$subtotal" -le "$max_budget" ]]
}

function submit_order(qty, unit_cents, vip, max_budget) {
    local sub
    sub=$(compute_subtotal "$qty" "$unit_cents")
    local disc
    disc=$(apply_discount "$sub" "$vip")
    validate_order "$sub" "$max_budget"
    echo "$((sub - disc))"
}

# ================================================
function legacy_reconcile(a, b, c, d, e, f) {
    echo $((a + b + c + d + e + f))
}
