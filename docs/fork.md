# Fork briefing (Ultracaine/MeitouClient)

Самодостаточный контекст: загрузите этот файл в любой чат, чтобы продолжить работу без истории. Подробности контрактов — в `docs/perf-native.md` и `docs/bench.md`; этот файл не дублирует их, а фиксирует состояние форка и правила поддержки.

## Что это

- Upstream: `https://github.com/VlcekM/MeitouClient` (ветка `master`).
- Форк: `https://github.com/Ultracaine/MeitouClient` (ветка `master`).
- Локальный клон: `D:\Workspace\MeitouKenshi\fork` (если клон в другом месте — замените путь; структура и команды те же).
- Цель: ускорение горячих путей без изменения поведения игры. Игра — C#/.NET 11, Vulkan, GPL-3.0-or-later; ассеты игры не в репозитории, нужен легальный Kenshi (`KENSHI_PATH`).
- Токен GitHub **никогда** не пишите в этот файл, коммиты и docs: он хранится только в URL `origin` локального клона, в `GH_TOKEN`/`GITHUB_TOKEN` или в секрете `SYNC_TOKEN` форка.

## Что уже сделано

### Native accelerator (Rust)

- Крейт `native/meitou_perf` — Rust `cdylib` (`meitou_perf.dll` / `libmeitou_perf.so` / `libmeitou_perf.dylib`), C ABI в `native/meitou_perf/include/meitou_perf.h`, реализация в `native/meitou_perf/src/lib.rs`.
- C# обёртка `src/Meitou.Data/Native/NativePerf.cs`: probe один раз (`meitou_perf_version() == 1`); если DLL нет — каждый вызов тихо уходит в managed fallback, поведение не меняется.
- Kernel'ы: DDS decode (BC1/BC2/BC3/BC4/BC5/BC7/RxGB/uncompressed, все mip; BC7 — все 8 режимов, таблицы partition/anchor, p-bits), foliage group cull (`FoliageCull.CullGroup`: range/fade, frustum, `Pack`/`PackMesh`/`PackImpostor`, `NearMarked`, fog 10-элементная кодировка `FogVolumes.WriteCull`), sphere-visible batch. Bilinear batch удалён как мёртвый экспорт (нет вызывающих).
- Invariant: kernel'ы — операция-в-операцию транскрипция managed кода: integer arithmetic для DDS; IEEE float в том же порядке накопления для cull/frustum. Результаты bit-identical.
- SIMD только на `x86_64`, с runtime detection (`avx2`/`sse3`/`sse2`): AVX2 gather для colour blocks, SSE3 shuffle для channel blocks, SSE2 batch по 4 сферам. Остальные архитектуры (aarch64/NEON) — scalar код с авто-векторизацией компилятора; ничего не хуже, чем было.
- Базовая линия: `x86-64-v3` (AVX2/BMI2/FMA/LZCNT/POPCNT) только на x86-64: `native/meitou_perf/.cargo/config.toml`, `native/meitou_perf/build.ps1`, CI `RUSTFLAGS`. Проверено: `cargo test` — 10 passed при `RUSTFLAGS=-C target-cpu=x86-64-v3`.
- Commits (исходные хэши до CI-синка; после ребейса хэши меняются, сообщения сохраняются): `ad01dccc4` (accelerator), `1535b0492` (SIMD + x86-64-v3).

### Particles (managed, не native)

- Оптимизированы hot paths в `src/Meitou.Data/Particles/ParticleSim.cs` и `src/Meitou.Game/Rendering/Particles/ParticleRenderer.cs` (commit `433e76833`): кэш `Excluded` masks и `ObserverMaxInterval` в `TechniqueState`, `ParticleCount` вместо `Sum`, hoist фиксированных `SinceStartSystem` dynamics и `Scale * dt * Size` в `AffectScale`, fast path `Collect` при `ahead == 0f` и identity turn, precomputed frustum plane lengths в `CollectUnits`, scalar dot в `PartitionByDepth`/`DivisorFor`. Результаты/determinism сохранены.
- Stage 13 (`particles`) измеряется дважды за кадр (update в `PrepareWorld` + draw в `DrawPicture`); `Prepare` ждёт simulation-потока через `Sync()`. Native kernel для частиц не нужен: dedicated thread.

### Синхронизация с upstream

- Стратегия: **rebase** локальных commits на `upstream/master` (не merge), force-push. `scripts/sync-upstream.ps1`: отказывается при dirty tree, abort при конфликте, не трогает дерево. CI: `.github/workflows/upstream-sync.yml` — еженедельно (понедельник 06:00 UTC) и вручную, секрет `SYNC_TOKEN` (PAT с write доступом к форку).
- После ребейса всегда пере-проверять: `cargo test` и `dotnet build src/Meitou.Game/Meitou.Game.csproj`.

