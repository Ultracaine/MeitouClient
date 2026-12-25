# Native performance accelerator

`native/meitou_perf` is a Rust `cdylib` (`meitou_perf.dll` / `libmeitou_perf.so` /
`libmeitou_perf.dylib`) probed once by `Meitou.Data.Native.NativePerf`. When absent,
every call falls back to the managed implementation, so behaviour is unchanged.
Kernels transcribe the managed code operation-for-operation (integer arithmetic
for DDS, IEEE float operations in the same order for the cull), so a hit is
bit-identical. Build: `native/meitou_perf/build.ps1` (runs `cargo build --release`
and copies the DLL into `native/meitou_perf/dist/`; place it beside the game
executable). C header: `native/meitou_perf/include/meitou_perf.h`. Tests:
`cargo test --manifest-path native/meitou_perf/Cargo.toml`.

**Baseline**: builds target `x86-64-v3` (AVX2/BMI2/FMA/LZCNT/POPCNT) on
x86-64 (`RUSTFLAGS`, `build.ps1`, CI). SIMD paths are gated on
`cfg(target_arch = "x86_64")` with runtime detection and fall back to the
scalar code: AVX2 gather for colour blocks, SSE3 shuffle for channel blocks,
SSE2 across 4 spheres for the frustum batch (per-lane float order identical
to the scalar loop). Other architectures (aarch64/NEON) keep the scalar
code, which the compiler auto-vectorises — nothing is slower there.

**Upstream sync**: `scripts/sync-upstream.ps1` rebases local commits onto
`upstream/master` (VlcekM/MeitouClient) and pushes; it refuses a dirty tree
and aborts on conflict. `.github/workflows/upstream-sync.yml` runs it weekly
and on demand, using the `SYNC_TOKEN` secret (PAT with write access to the
fork).

## Kernels in use

- **DDS decode** (`DdsDecoder.Decode`): BC1/BC2/BC3/BC4/BC5/BC7/RxGB and
  uncompressed surfaces, all mip levels. BC7 (all 8 modes, partition/anchor
  tables, p-bits and index selection) is transcribed operation-for-operation
  from `Bc7.cs`; bad data still falls back to the managed decoder.
  This is a loading/streaming cost, not a per-frame cost.
- **Foliage group cull** (`FoliageCull.CullGroup`): range fade, frustum
  sphere test (normal lengths computed once per call), `Pack`/`PackMesh`/
  `PackImpostor`, `NearMarked`, and the fog test from `FogVolumes.WriteCull`.
  Output spans are sized to the group, so the managed `Array.Resize` growth
  disappears on the native path. This is the per-frame render-thread hotspot
  (`upd-foliage`, docs/bench.md).
- **Frustum sphere batch** (`meitou_sphere_visible_batch`): exposed through
  `NativePerf` for batch callers (SSE2 4-sphere path, tested); the
  single-sphere callers (`FrustumTests.SphereVisible`) stay managed, since a
  P/Invoke call would cost more than the loop. A bilinear batch export was
  removed: no caller, no SIMD.

## Audit (why these first)

Measured/bench evidence (docs/bench.md): during flights `upd-foliage` ~11%,
`shadows` ~9%, `upd-chars` ~7%, `gi` ~4% of excess. Heavy kernels are
already off-thread or GPU/parallel, so the native win is in serial
render-thread loops and scalar worker kernels, not re-parallelisation.

Ranked next candidates, not yet native:

1. **Navmesh stand/slide** (`MovementSystem.StepBody` → `NavmeshWalkability.TryStand`):
   per-character polygon/height probing; batch over flat arrays, preserving
   reach/scoring exactly. Highest per-tick simulation cost.
2. **NavQuery A***: flat arrays + binary heap behind the existing path
   service; must preserve tie-breaking and portal rules.
3. **Character bone posing** (`SkeletonRig.Derive`/`WriteSkin`): quaternion
   chains per chunk; a parallel chunk API, not serial.
4. **Shadow-cascade caster cull**: test instances once against all cascade
   planes instead of refitting per cascade.
5. **Height/bicubic sampling** (`HeightSnapshot`, `FoliageLayout` workers):
   worker throughput only.

Low value (do not native): SHA-256 (hardware-accelerated), JSON/config
(small files), PNG decode (already `StbImageSharp`), Vorbis decode
(already `NVorbis`), `SpatialGrid` queries (already vectorised), particles
(dedicated thread).
