# Spec: particles

## Requirements

### Requirement: Deterministic hot paths

Particle hot paths SHALL preserve results and determinism: cached
`Excluded` masks and `ObserverMaxInterval` in `TechniqueState`,
hoisted fixed `SinceStartSystem` dynamics in `AffectScale`, a fast
`Collect` path when `ahead == 0f` and the turn is identity, and
precomputed frustum plane lengths in `CollectUnits`.

- Scenario: `ahead == 0f`, identity turn
  - WHEN `ParticleSim.Collect` is called with those conditions
  - THEN the fast path writes the same instances as the general path.

### Requirement: Stage 13 accounting

The profiler stage 13 (`particles`) SHALL be measured twice per frame
(update in `PrepareWorld` and draw in `DrawPicture`), and `Prepare`
SHALL wait for the previous frame's simulation thread via `Sync()`.

- Scenario: frame with active particles
  - WHEN a frame renders
  - THEN `cpu-times` reports the sum of both halves, not one.

### Requirement: No native particle kernel

Particles SHALL not use a native kernel: simulation runs on a
dedicated thread, so the native accelerator does not affect this stage.

- Scenario: `meitou_perf.dll` present or absent
  - WHEN `particles` is measured on the same scene
  - THEN the value is unchanged (measured: ~0.90-0.98 ms both ways).