### Релизы

- Нумерация зеркалит upstream: `v<base>-rs-x86-64v3` (например `v0.48.0-rs-x86-64v3`), prerelease, никогда Latest. Notes — секция `## v<base>` из `CHANGELOG.md`, не суффиксная.
- Локально: `scripts/build-fork-release.ps1 [-BaseVersion 0.48.0] [-Token <PAT>]`. Скрипт сначала синкает upstream, строит **только** `Meitou.Game` (`dotnet publish --self-contained`) + `meitou_perf.dll` для x86-64-v3, zip, создаёт тег **до** создания release через GitHub API, asset — через `curl` на `uploads.github.com` (`Invoke-RestMethod` там не работает).
- CI: `.github/workflows/fork-release.yml` (`workflow_dispatch`) — win-x64 + linux-x64 через `tools/scripts/package-release.ps1` (инжектит `meitou_perf` для x86-64, пропускает NGX без Visual Studio).
- Опубликовано: `v0.48.0-rs-x86-64v3` и `v0.49.1-rs-x86-64v3` (win-x64, содержат `meitou_perf.dll`); теги форка — только `*-rs-x86-64v3` (upstream-теги удалены с remote и локально). Спецификации форка — `openspec/`.

### Измерения (сцена `foliage`, окно, `cpu-times 60`)

| Сборка | `particles` |
|---|---|
| Наша, с DLL | 0.98 / 0.93 / 0.88 |
| Наша, без DLL | 0.94 / 0.95 / 0.95 |
| Сток `v0.48.0` | 0.97 / 0.92 / 0.90 |
| Сток с `--mods-cfg` | 0.92 |

Вывод: регрессии нет; DLL на `particles` не влияет (stage не использует kernel'ы). Движение проверено на нашей сборке: `order move` на 100 единиц → `arrived` за 47 тиков, `pos` изменилась. Один зависший процесс (без DLL) — intermittent Vulkan `device lost` (`vkQueueSubmit`, GPU page fault `0x0`, frame 1529) в стоковой сборке; не воспроизводится на нашей/стоковой с DLL и без, вероятно driver (AMD RX 9070 XT, LLPC 26.10.2). Upstream затем внес фикс device-lost на TLAS refit (`GiScene.cs`, commit `e38ef656b`); он уже в `origin/master` форка через CI-синк, отдельная recovery не нужна.

## Как поддерживать

1. **Перед любой сборкой/релизом**: `.\scripts\sync-upstream.ps1`. Если конфликт — решить вручную, сохранив managed fallback и particle invariants; затем `git push --force origin master`.
2. **Проверка после синка**: `cargo test --manifest-path native/meitou_perf/Cargo.toml` (с `RUSTFLAGS=-C target-cpu=x86-64-v3` на x86-64) и `dotnet build src/Meitou.Game/Meitou.Game.csproj -c Release` — 0 warnings/errors. Git нужен на `PATH`: `C:\Program Files\Git\bin`; `dotnet` — `C:\Program Files\dotnet`.
3. **Локальная native-сборка**: `.\native\meitou_perf\build.ps1 [-OutputDir <dir>]` — DLL рядом с exe; без DLL игра работает, только медленнее в DDS/foliage.
4. **Релиз**: `.\scripts\build-fork-release.ps1` (или CI `fork-release.yml`). Только `Meitou.Game`; viewer/tools не меняются.
5. **Тронутые файлы**: `native/meitou_perf/**`, `src/Meitou.Data/Native/NativePerf.cs`, `src/Meitou.Data/Textures/DdsDecoder.cs`, `src/Meitou.Game/Rendering/Foliage/FoliageCull.cs`, `src/Meitou.Data/Particles/ParticleSim.cs`, `src/Meitou.Game/Rendering/Particles/ParticleRenderer.cs`, `tools/scripts/package-release.ps1`, `scripts/`, `.github/workflows/`. При upstream-изменении в них — ребаза + пере-проверка invariants.
6. **Секреты**: `SYNC_TOKEN` в настройках форка; локальный токен — только в URL `origin`/`GH_TOKEN`. Не коммитить.
7. **Тестирование**: один экземпляр игры на машине; `--control-port` только на trusted машине; `cpu-times`/`gpu-times` работают только при окне с `DebugMenu.Profiler` (в `--headless` — нет). Команды движения: `order move <x> <z> [--wait <s>]`, `observe --brief`, `follow <id>`, `tp <x> <z>`.

## Что не сделано (отложено)

- Второй native kernel: navmesh `TryStand`/`StepBody` или NavQuery A* — deferred.
- Vulkan `device-lost` recovery — не нужна отдельно: upstream-фикс TLAS refit уже в форке.
- Профилер: цвет `lamp-shadows` (stage 28) и warm остальных object pipeline variants — предложено, не утверждено.
