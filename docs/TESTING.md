# Тестирование 0.8.0

## 1. Общая картина (контрольная точка 2026-11-25)

| Контур | Команда | Результат |
|---|---|---|
| Unit/integration workspace | `cargo test --workspace --release --locked --offline` | **125 passed / 0 failed / 0 ignored** |
| UEE D3D12 depth-3D | `cargo test -p uee-d3d12 --release --test depth3d` | GPU ↔ CPU z-эталон, негативный depth-контроль, детерминизм |
| Метод-самотесты | `XBOX-Inspector.exe selftest` | **10/10 PASS** |
| Legacy D3D12 (окно + Present + readback) | `XBOX-Inspector.exe runtime-proof <dir>` | 2 сцены, пиксели = эталон, совпадение с 0.7.0 |
| UEE D3D12 offscreen | `uee.exe gpu-proof` | 4 сцены, coverage mismatch 0, Δ ≤ 1 LSB |
| UEE D3D12 оконный swapchain | `uee.exe window-proof` | 3×12 кадров, Present принят, resize, readback = offscreen |
| Текстура/массив/мипы | `depth_texture` | 2 слоя × 2 мипа, негативные контроли по 11 593 px |
| A/B производительность | `uee.exe gpu-bench --reps 3` | изображение = эталон; 756 → 2012 offscreen кадр/с |
| Пакетный гейт | `uee.exe gate <dir> --profile gta6-xbox-series` | `BLOCKED_AUTHORIZATION`, код 14 |
| Исполнение fixture | `uee.exe launch --package <dir>` | entry→exit, trace JSON |
| Автополитика проверок | `scan <fixture> --auto` | все проходы включены для 3150 B |
| Бюджет на большом входе | `scan <3 GiB> --auto` | `hash_all=false`, `deep_rds5=false`, причина в журнале |
| Диагностика отказа | `scan <нет папки>` | `INPUT_INVALID` + `diagnostic-*.json` |
| GUI 100/125/150 % | снимки `reports/gui-0.8.0/` | та же раскладка, без обрезки |
| Фокусный ввод с клавиатуры | `uee.exe window-proof --keyboard` | `NOT_TESTED_THIS_SESSION` (нет foreground-фокуса); в `work/checkpoint-array` PASS |

Полный прогон: `python -X utf8 tools/verify_window_checkpoint.py --out work/final-checkpoint` —
15 шагов, `"ok": true`, журналы в `work/final-checkpoint/`.

## 2. Раскладка 125 тестов

| Пакет | Тестов | Что проверяют |
|---|---|---|
| `package-gate` | 10 | 8 состояний, NIST SHA-256, target всегда blocked, fixture integrity, warning-тексты |
| `uee-cli` (`tests/launch.rs`) | 7 | ok/crash/hang/unsupported/wx/tamper/target-placeholder, изоляция и коды выхода |
| `uee-core` | 4 | коды ошибок, lifecycle: happy path, первая ошибка, запрет перескока стадий |
| `uee-d3d12` | 12 unit + 6 GPU + 7 depth3d | перцентили, UNORM-округление, top-left fill rule, GPU readback vs CPU-эталон, z-буфер, негативный контроль, детерминизм |
| `uee-exec` | 6 | capability table, preflight GDK/W^X, entry→exit, повторные прогоны |
| `uee-pe` | 21 + 4 oracle | парсер, фаззинг усечений (20k), релокации, импорт/экспорт/TLS, оракул Windows loader |
| `xbs-app` | 13 | глифы ru/zh/kk, полнота словарей, независимость JSON-кодов от локали, автополитика (5), диагностика (3), прочее (2) |
| `xbs-core` | 1 | буфер сканирования: курсор и прогресс |
| `xbs-ranges` | 18 method + 12 safety | ZLIB-методы, границы/переполнения, отмена/повтор, containment, junction/ADS, идемпотентность |

> Точная сумма берётся из `work/final-checkpoint/workspace-tests.stdout.log`:
> `passed_total=125` по 27 наборам. По крейтам: 113 из 0.7.0 + 5 тестов
> автополитики + 3 теста диагностики + 4 теста оконного/вводного контура,
> добавленных после 0.7.0.

## 3. Автоматические проверки и диагностика

`ScanConfig::checks_for(logical_bytes)` — единственное место, где решается,
какие проходы выполнять:

| Проход | Условие | Бюджет |
|---|---|---|
| Проверка индексов | есть индексный набор | — |
| Открытые ZLIB/Bink-потоки | всегда | — |
| Глубокий разбор RDS5 | логический объём ≤ 2 GiB | `AUTO_DEEP_LIMIT` |
| Полный SHA-256 | логический объём ≤ 512 MiB | `AUTO_HASH_LIMIT` |

Явные флаги CLI (`--hash`, `--deep`, `--scan-open`, `--indexes`) не понижаются;
`--auto` включает ту же политику из командной строки, что и GUI. Каждое решение
пишется строкой `AUTO_CHECKS ...`, каждый пропуск — строкой
`AUTO_CHECKS ... skipped: <объём> > <бюджет>`.

При ошибке пишется `diagnostic-<operation-id>.json` (схема
`xbox-inspector-diagnostic/1`): `source`, `stage`, `category`, `technical`,
`log_path`. `XBOX-Inspector.exe categories` печатает словарь из 11 категорий.

## 4. GUI: DPI и масштаб

Снимки сделаны при `XBS_UI_SCALE=1.0/1.25/1.5` с пропорциональным размером окна
(та же логическая раскладка, другая плотность пикселей):
`reports/gui-0.8.0/gui-0.8.0-dpi{100,125,150}.png`. При 150 % подсказка у кнопки
«Запустить» больше не обрезается — она перенесена на отдельную строку.

`XBS_UI_SCALE` — диагностическая переменная окружения (0.5–4.0), применяется
через `ctx.set_pixels_per_point`; она не заменяет системный DPI, а позволяет
воспроизвести проверку раскладки на машине с 100 %.

## 5. Что НЕ покрыто (честный список)

- Реальный тайтл Xbox Series — **BLOCKED_AUTHORIZATION** (нет правомерного входа);
- фокусный ввод с физической клавиатуры в этой сессии не подтверждён (нет foreground-фокуса);
- звук, стриминг ресурсов, BCn/BCPack, residency/eviction;
- MSAA, compute/UAV, mesh/amplification shaders;
- 30-минутная интерактивная стабильность;
- второй Windows-хост и другие GPU;
- D3D12 debug layer/DRED — недоступны без Graphics Tools.

## 6. Ручной GUI-тест 0.7.0 (архив)

1. `XBOX-Inspector.exe gui <целевая папка>` → красное предупреждение, `BLOCKED_AUTHORIZATION`, «Запустить» неактивна.
2. `uee make-fixture work/fixture` → `XBOX-Inspector.exe gui work/fixture` → `READY_FOR_AUTHORIZED_TEST`, «Запустить» активна.
3. Клик «Запустить» → дочерний `uee.exe launch`, JSON-трасса в журнале.

Скриншоты 0.7.0: `reports/gui-0.7.0.png`, `reports/gui-0.7.0-run.png`.
