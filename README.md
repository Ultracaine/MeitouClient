# Ultracaine/MeitouClient

Форк [VlcekM/MeitouClient](https://github.com/VlcekM/MeitouClient) — C#/.NET 11 перереализации движка Kenshi, которая запускает оригинальный контент, моды и сейвы без изменений.

## Что делает наш проект

Мы не переписываем игру, а ускоряем её горячие пути, не меняя поведения:

- **Native accelerator** (`native/meitou_perf`, Rust `cdylib`): DDS decode (BC1/BC2/BC3/BC4/BC5/RxGB/uncompressed) и foliage group cull — операция-в-операцию транскрипции managed кода, bit-identical результаты. Без DLL игра работает на managed fallback.
- **SIMD**: только на x86-64, с runtime detection (AVX2 gather, SSE3 shuffle, SSE2 batch по 4 сферам). Базовая линия — `x86-64-v3`; на других архитектурах scalar код, ничего не хуже.
- **Particles**: оптимизация hot paths в managed коде (кэш exclusion masks, fast path `Collect`, precomputed frustum lengths) — результаты и determinism сохранены.

## Цель

Быстрее рендер-поток и загрузка текстур при том же поведении игры: те же кадры, те же сейвы, те же моды. Форк живёт как rebase на `upstream/master`; релизы зеркалят upstream-нумерацию: `v<base>-rs-x86-64v3` (prerelease, только `Meitou.Game` + `meitou_perf.dll`).

## Где смотреть

- Спецификации форка: [openspec/](openspec/) (`project.md`, `specs/`, `changes/`).
- Поддержка и состояние: [docs/fork.md](docs/fork.md).
- Native-контракт: [docs/perf-native.md](docs/perf-native.md).
- Синк: `scripts/sync-upstream.ps1`; релиз: `scripts/build-fork-release.ps1` (или CI `fork-release.yml`).

Ассеты игры не поставляются: нужен легальный установленный Kenshi (`KENSHI_PATH`). Лицензия — GPL-3.0-or-later.
