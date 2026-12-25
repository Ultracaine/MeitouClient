# Proposal: next native kernel

Status: deferred. Do not implement until a measured hotspot justifies
it.

## Problem

The current native kernels cover DDS decode and foliage cull. The
next candidates (ranked in `docs/perf-native.md`) are:

1. Navmesh stand/slide (`MovementSystem.StepBody` → `NavmeshWalkability.TryStand`):
   per-character polygon/height probing, batched over flat arrays.
2. NavQuery A*: flat arrays + binary heap, preserving tie-breaking and
   portal rules.
3. Character bone posing (`SkeletonRig.Derive`/`WriteSkin`).
4. Shadow-cascade caster cull.

## Constraints

- Bit-identical to the managed implementation (reach/scoring,
  tie-breaking, portal rules preserved exactly).
- x86-64-v3 minimum on x86-64 only; scalar fallback elsewhere.
- Managed fallback when the DLL is absent.

## Tasks

See `tasks.md`.
