# Tasks: next native kernel

- [ ] Measure the hotspot on the bench scene before choosing (navmesh vs A*).
- [ ] Transcribe the managed kernel operation-for-operation; add tests
      proving bit-identical results.
- [ ] Add the C ABI entry point and `NativePerf` wrapper with fallback.
- [ ] Gate SIMD on `cfg(target_arch = "x86_64")` with runtime detection.
- [ ] Fold the implemented kernel into `specs/native-accelerator/spec.md`
      and remove this change folder.
