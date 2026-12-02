# Compatibility and limitations

## 0.8.0 checkpoint

On Windows x64 with the RTX 5060, the native UEE window proof passed real Draw,
DXGI Present, resize, and comparison against offscreen GPU and CPU references.
The separate offscreen texture fixture and the scripted keyboard response in the
proof's own HWND passed. None establishes displayed FPS, physical input, device
recovery, or guest-to-graphics compatibility. No second host was tested.

The commercial profile remains `BLOCKED_AUTHORIZATION`. All four acceptance
stages for an authorized alternative workload remain `NOT_TESTED`. See
[checkpoint validation](../reports/VALIDATION.json) and [the stage matrix](../reports/FOUR_STAGES.md).
The compatibility details below describe the historical 0.7.0 release.

## Совместимость и границы применимости (архив 0.7.0)

Документ фиксирует, что инструмент делает и чего он не делает. Все утверждения
привязаны к коду, тесту или файлу в `reports/`.

## 1. Среда, на которой получены результаты

| Параметр | Значение |
|---|---|
| ОС | Windows 11 Pro 10.0.26200 (x64) |
| CPU | AMD Ryzen 5 5600X (6C/12T) |
| GPU | NVIDIA GeForce RTX 5060, драйвер 32.0.16.1088, 8 ГБ (DXGI LOCAL budget 6.6 ГБ) |
| RAM | 32 ГБ |
| Дисплей | 1920×1080, 60 Гц |
| Toolchain | rustc/cargo 1.100.0, host+target `x86_64-pc-windows-gnu` |
| D3D12 | feature level 11_0+, debug layer/DRED недоступны (`0x887A002D`) |

Другие ОС, ARM, Xbox-консоль как хост — **NOT_TESTED**.

## 2. Что читает инспектор (только чтение)

Рекурсивный обход, размеры, mtime, классификация по наблюдаемым префиксам:
RPF9 (`9FPR`), RDS5/ETPF, PE (DLL/EXE/без исполняемой entry), XVD, `regf`,
`mrm_pri2`, PNG, XML, Bink. Символические ссылки не разыменовываются; путь
назначения отчёта проверяется на containment и запрет записи в источник.

- RPF9: профиль заголовка (64 байта), граница кандидата каталога, SHA-256 заголовка.
  Статус `ENCRYPTED_OR_UNRESOLVED` означает отсутствие подтверждённой открытой
  таблицы; алгоритм шифрования не устанавливается.
- RDS5/ETPF: разбор открытых таблиц границ и дескрипторов (ширина/высота/mip/DXGI/
  array/tile mode), классификация блоков; опционально побайтная проверка ZLIB
  (RFC 1950, Adler-32, лимиты 64 МиБ/блок, 2 ГиБ/сеанс).
- Проверка индексированных диапазонов: идентичность входа, целочисленные границы,
  ограниченная распаковка, SHA-256 выхода, покрытие объединением интервалов.
- Bink KB2j/KB2n: поля заголовка + SHA-256 заголовка и таблицы кадров.
- Preflight: `MicrosoftGame.Config`, `appxmanifest.xml`, объявленный EXE,
  статический PE-разбор, зависимости.

Закрытые каталоги RPF9, XVD и `Catalog000.bin` **не расшифровываются**. Высокая
энтропия не выдаётся за доказательство шифрования.

## 3. Что исполняет движок

| Возможность | Состояние |
|---|---|
| PE32+ x86-64 fixture с контрактом `u64 entry(void)` | PASS (entry→exit, дочерний процесс) |
| Импорты kernel32 allowlist (5 функций), TLS callbacks, релокации | PASS |
| W^X, per-section VirtualProtect, освобождение образа | PASS |
| GDK/Xbox-импорты, ordinal-импорты, implicit TLS data | явный отказ с классом ошибки (не «тихий успех») |
| Реальный Xbox Series EXE тайтла | **BLOCKED_AUTHORIZATION** |

Capability table разрешает только заранее перечисленные символы kernel32 и только
из уже загруженных модулей. Любой неизвестный символ — `MISSING_CAPABILITY` до
аллокации памяти. Это делает невозможным «случайный» запуск чужого кода.

## 4. Что рисует графика

- `uee.exe gpu-proof`: 4 сцены (triangle 256², quad4 256², triangle 1920×1080,
  fill×17 320×180), readback каждого пикселя против CPU-оракула,
  coverage mismatch 0, max channel delta ≤ 1 LSB
  (`reports/gpu/gpu-proof.json`).
- `cargo test -p uee-d3d12 --test depth3d`: 3D-куб с `D32_FLOAT` depth-буфером
  (`DepthFunc=LESS_EQUAL`, `ALLOW_DEPTH_STENCIL`, DSV, clear 1.0) против независимого
  CPU z-буфера; 320×240: 11484/11485 покрытых, `mismatch_edge=1` (0.0013 %, допуск
  0.5 %), 0 цветовых расхождений вне рёбер, SHA-256 кадра
  `9459eda7…a929f6`; негативный контроль `DepthFunc=ALWAYS` отличается на 6656 px
  (`reports/gpu/depth3d.json`, `docs/GPU-3D-DEPTH.md`).
- `XBOX-Inspector.exe runtime-proof`: 2 сцены, собственное окно, Present, readback,
  пер-пиксельная валидация (`reports/runtime-evidence.json`, `reports/gpu/*.ppm`).
- `uee.exe gpu-bench`: A/B frames-in-flight 1 vs 3 на offscreen-нагрузке 1920×1080,
  600 кадров × 3 повтора, изображение = эталон во всех прогонах
  (`reports/gpu/gpu-bench.json`, ускорение B/A 1.61×).

Это **не** FPS игры. Число Present-вызовов не равно числу уникальных кадров.

## 5. Матрица платформ

| Хост | Сборка | GUI | PE/ABI | D3D12 offscreen | D3D12 depth-3D | Оконный Present | Тайтл Xbox |
|---|---|---|---|---|---|---|---|
| Windows 11 x64, RTX 5060 | PASS | PASS | PASS | PASS | PASS | PASS (legacy runtime) | BLOCKED_AUTHORIZATION |
| Windows 10/11 x64, другая GPU | NOT_TESTED | NOT_TESTED | NOT_TESTED | NOT_TESTED | NOT_TESTED | BLOCKED_AUTHORIZATION |
| Linux / macOS / ARM | NOT_TESTED | NOT_TESTED | NOT_TESTED | NOT_TESTED | NOT_TESTED | NOT_APPLICABLE |

## 6. Ограничения, которые нельзя переписать как достижения

1. Нет полного игрового исполнения: нет загрузки паков RAGE, нет таблиц вызовов
   GDK, нет шейдерного транслятора, нет потокового стриминга, нет аудио- и
   input-backend'ов.
2. Нет swapchain-владельца в UEE: Present реализован только в legacy `xbs-runtime`.
3. Нет residency/eviction: читается бюджет VRAM, политика не реализована.
4. Debug layer/DRED недоступны без установки Windows Graphics Tools — системное
   изменение, которое инструмент сам не делает.
5. Целевой профиль GTA VI заблокирован авторизацией, а не техникой; это
   ограничение метода, а не повод прекратить работу над движком.
