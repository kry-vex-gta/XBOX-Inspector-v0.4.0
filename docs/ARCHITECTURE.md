# XBOX-Inspector architecture (UEE)

## 0.8.0 checkpoint architecture

- `uee-d3d12::Gpu` owns the D3D12 device, DXGI factory, direct queue, fence, and shared scene recording. It uses raw COM for core rendering and the locked `windows` crate for HWND/DXGI and selected texture APIs.
- `uee window-proof` owns its Win32 window and flip-discard swap chain. Each back buffer has its own command allocator/list and RTV. The proof records Draw, copies the RGBA back buffer for validation, transitions back to `PRESENT`, and counts only `S_OK` from Present. Resize waits for outstanding GPU work before replacing buffer-dependent resources.
- The offscreen textured cube checks the upload, SRV, sampler, and CPU reference for a 2D texture and a two-layer, two-mip array. The optional scripted keyboard proof routes messages only to its own focused HWND and checks rendered output. Neither path is wired to the gated guest process.
- `xbs-app::pipeline` owns the automatic check policy. `ScanConfig::checks_for(logical_bytes)` decides which passes run (indexes when present, open streams always, deep RDS5 up to 2 GiB, SHA-256 up to 512 MiB); the GUI has no manual checkboxes and `--auto` applies the same policy in the CLI. Every decision and skip is logged.
- A failed scan writes `diagnostic-<operation-id>.json` (\`xbox-inspector-diagnostic/1\`: source, stage, category, technical cause, log path) through `xbs-app::diagnostics`; the GUI and CLI show that path. The category vocabulary is shared with the gate ids and the UEE exit codes (10–17).
- GUI, gate, and legacy `runtime-proof` remain separate. Legacy output matches the rebuilt 0.7.0 baseline; migration has not passed. Device removal is reported, but recreation and injected-failure testing remain open.

See [validation](../reports/VALIDATION.json) and [continuation steps](NEXT_STEPS.md).
The architecture below is retained for the 0.7.0 baseline.

## Архитектура XBOX-Inspector 0.7.0 (архив)

Редакция 2026-11-24. Документ описывает фактическую топологию объединённого
workspace: прикладная линия XBOX-Inspector 0.4.0 и линия движка UEE 0.1.0 сведены
в один продукт с единым GUI, единым пакетным гейтом и единым доказательным
контуром.

## 1. Крейты и владение

| Крейт | Роль | Владеет | Внешние зависимости |
|---|---|---|---|
| `xbs-core` | фундамент прикладной линии: safe_path, hash, inventory, форматы, preflight, RDS5/RPF9 | ничем глобальным | sha2, flate2, serde, quick-xml, windows-sys |
| `xbs-ranges` | проверка открытых диапазонов (raw/zlib), отмена, покрытие | — | xbs-core, serde |
| `xbs-report` | версионированная схема отчёта `xbox-inspector-report/1`, Markdown | — | serde |
| `xbs-runtime` | legacy D3D12-доказательство: окно, PSO, 2 сцены, Present, readback, пиксельная валидация | **GPU-устройство** (в своём процессе) | windows 0.62.2 |
| `xbs-app` | GUI (eframe/egui 0.31.1, glow/OpenGL), CLI, пакетный гейт, запуск движка | **UI-поток и дочерний процесс движка** | eframe, rfd, package-gate, uee-pe |
| `uee-core` | `UeeError` (8 классов, exit 10–17), lifecycle-машина, trace | — | std |
| `uee-pe` | PE32+ парсер, `MappedImage` (map/relocate/read_u64), импорт/экспорт/TLS, `synth` | — | uee-core |
| `uee-exec` | capability table, preflight, исполнение fixture (W^X, IAT, TLS callbacks) | **адресное пространство гостя** (в дочернем процессе) | uee-core, uee-pe |
| `uee-d3d12` | графическое ядро UEE: raw COM D3D12 device, queue, fence, PSO, offscreen, depth-3D (D32_FLOAT, DSV, CPU z-оракул), readback, GPU timestamps, DXGI budget | **GPU-устройство** (в своём процессе) | uee-core |
| `package-gate` | 8 состояний пакета, deny-by-default, SHA-256 | — | uee-core |
| `uee-cli` (`uee.exe`) | CLI разработчика: selftest, pe-check, gate, launch, make-fixture, gpu-proof, gpu-bench, exec-child | — | uee-* |

Правило единственного владельца: **D3D12-устройство создаётся только в
процессе, который сам его и уничтожает**, и два владельца никогда не работают
одновременно:

- GUI-процесс владеет только OpenGL-контекстом egui; D3D12 он не создаёт;
- `uee.exe gpu-proof|gpu-bench` создаёт и освобождает своё устройство в своём процессе;
- `xbs-runtime::prove` перезапускает собственный EXE с командой `runtime-fixture`,
  и D3D12-устройство живёт только в дочернем процессе;
- `uee.exe launch` исполняет гостя в отдельном дочернем процессе (`exec-child`).

Отсюда два независимых графических backend'а в репозитории и явная дорожная карта
консолидации (раздел 6). Это осознанное состояние research-релиза, а не скрытое
дублирование: ни один сценарий не создаёт два устройства одновременно.

## 2. Поток данных GUI

```
папка → package_gate::check_with(profile, capability)
      → GateStatus (8 состояний)
      → UI: статус + красное предупреждение + доступность «Запустить»
      → «Проверить»: pipeline::run (автополитика: индексы, открытые потоки,
            RDS5 ≤ 2 GiB, SHA-256 ≤ 512 MiB; инвентаризация, RPF9, preflight)
      → report.json → сводка, ссылки, журнал (только чтение)
      → при ошибке: diagnostic-<operation-id>.json + путь в журнале и строке ошибки
      → «Запустить» (только READY_FOR_AUTHORIZED_TEST):
            spawn uee.exe launch --package <dir> --log-dir <dir>\work\logs
            → JSON-трасса (gate, lifecycle, child trace) в журнал GUI + ссылка
```

- `GateStatus::launchable()` истинно только для `READY_FOR_AUTHORIZED_TEST`.
- `PROFILE_GTA6` возвращает `BLOCKED_AUTHORIZATION` **до** чтения файлов: capability
  замыкание не вызывается, содержимое пакета не открывается.
- `PROFILE_FIXTURE` проверяет манифест `uee-fixture.sha256`, затем PE32+ парсинг;
  ошибка разбора → `UNSUPPORTED_FORMAT`, отсутствие backend → `MISSING_CAPABILITY`.

## 3. Движок UEE: исполнение

`uee-exec` (только Windows, x86-64):

1. `preflight(&Pe, &CapabilityTable)` — до выделения памяти: машина 0x8664, PE32+
   magic, отсутствие W+X, секция entry исполняемая, TLS-callback внутри образа,
   все импорты разрешимы, нет GDK/Xbox-символов.
2. Резолв всех импортов до аллокации (только уже загруженные DLL через
   `GetModuleHandleA`; `LoadLibrary` запрещён).
3. `VirtualAlloc` по preferred base, иначе любой адрес; map секций; relocate
   (delta; stripped relocs → отказ); bind IAT; копирование.
4. Заголовки `PAGE_READONLY`, посекционные `VirtualProtect` (W^X),
   `FlushInstructionCache`.
5. TLS `DLL_PROCESS_ATTACH`, вызов entry (`extern "win64" fn() -> u64`),
   TLS `DLL_PROCESS_DETACH`, освобождение.

Изоляция: `launch` всегда через дочерний процесс с таймаутом (по умолчанию 10 с),
`SetErrorMode` подавляет WER, зависший гость убивается, NTSTATUS классифицируется
(`ACCESS_VIOLATION`, `STACK_OVERFLOW`, `BREAKPOINT`, …).

## 4. Движок UEE: графика

`uee-d3d12` — raw COM (extern "system", без windows-крейта):

- `CreateDXGIFactory1` → первый не-software адаптер → `IDXGIAdapter3`
  (VRAM budget) → `D3D12CreateDevice(FL 0xB000 = 11_0)`;
- DIRECT queue, fence + auto-reset event, пустая root signature;
- шейдеры: HLSL `vs_5_0/ps_5_0`, `D3DCompile` из `d3dcompiler_47.dll`, `OPT_LEVEL3`;
- формат `R8G8B8A8_UNORM`; readback — READBACK-heap, выравнивание row pitch до 256,
  построчное снятие;
- GPU timestamps: TIMESTAMP heap, 2 `EndQuery` на кадр, `ResolveQueryData`,
  `gpu_ms = (end-begin)*1000/freq` (freq 1e9);
- CPU-оракул `raster.rs`: top-left fill rule, пер-пиксельная сверка readback;
- A/B frames-in-flight: 1 vs 3, изображение обязано совпасть с эталоном;
- DXGI LOCAL/NON_LOCAL budget читается и пишется в отчёт.

D3D12 debug layer и DRED на этой машине недоступны
(`D3D12GetDebugInterface` → `0x887A002D`, Windows Graphics Tools не установлены);
при сбое устройства читается `GetDeviceRemovedReason`. Это честно отражено в
отчётах, а не замаскировано.

## 5. UI

eframe/egui 0.31.1 (glow/OpenGL). Раскладка сохранена от 0.4.0 и совпадает с 0.6.0:

- заголовок «XBOX-Inspector 0.8.0», подзаголовок, селекторы темы/языка справа;
- строка «Папка:» + поле + «Обзор…»;
- одна строка «Автопроверки: индексы · потоки · блоки (с бюджетом) · SHA-256 для небольших пакетов» вместо четырёх галочек; решение принимает пайплайн и пишет его в журнал;
- «Проверить» / «Отмена» + прогресс/стадия; статус гейта, красное
  предупреждение для целевого профиля и «Запустить» с внятным состоянием;
  подсказка к «Запустить» — отдельной строкой с переносом (не обрезается при 150 %);
- сводка с блокерами, ссылки «Открыть отчёт» / JSON / Markdown, журнал только для чтения;
- 4 языка (en, ru, zh-Hans, kk), 3 темы; настройки в `%APPDATA%\XBOX-Inspector\settings.json`.

Шрифты Noto Sans / Noto Sans SC встроены в EXE (`include_bytes!`), внешние файлы
шрифтов в рантайме не нужны.

## 6. Дорожная карта консолидации (что осталось)

1. Перенести swapchain/Present и текстуры в `uee-d3d12` (depth/3D уже там), после
   чего перевести `runtime-proof` на него и удалить `xbs-runtime` как legacy-линию.
2. Единый residency/eviction контроллер (LOCAL бюджеты уже читаются, политики нет).
3. Пакетный гейт — единственная точка авторизации для всех путей запуска
   (сейчас это так по коду GUI; CLI `uee launch` использует тот же `package-gate`).
4. Асинхронный стриминг ресурсов с проверкой путей/смещений/таймаутов/отмены.

Каждый пункт обязан прийти с тестом и измерением; без этого он остаётся в этом
списке, а не в таблице «реализовано».
