#ifndef LEDGER_C_HEADER_H
#define LEDGER_C_HEADER_H
#include <stdint.h>
#include <stddef.h>

typedef struct {
    int64_t total_cents;
    size_t count;
} ledger_totals_t;

int64_t ledger_compute(const ledger_totals_t* t);
#endif
