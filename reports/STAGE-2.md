# Этап 2 — вливание 5 проектов: состояние

Дата: 2026-11-30. Дерево: `Документы/ggg/xbox-inspector-v0.4.0`.
Все числа ниже — прогоны в этой сессии на этой машине.

## 1. Что сделано: пять проектов, четыре узла

Требование §6 — «каждый проект отдельным модулем, с тестом после каждого» — выполнено
для тех частей проектов, которые вообще переносимы в этот движок. Узлы:

| Проект в `ggg/` | Что взято | Куда | Проверка |
|---|---|---|---|
| `XBOX-Inspector-0.8.0-source` | база: 11 крейтов, единый `FrameContext`/`CommandQueue`/`MemoryPool` | всё дерево | Этап 1 |
| `kelvaroq-main` | весь крейт `native/kelvaroq-render` (1 507 строк, 10 модулей) | `crates/xbs-render` | 21 тест |
| `VIctory-NVIDIA-main` | `streamline/plan.rs` (режимы DLSS, размеры, FFX-состояния, камера), `streamline/fg_rect.rs` (полоса FG), `victory-loader/src/frame_rate.rs` (только арифметика темпа) | `crates/xbs-upscale` | 21 тест |
| `kelvaroq-main` (стык) | политика размещения поверх единственного пула | `crates/uee-d3d12/src/residency.rs` | 8 тестов |
| — | загрузка внешних DLL по SHA-256 (§2.3) | `crates/xbs-upstream` | 7 тестов |

### `crates/xbs-render` — порт kelvaroq

Перенесён целиком, без переписывания: `residency` (проба резидентности блоками по
64 КиБ), `heap_ranges` (first-fit с выравниванием, слияние при возврате),
`upload_pool` (классы размеров, четверть октавы от 64 КиБ, лимит байт),
`dirty_ranges` (ограниченный набор диапазонов, мост через меньший разрыв, ни один
записанный байт не теряется), `shadow_bytes` (точные границы изменений двумя
u64-сравнениями), `pacing` (окна по 30 интервалов, p50/p95/p99, nearest-rank),
`stats_ring` (разделяемая память кадрового монитора, версия 1), `texel_rows`,
`compare_slots`, `heap_ranges`.

Добавлено ровно одно: `DirtyRanges::len/is_empty` — их просит адаптер для отчёта.

Лицензия крейта — GPL-3.0-or-later, как у источника; см. `ATTRIBUTION.md`.

### `crates/xbs-upscale` — порт VIctory

`mode`: `Mode` (DLAA/Quality/Balanced/Performance/UltraPerformance), `scale`,
`render_size` (усечение, как в игре), `of_size`, `for_scene`, `on_console`,
`pick_mode`, `one_size_for_all`, пресеты `sl::DLSSPreset` (`e/f/j/k/l/m`, `auto`),
`host_state/input_state/output_state`, `Camera` + `projection` + `invert` + `pair`.
`band`: разбор `VICTORY_FG_RECT`, ручная полоса, поиск полос по строкам
(`bar_run`, `scan_cap`), `detected`, допуск 2 строки, гистерезис на 8 показов,
`generation_rect`.
`pace`: `parse_interval_us/ms`, `title_rate`, `title_frame_us`,
`title_interval_us` (таблица 60/120 Гц), `FrameClock`, `FrameGeneration`.

Переносится **только арифметика**. `frame_rate.rs` в источнике правит байты
`game_scarlett_master.exe` по фиксированным смещениям (`SITES`, `replacement`);
этот узел ничего не читает и не пишет в образ игры, и это записано в шапке модуля.

### `crates/uee-d3d12/src/residency.rs` — стык

Один `MemoryPool` (Этап 1) владеет бюджетом; новый модуль владеет политикой
внутри него: аренда одного placed-heap на запуск, размещение текстур в нём
(first-fit, выравнивание), пул staging-буферов по классам с лимитом 256 МиБ,
набор грязных диапазонов на ресурс (256 диапазонов на ресурс), проба
резидентности блоков. Ни один метод не зовёт устройство — поэтому все правила
проверяются без GPU.

```
тест: heap — одна аренда пула (4×64 КиБ), размещения не выходят за него
тест: освобождение в любом порядке снова даёт одну дыру
тест: staging переиспользуется по классу и снимается с кадра
тест: переполнение staging отклоняет пул, а не проглатывает
тест: грязный набор сливается в любом порядке и сохраняет дыры
тест: при полном наборе мост через меньший разрыв, байты не теряются
тест: резидентность считает только отображённые блоки
тест: аренда больше бюджета отклоняется на конструкторе
```

## 2. Прогоны

```text
cargo test --workspace --offline        202 passed / 0 failed   (было 148)
cargo clippy -p xbs-render -p xbs-upscale -p uee-d3d12  0 ошибок
cargo build --release --offline         1 мин 00 с, exit 0
XBOX-Inspector.exe upscale-plan ...     exit 0
```

`upscale-plan` на реальных размерах (числа совпадают с таблицей DLSS 310,
которая лежит фикстурой в тестах источника):

```text
upscale plan for 1920x1080
mode                scale      render  sl  ffx
dlaa                1.000   1920x1080   6    0
quality             0.667    1280x720   3    1
balanced            0.580    1113x626   2    2
performance         0.500     960x540   1    3
ultraperformance    0.333     640x360   4    4
selected: quality (1280x720) preset=k ffx=1
fg-rect 12%,88%: rows 130..950
generation area: left=0 top=130 right=1920 bottom=950

upscale plan for 2560x1440
selected: performance (1280x720) preset=m ffx=3
```

## 3. Что не перенесено и почему

| Кусок | Почему |
|---|---|
| changed-page из `VIctory-main` (`shadow.rs`, 3 442 строки; `host.rs`, 8 809) | целиком на `windows`-rs `ID3D12Resource` и на хосте чужого процесса; тот же механизм (точные границы изменений + ограниченный набор диапазонов) пришёл с портом kelvaroq и уже стоит в движке |
| `VIctory-main/memory/raw_store_probe.rs` | читает UAV-трассировку конкретного шейдера чужого рантайма; в движке таких шейдеров нет |
| streamline `fsr.rs`/`probe/*`, `fg_rect.rs` GPU-часть | требуют живого swap chain, FidelityFX-контекста и `ID3D12Resource`; перенесена планирующая часть, исполняющая ждёт запущенного заголовка |
| `foxhound` DLSS-ветка | дублирует уже взятый `VIctory-NVIDIA` (тот же `streamline.rs`, полнее) |
| `belobug` shader cleanup, wave64→wave32 | патчи шейдеров чужого движка; в этом движке нет шейдерного пула, к которому их прикладывать |
| RT structure builder | требует BVH-структур Xbox-сборки, которые не читаются без расшифровки каталогов (см. Этап 3) |

Форки — не модули, а ветки одного ядра: `victory-gpu` от базы до foxhound растёт
с 35 278 до 118 393 строк. «Влить» их в чужой движок можно только переносом
конкретных файлов и патчей — что и сделано для тех, у которых есть чистый шов.
