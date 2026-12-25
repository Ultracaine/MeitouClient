# OpenSpec (fork)

Spec-driven layer for the `Ultracaine/MeitouClient` fork. The upstream
(`VlcekM/MeitouClient`) has no `openspec/`; this one is fork-only.

Format:

- `project.md` — project context, goals and invariants. Source of truth
  for "why".
- `specs/<capability>/spec.md` — living requirements. Each requirement
  uses `SHALL` and one or more scenarios (`WHEN` / `THEN`).
- `changes/<id>/proposal.md` + `tasks.md` — one proposed change, with
  unchecked tasks until implemented. Implemented changes are folded into
  `specs/` and the change folder is removed.

Rules:

- A requirement states behaviour, not implementation. Implementation
  details live in `docs/perf-native.md`, `docs/fork.md` and the code.
- A change that touches a kernel MUST keep the bit-identical invariant
  (see `specs/native-accelerator/spec.md`).
- Sync, release and tag rules are in `specs/upstream-sync/spec.md` and
  `specs/releases/spec.md`.
