# Project: Ultracaine/MeitouClient

Fork of `VlcekM/MeitouClient` (upstream `master`). The game itself is a
C#/.NET 11 reimplementation of the Kenshi engine; this fork changes only
performance hot paths. No game assets are shipped; a legal Kenshi install
is required (`KENSHI_PATH`).

## Goal

Make the render thread and texture loading faster without changing
observable behaviour: native kernels are operation-for-operation
transcriptions of the managed code, and every native call falls back to
the managed implementation when the DLL is absent or the format is
unsupported.

## Invariants

1. Bit-identical results: integer arithmetic for DDS; IEEE float
   operations in the same accumulation order for foliage cull and
   frustum tests.
2. `x86-64-v3` is the minimum baseline, on x86-64 only. Other
   architectures keep scalar code (compiler auto-vectorisation).
3. Fork branch is a rebase of local commits on `upstream/master`, never
   a merge. Force-push after a clean rebase only.
4. Releases mirror upstream numbering: `v<base>-rs-x86-64v3`, prerelease,
   never Latest. Only tags this fork published are kept; upstream tags
   are deleted from the fork remote and locally.
5. Only `Meitou.Game` is built for a release (viewer/tools have no fork
   changes).

## Sources

- `docs/fork.md` — maintenance briefing (state, measurements, commands).
- `docs/perf-native.md` — native contract and ranked candidates.
- `docs/bench.md` — bench evidence.
