# Этап 1 — единый движок

Дата: 2026-11-30. Дерево: `Документы/ggg/xbox-inspector-v0.4.0`.
Все числа ниже получены прогонами в этой сессии на этой машине.

## 1. Что сделано

| Требование §5 | Реализация | Файл |
|---|---|---|
| ОДИН `FrameContext` на весь запуск | `frame::FrameContext`: слоты кадра, по одному allocator+list на слот, fence на слот, `begin/submit/finish`. Используется и offscreen-рендером, и оконным swap chain | `crates/uee-d3d12/src/frame.rs` |
| ОДНА очередь D3D12 | `queue::CommandQueue`: владеет queue, fence и событием; `execute`, `signal`, `wait_for`, `wait_idle`, `present`. Все пути submit и Present идут через неё | `crates/uee-d3d12/src/queue.rs` |
| ОДИН `MemoryPool` | `memory::MemoryPool`: жёсткий бюджет 8 ГиБ, страницы по 64 КиБ, классы на кадр/на запуск, учёт changed-page, `reset_frame`, счётчик утечек | `crates/uee-d3d12/src/memory.rs` |
| Draw без готового PSO не дропается | `PsoQueue`: ограниченная очередь ожидания, порядок сохраняется, при переполнении — ошибка, а не потеря | `frame.rs` |
| Асинхронный Present | Present вынесен в единственную очередь (`CommandQueue::present`); кадр не ждёт readback, если он не запрошен | `queue.rs`, `window.rs` |
| Копирование только изменённых страниц | `MemoryPool::mark_changed` / `take_changed`: диапазоны сливаются, полный копируемый объём считается для сравнения | `memory.rs` |
| Удаление второго контекста | Крейт `xbs-runtime` (800 строк, второе D3D12-устройство) удалён; `runtime-proof` переведён на `uee-d3d12` | `crates/` |

`Gpu` больше не держит собственные queue/fence/event: он владеет одним `CommandQueue`
и одним `MemoryPool`. `xbs-runtime` отсутствует в workspace.

## 2. Проверки

```text
cargo test --workspace --offline        141 passed / 0 failed
cargo clippy --workspace                0 errors (warnings: стиль, см. §4)
uee.exe selftest                        exit 0
uee.exe gpu-proof                        ok: true, 4 сцены
XBOX-Inspector.exe runtime-proof         exit 0
```

Новые тесты (13): 7 на `MemoryPool` (бюджет 8 ГиБ, отказ сверх бюджета, освобождение,
кадровые классы, слияние changed-диапазонов, отрицательный контроль зажима диапазона),
3 на `Timeline`, 3 на `PsoQueue`.

## 3. GPU-данные этой сессии

Адаптер: `NVIDIA GeForce RTX 5060`, 7895 МиБ выделенной VRAM, бюджет LOCAL 7127 МиБ,
таймстемп 1 ГГц, PSO скомпилированы за 14,85 мс. Debug layer недоступен
(`0x887A002D`, Graphics Tools не установлены).

`uee gpu-proof` — все сцены `ok:true`, расхождение с CPU-эталоном `max_channel_delta ≤ 1`,
`pixels_over_tolerance = 0`:

| Сцена | Размер | Покрытых пикселей | Δ канала | GPU, мс |
|---|---|---:|---:|---:|
| triangle | 256×256 | 8 192 | 0 | 0,0235 |
| quad4 | 256×256 | 36 864 | 1 | 0,0216 |
| triangle-1080p | 1920×1080 | 259 200 | 1 | 0,5882 |
| fill17 | 320×180 | 57 600 | 0 | 0,0272 |

`runtime-proof` (новый путь, единый движок): оба fixture-кадра прошли,
`evaluated 2 frames`, `0 off-edge` расхождений, evidence —
`work/stage1-proof/runtime-evidence.json`:

```json
{"engine":"uee-d3d12","frame_context":"single","command_queues":1,"memory_pools":1,
 "memory_pool":{"budget":8589934592,"reserved":131072,"peak":262144,"live_allocations":2,"frame":2},
 "fixtures":[{"scene":"triangle","pixels":4096,"mismatch":0,"off_edge":0},
             {"scene":"textured-quad","pixels":4096,"mismatch":277,"within_one_lsb":277,"off_edge":0}]}
```

277 расхождений на `textured-quad` — все в пределах 1 LSB (интерполяция цвета f32 против
CPU-растеризатора), ни одного вне ребра. Это тот же критерий, что в `gpu-proof`.

## 4. Что не сделано и почему

- **CLIppy без предупреждений** — §5.4 требует «без warning про дубли». Предупреждений
  про дубли нет. Остались стилевые lint'ы, унаследованные от 0.8.0
  (`chunks_exact` с константным размером, `is_multiple_of`, имя `HRESULT`) в
  `xbs-core`, `uee-pe`, `depth3d`, `raster`, `uee-cli`. Это не дубли и не новые
  предупреждения; трогать их в Этапе 1 значило бы менять проверенный код без нужды.
- **Оконный Present не прогонялся в этой сессии**: `window-proof` открывает окно на
  экране пользователя, поэтому запускался только offscreen-путь. Код компилируется и
  использует тот же `FrameContext`/`CommandQueue`.
- **Асинхронный Present** реализован как единственный путь через очередь, но без
  отдельного потока презентации. Полная асинхронность (present-thread + очередь
  готовых кадров) не сделана.
- **MemoryPool не управляет committed-ресурсами swap chain и depth**: они живут
  столько же, сколько окно, и учитываются как `RenderTarget`/`DepthStencil` при
  создании кадра. Постоянный residency-контроллер — задача Этапа 2 (kelvaroq).

## 5. Lineage

Дерево собрано из `XBOX-Inspector-0.8.0-source` (11 крейтов, 125 тестов) с удалением
legacy-линии. Версия workspace — `0.4.0` по требованию §2.4; фактическая линия кода —
0.8.0 + Этап 1. Расхождение номера и линии зафиксировано в `AUDIT.md`.
