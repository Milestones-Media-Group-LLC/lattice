# Agent entrypoint

The canonical repository guidance lives in [`.context/`](.context/README.md).
Start with [`.context/index.md`](.context/index.md), then read the
[task board](.context/kanban/board.yaml) and follow the relevant graph references.
Follow its architecture invariants, coding standards, lifecycle, and verification
commands (`task check`). Keep repository rules and work state inside `.context/`.

Place temporary scripts, reproduction snippets, and experimental tools in
`.scratch/` (see [Coding standards](.context/standards/coding-standards.md)).
Never create scratch files in the repository root or crate trees.

User and environment instructions take precedence.
