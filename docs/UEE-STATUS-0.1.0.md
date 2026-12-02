# UEE 0.1.0 — состояние, доказательства, реестр методов

Дата: 2026-11-24. Среда (observed): Windows 11 Pro 10.0.26200; rustc/cargo 1.100.0 (x86_64-pc-windows-gnu);
GPU NVIDIA GeForce RTX 5060, драйвер 32.0.16.1088, DXGI LOCAL budget 7127 MiB;
D3D12 debug layer **недоступен** (`D3D12GetDebugInterface` → `0x887A002D`, Graphics Tools не установлены).

Метки: **observed** — увидено в этой сессии; **reproduced** — повторено тестом/командой;
**inferred** — вывод; **not tested** — не проверялось.

## 1. Стадия: S1 пройдена, S2 частично

| Стадия | Статус | Доказательство |
|---|---|---|
| S0 сборка/тесты/VCS | PASS (reproduced) | `cargo test --workspace --locked` 63/63; selftest 10/10 |
| S1 PE fixture entry→exit | **PASS (reproduced)** | `uee launch` → exit 0, `entry_result = pid + 0x1234 + 1` проверен тестом |
| S2 D3D12 triangle/quad/3D + readback + ввод | **PARTIAL** | triangle, quad4, fill: readback = CPU-эталон. 3D-куб, depth, swap chain/Present, ввод — NOT_TESTED |
| S3–S6 | NOT_TESTED | — |
| Целевой пакет GTA VI | **BLOCKED_AUTHORIZATION** | источник — торрент-раздача; файлы не открывались |

Внутренняя лестница (XVII), формула: 25% за «S0 + parser tests», +25% за «S1 + ABI + lifecycle»,
+20% за «S2 полностью: 3D, ввод, звук, Present». Сейчас: 25 + 25 + (2 из 5 подпунктов S2: offscreen
render и readback; нет 3D/depth, Present, ввода, звука) × 20/5 = **58% по внутренней шкале для
собственных fixture**. Для целевого титула — 0% (заблокирован). Это не оценка PortWatch.

## 2. Результаты

| Проверка | Результат | Метка |
|---|---|---|
| Базовая линия `9e6e71b`: 35 тестов, selftest 9/9 | повторено 35/35, 9/9 | reproduced |
| Workspace tests | 63 PASS / 0 FAIL | reproduced |
| kernel32 `.text` после релокации UEE vs живой образ | 546 771 байт, 0 расхождений | reproduced |
| Экспорты ntdll/kernel32 vs GetProcAddress | 2522/2522, 1487/1487 | reproduced |
| IAT тестового EXE vs загрузчик Windows | 194/194 | reproduced |
| Исполнение fixture (in-process, 200 повторов) | результат стабилен | reproduced |
| `uee launch` ok / crash / hang / GDK-импорт / W^X / подмена / целевой профиль | exit 0 / 17 ACCESS_VIOLATION / 17 timeout / 12 / 11 / 14 / 14 | reproduced |
| GPU triangle 256² | 8192 пикс. = аналитическая площадь, Δ≤0 | reproduced |
| GPU quad4 256² | 36 864 пикс., coverage mismatch 0, Δ≤1 LSB | reproduced |
| GPU triangle 1920×1080, 321×179, 64×512 | mismatch 0, Δ≤1 | reproduced |
| Кадры в полёте 1 vs 3 не меняют изображение | идентично | reproduced |

### A/B: frames-in-flight (METHOD-S-001)

Нагрузка: 16 полноэкранных треугольников, 1920×1080 RGBA8, без MSAA, 600 кадров/прогон, разогрев 60
кадров отброшен, 3 повтора с чередованием ABAB. **Offscreen-кадры, Present нет — это не FPS дисплея и не FPS игры.**

| Вариант | rep0 | rep1 | rep2 | среднее |
|---|---|---|---|---|
| A: 1 кадр в полёте | 2813.7 | 2839.8 | 2839.6 | 2831.0 кадр/с |
| B: 3 кадра в полёте | 3841.2 | 3831.2 | 3845.6 | 3839.3 кадр/с |

Ускорение ×1.356, B быстрее во всех повторах. GPU-время кадра p50 = 0.247 мс в обоих вариантах
(значит, ускорение — от устранения простоя CPU↔GPU, а не от уменьшения работы; inferred).
Изображение во всех прогонах = эталон. Формулы: `avg = frames/elapsed`; nearest-rank перцентили;
`1% low = 1000 / mean(slowest ceil(1%) frames)`. Полные данные: `work/logs/gpu-bench-*.json`.

Обратный эффект найден и исправлен: краш-тест `launch` занимал 7.9 с из-за Windows Error Reporting;
`SetErrorMode` в дочернем процессе → 1.5 с (observed).

