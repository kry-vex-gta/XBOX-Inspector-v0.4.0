# Upstream integration — Stage 1

Дата фиксации: 2026-12-02

## Политика

Текущий каталог не является Git checkout. Пять upstream-источников проверены по
ветке `main` и commit SHA зафиксированы в
[`UPSTREAM-MANIFEST.json`](UPSTREAM-MANIFEST.json). Полные деревья внешних
приложений в workspace не копируются: в движок попадают только адаптированные
engine-core контракты. `package-gate` остаётся deny-by-default, а каталог
целевой игры не изменяется.

## Что реально добавлено

### `xbs-render`

- `profile.rs` — аппаратно-нейтральные `GpuProfile` и `RuntimePolicy`;
- `unified_memory.rs` — `MemoryPage`, `PageState`, `DirtyPageSet`,
  `UploadBatch` и проверяемые upload ranges;
- `descriptor_pool.rs` — generation-checked descriptor handles с явными
  ошибками exhaustion/double-free/stale-handle;
- `pso_queue.rs` — deduplicating `PsoWaitQueue`, сохраняющий все payloads для
  одного PSO key и не теряющий draw при ожидании pipeline.

### `uee-d3d12`

- `FrameContext` теперь владеет общей runtime policy, upload budget, dirty-page
  set, deduplicating `PsoWaitQueue` и состоянием оконного Present-пути;
- `CommandQueue` получил совместимые методы
  `completed_submission`/`wait_submission` и alias `GpuQueue`;
- старый локальный `PsoQueue` сохранён как совместимый публичный тип для
  существующих вызывающих сторон, но фактический `FrameContext` использует
  общий `xbs-render::PsoWaitQueue`; `CommandQueue`, residency и offscreen
  renderer сохранены, чтобы не регрессировать рабочий D3D12 proof.

## Mapping upstream → local

| Источник | Выбранное направление | Локальный контракт |
|---|---|---|
| `VIctory-xmem` | card pool, GPU VM, page/queue/pipeline policy | `unified_memory`, `residency`, `pso_queue` |
| `mandy` | D3D12 descriptor/frame/fence/pipeline topology | `descriptor_pool`, `FrameContext`, `GpuQueue` |
| `ReVIctory` | descriptor/frame/pipeline/queue lifetime diagnostics | `profile`, `descriptor_pool`, `unified_memory` |
| `Leila` | pipeline retention/preload/cache invalidation policy | `pso_queue`, runtime diagnostics |
| `victory-amd` | profile-neutral frame pacing, VRAM and descriptor policies | `GpuProfile`, `RuntimePolicy`, `unified_memory` |

## Проверки

```text
cargo check --workspace --locked --offline       PASS
cargo test --workspace --locked --offline        PASS
cargo clippy -p xbs-render --all-targets --locked --offline -- -D warnings  PASS
cargo build --release --locked --offline         PASS
```

Текущий workspace содержит старые warnings в `xbs-shim`, `xbs-app` и части
`uee-d3d12`; они существовали до Stage 1 и не относятся к добавленным модулям.
Полный clippy с `-D warnings` на старой базе не является чистым из-за этих
предсуществующих мест, поэтому для новых контрактов отдельно установлен
строгий clippy gate на `xbs-render`.

## Stage 2 (2026-12-02): provenance and DirectStorage

Как снимать манифест:
- `scripts/record-upstream-checkouts.ps1` работает **офлайн**: не делает fetch и pull.
- Для каждого источника он проверяет, что checkout стоит ровно на закреплённом коммите и не изменён.
- Он записывает `docs/UPSTREAM-CHECKOUTS.json` и `work/upstream-manifest.json` (schema `xbox-inspector-upstream-manifest/2`).

Что в `work/upstream-manifest.json` для каждого источника:
- repository URL, commit SHA, branch/ref, фактический HEAD, флаг clean;
- checkout hash manifest — SHA-256 по отсортированным строкам `path<TAB>sha256`;
- selected module и selected files с SHA-256 каждого файла;
- excluded launcher/UI/game-specific;
- local adapter files с их SHA-256;
- тест-команда, reason for inclusion, reason for exclusion.

Проверка обновлений относительно pinned commit не выполнялась (сеть не использовалась), это записано в манифесте.

| Источник | Commit | Clean | Файлов | Checkout digest |
|---|---|---|---|---|
| VIctory-xmem | `d0442486…` | да | 14 | `16227bc4db017650…` |
| mandy | `a917c54d…` | да | 12 | `ca257468f643cb3a…` |
| ReVIctory | `27010378…` | да | 27 | `1d0db4014b23f557…` |
| Leila | `9f22c1ab…` | да | 2 | `7494f115bd0a38ed…` |
| victory-amd | `a60ac138…` | да | 10 | `90d57fb46b8d35df…` |

Новое в этом этапе:
- В selected добавлены ABI-источники DirectStorage: `mandy/runtime/shims/dstorage_xs_abi.h` и `dstorage.cpp`, `ReVIctory/crates/victory-hle/src/modules/dstorage.rs`.
- Их локальные адаптеры — `crates/xbs-dstorage-abi` и `crates/xbs-shim/src/dstorage.rs`.
- Из этих источников взяты только раскладки и семантика запросов. Код launcher/GUI/меню не переносился.

Детерминированность манифеста проверяется тестом `xbs-upstream::source_manifest`: тот же набор файлов в любом порядке даёт тот же digest.

## Ограничения результата

Эта интеграция добавляет и тестирует общие engine-core примитивы. Она не заявляет
создание рабочего swap-chain для целевой Xbox-сборки, первый кадр, меню или FPS
игры. Эти критерии требуют отдельного runtime-прогона после завершения графа
задач и создания реального Present-пути.
