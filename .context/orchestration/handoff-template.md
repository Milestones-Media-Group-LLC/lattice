# Handoff Schema

```yaml
id: "LAT-00X"
title: "Short task title"
status: "IN_PROGRESS" # BACKLOG | READY | IN_PROGRESS | REVIEW | DONE | BLOCKED
owner: "primary_agent"
depends_on: []
scope:
  - crates/lattice-graph/src/lib.rs
acceptance_criteria:
  - Concrete invariant or behavior requirement
verification:
  - working_directory: "."
    command: "task check"
    result: "pass | fail"
blockers: []
next_action: "Concrete next step"
```
