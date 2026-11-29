# Guarded Kanban Lifecycle

[`.context/kanban/board.yaml`](../kanban/board.yaml) is the authoritative task state and session continuity record for `lattice`.

```text
BACKLOG ──► READY ──► IN_PROGRESS ──► REVIEW ──► DONE
  │           │            │            │
  └───────────┴────────────┴────────────┴──► BLOCKED
```

## Definition of Done (`DoD`)
- `task check` passes cleanly (`fmt`, `test` with `-D warnings`, `verify:context`, `dogfood`).
- Verification commands and exact results are recorded on the corresponding card in [board.yaml](../kanban/board.yaml).
