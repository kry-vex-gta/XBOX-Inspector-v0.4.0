# Происхождение и благодарности

XBOX-Inspector 0.2.0 — независимая реализация на Rust. Использованы:

- **legacy format-analysis reference** (MIT) — базовые наблюдения форматов RPF9/RDS5/ETPF/Bink,
  референсные парсеры (`rds5.py`, `rpf9_video.py`, `rpf9.py`, `pe_intake.py`)
  и проверочные индексы (`Claims.json`, `VIDEO_FRESH_SCAN.json`,
  `Unified_Source_Verification.jsonl`), включённые в `indexes/` с привязкой
  к снимку. Код переписан на Rust; исходники Python сохранены как база знаний.
- **SixNG** (holdmysocks) — наблюдение заголовка RPF9 (word_04 как граница
  кандидата каталога).
- **PercyStar** (rpatty-dev) — наблюдения буферов вершин/мешлетов RAGE 9.
- **IETF RFC 1950** — формат ZLIB; независимая проверка через miniz_oxide
  (flate2 rust_backend).
- **Microsoft** — формат PE, FSCTL_QUERY_ALLOCATED_RANGES, спецификация DXIL.
- **Autodesk Scaleform** — документация обмена ActionScript ↔ приложение.
- **XCL** — отдельный процесс, который можно выбрать для команды `boot-xcl`.
  Его код и бинарники не входят в поставку; опыты описаны в
  [журнале запуска](docs/BOOT_CHAIN.md).
- **Leonida / ScarlettX / Xbox2Windows / OpenScarlett / XValkyrie** — оценка
  происхождения и лицензий в [матрице компонентов](docs/EXTERNAL_COMPONENTS.md).
- **Microsoft windows-rs** — закреплённые в Cargo.lock привязки Win32, DXGI и D3D12.
  Используются публичные заголовки и интерфейсы Windows.

## Компоненты 0.4.0 (Этап 2)

- **kelvaroq** (GPL-3.0-or-later) — `native/kelvaroq-render` перенесён целиком в
  `crates/xbs-render`: проба резидентности блоками по 64 КиБ (`residency`),
  размещение в heap (`heap_ranges`), пул staging по классам (`upload_pool`),
  ограниченные наборы грязных диапазонов (`dirty_ranges`), точные границы
  изменений (`shadow_bytes`), окна кадровых интервалов (`pacing`), кадровый
  монитор (`stats_ring`), планы строк тайлов (`texel_rows`), слоты сравнения
  (`compare_slots`). Единственное изменение — добавленные `DirtyRanges::len`
  и `is_empty` для отчёта. Лицензия крейта оставлена GPL-3.0-or-later.
- **VIctory-NVIDIA-main** — `crates/victory-gpu/src/streamline/plan.rs`
  (режимы DLSS, размеры рендера, состояния FidelityFX, постоянные камеры),
  `streamline/fg_rect.rs` (полоса кадровой генерации, поиск letterbox,
  гистерезис) и арифметика `crates/victory-loader/src/frame_rate.rs`
  (кадровое время, таблица интервалов 60/120 Гц) перенесены в
  `crates/xbs-upscale`. Патчи байтов образа игры из `frame_rate.rs`
  (`SITES`, `replacement`) **не** переносились: этот проект не пишет в образы игр.
- **VIctory-main**, **foxhound-main**, **belobug** — проанализированы (см.
  `AUDIT.md` и `reports/STAGE-2.md`); их рендерные патчи не переносились:
  changed-page пришёл с портом kelvaroq, DLSS-ветка foxhound дублирует уже
  взятый VIctory-NVIDIA, а патчи шейдеров belobug не к чему приложить в этом
  движке. Код игровых файлов не читался и не включался.

## Двоичные компоненты 0.4.0

- **Microsoft DirectStorage** (`Microsoft.Direct3D.DirectStorage` 1.3.0,
  `native/bin/x64/dstorage.dll` и `dstoragecore.dll` с `api.nuget.org`) —
  включён без изменений, распространяется по лицензии Microsoft в составе
  пакета NuGet. Раскладывается рядом с шимом и обслуживает `DStorageGetFactory`.

Игровые файлы исходной сборки не включены в поставку и не модифицировались.