## 3. Реестр методов (реализованные карточки)

Реализовано и проверено 22 из 200. Остальные не реализованы и не выдаются за готовые.

| ID | Модуль | Проблема → механизм | Оракул / негативный тест | Статус |
|---|---|---|---|---|
| A-001 | uee-pe | OOB-чтения → checked ranges | усечение на каждой длине, фаззинг 20k | IMPLEMENTED_PASS |
| A-002 | uee-pe | ABI vs структура: разные коды | wrong machine, PE32 magic | IMPLEMENTED_PASS |
| A-003 | uee-pe | RVA→offset по min(raw, virtual) | GetProcAddress 4009/4009 | IMPLEMENTED_PASS |
| A-004 | uee-pe | импорт name/ordinal, reserved bits | IAT 194/194; reserved-bit thunk | IMPLEMENTED_PASS |
| A-005 | uee-pe | экспорт + форвардеры | GetProcAddress; huge count | IMPLEMENTED_PASS |
| A-006 | uee-pe | двухпроходная релокация без частичной записи | kernel32 .text 0 diff | IMPLEMENTED_PASS |
| A-007 | uee-pe | stripped relocs не перемещаются | negative test | IMPLEMENTED_PASS |
| B-001 | uee-pe | TLS VA→RVA, лимит callback | out-of-image callback | IMPLEMENTED_PASS |
| B-002 | uee-core | таблица переходов lifecycle, первая ошибка | skip/recover tests | IMPLEMENTED_PASS |
| B-003 | uee-exec | TLS attach/detach callbacks реально вызываются | маркер в .data входит в результат entry | IMPLEMENTED_PASS |
| B-004 | uee-exec | implicit TLS data не эмулируется молча | NOT_IMPLEMENTED в preflight | PARTIAL |
| C-001 | uee-pe | нет заглушек вместо отсутствующих символов | bind_reports_missing_and_never_fakes | IMPLEMENTED_PASS |
| C-002 | uee-exec | capability table: OS passthrough только allowlist, без LoadLibrary | WinExec denied; GDK-импорт → 12 до исполнения | IMPLEMENTED_PASS |
| C-003 | uee-exec | все импорты резолвятся до выделения памяти | child не запускается | IMPLEMENTED_PASS |
| T-001 | package-gate | deny-by-default, 8 статусов, блокированный профиль не открывается | `check_with` panics if opened | IMPLEMENTED_PASS |
| T-002 | package-gate | SHA-256 (FIPS 180-4) | NIST vectors | IMPLEMENTED_PASS |
| T-003 | uee-exec | W^X: секции W+X отклоняются; per-section VirtualProtect | wx fixture → 11 | IMPLEMENTED_PASS |
| T-004 | uee-cli | изоляция гостя в дочернем процессе, NTSTATUS, таймаут | crash/hang tests | IMPLEMENTED_PASS |
| T-005 | package-gate | symlink/junction отклоняются | code path (тест symlink требует прав — NOT_TESTED) | PARTIAL |
| J-001 | uee-d3d12 | offscreen render + readback, CPU-эталонный растеризатор (top-left) | 4 сцены, Δ≤1 LSB | IMPLEMENTED_PASS |
| M-001 | uee-d3d12 | GPU timestamps на каждый кадр, fence на слот | n_gpu == n_frames | IMPLEMENTED_PASS |
| S-001 | uee-d3d12 | frames-in-flight (пайплайнинг CPU/GPU) | A/B ×1.356, изображение идентично | IMPLEMENTED_PASS |

F-001 (VRAM): DXGI LOCAL/NON_LOCAL budget читается и пишется в отчёт — PARTIAL (нет residency/eviction).
P-001 (DRED/debug layer): BLOCKED — `D3D12SDKLayers.dll` отсутствует; при сбое пишется `GetDeviceRemovedReason`.

## 4. Матрица платформ

| ОС | BUILD | RUN INSPECTOR | GRAPHICS FIXTURE | GAME EXECUTION |
|---|---|---|---|---|
| Windows 11 x64, RTX 5060 | PASS | PASS (CLI) | PASS offscreen; Present NOT_TESTED | BLOCKED_AUTHORIZATION |
| Linux / macOS | NOT_TESTED | NOT_TESTED | NOT_TESTED | NOT_APPLICABLE |

## 5. Блокеры и следующий шаг

1. **GUI**: исходников нет → `docs/GUI-INTEGRATION-PATCH.md` (не применён).
2. **Present/swap chain + окно + ввод** — следующий шаг S2.
3. **3D-куб с depth (D32/D24S8), MSAA resolve, UAV/compute** — следующий шаг S2.
4. **Debug layer/DRED** — требует установки Windows Graphics Tools (системное изменение, нужно согласие пользователя).
5. **Инсталлятор** — не начат.
