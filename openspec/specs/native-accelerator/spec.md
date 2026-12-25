# Spec: native accelerator

## Requirements

### Requirement: Optional native kernels

The system SHALL probe `meitou_perf` once (`meitou_perf_version() == 1`)
and, when absent or failing, fall back to the managed implementation
without changing behaviour.

- Scenario: DLL missing
  - WHEN the game starts without `meitou_perf.dll` beside the exe
  - THEN every native call is a no-op and managed code runs.

### Requirement: DDS decode

The system SHALL decode BC1/BC2/BC3/BC4/BC5/BC7/RxGB and uncompressed DDS
surfaces natively, all mip levels, with integer arithmetic only. BC7 SHALL
use all 8 modes, partition/anchor tables, p-bits and index selection, as
transcribed from `Bc7.cs`.

- Scenario: BC7 surface
  - WHEN `DdsDecoder.Decode` is called with `Bc7`
  - THEN the native decode runs and, on bad data, falls back to managed `Bc7`.

### Requirement: Foliage group cull

The system SHALL cull a foliage group natively (range fade, frustum
sphere test, `Pack`/`PackMesh`/`PackImpostor`, `NearMarked`, fog test)
with IEEE float operations in the same order as the managed loop, into
caller-sized output spans.

- Scenario: native hit
  - WHEN `FoliageCull.CullGroup` has a usable library
  - THEN counts and matrices match the managed loop exactly.

### Requirement: SIMD baseline

On x86-64 the build SHALL target `x86-64-v3` (AVX2/BMI2/FMA/LZCNT/
POPCNT). SIMD paths SHALL be gated on `cfg(target_arch = "x86_64")`
with runtime detection and fall back to scalar code. Other
architectures SHALL keep scalar code.

- Scenario: CPU without AVX2
  - WHEN runtime detection finds no AVX2
  - THEN the scalar DDS path runs with identical results.

### Requirement: Frustum sphere batch

The system SHALL provide a batch sphere-visible test (SSE2, 4 spheres
per lane) whose per-lane dot accumulation order matches the scalar loop.
Single-sphere callers SHALL stay managed.

- Scenario: batch of 4 spheres
  - WHEN `meitou_sphere_visible_batch` runs on x86-64
  - THEN each lane's result equals the scalar test.

## Deferred

- Second native kernel (navmesh `TryStand`/`StepBody` or NavQuery A*).
