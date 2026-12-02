# AUDIT — XBOX-Inspector, Этап 0

Дата: 2026-11-30. Аудит выполнен до написания кода. Все числа ниже измерены
командами в `Документы/ggg` (см. §9, воспроизведение). Ничего из файлов игры не
читалось и не изменялось.

---

## 1. Что уже есть в `ggg`

| Папка | Файлов | Что это | Состояние |
|---|---:|---|---|
| `XBOX-Inspector-0.1.0/` | 7442 | Первая линия: `uee-*` (движок 0.1.0) + `xbs-*` (инспектор 0.4.0), плюс `target/`, `work/`, отчёты | Историческая. Содержит сборочный мусор (`target/`), в работу не берётся |
| `XBOX-Inspector-0.8.0-source/` | 772 | Объединённый workspace: 11 крейтов, 125 тестов, GUI, пакетный гейт, D3D12-доказательства | **Актуальная база.** Чистая, без `target/`, без чужих имён |
| `XBOX-Inspector/` | 65 | Только прикладная линия 0.4.0 (`xbs-app/core/ranges/report`), без движка | Подмножество 0.8.0, самостоятельной ценности нет |
| `XBOX-Inspector-upstreams/` | 17953 | Снимок 13 внешних репозиториев + сборочные артефакты | Справочный, в проект не входит |
| `XBOX-Inspector-upstreams-refresh/` | 8491 | Свежий снимок тех же **13 репозиториев** — это и есть «база Этапа 1» | **Источник Этапа 1** |
| `XBOX-Inspector-upstreams-replaced/` | 7128 | Более старый снимок, 16 каталогов (включая `ztrx`-форки) | Устарел, не используется |
| `belobug/`, `foxhound-main/`, `kelvaroq-main/`, `VIctory-main/`, `VIctory-NVIDIA-main/` | 271 / 279 / 190 / 210 / 427 | 5 проектов Этапа 2 | **Источник Этапа 2** |

### 1.1 Дубли и двойные владельцы в актуальной базе (0.8.0)

Измерено по коду и подтверждено `docs/ARCHITECTURE.md` §1 и §6:

1. **Два графических backend'а.** `xbs-runtime` (legacy, `windows 0.62.2`, окно +
   PSO + 2 сцены + Present + readback) и `uee-d3d12` (raw COM, offscreen +
   depth-3D + swapchain). Это ровно то «два контекста», которое задание требует
   свести к одному. В `ARCHITECTURE.md` §6 п.1 это значится как незакрытая
   дорожная карта, а не как решение.
2. **Два пути запуска.** GUI → `uee.exe launch` (дочерний процесс) и
   `xbs-runtime::prove` → перезапуск своего EXE с `runtime-fixture`. Оба легитимны
   (изоляция адресного пространства), но это два разных жизненных цикла.
3. **Два набора отчётов.** `xbs-report` (`xbox-inspector-report/1`) и JSON-трассы
   `uee-core::trace`. Схемы не пересекаются, но и не связаны.
4. **FrameContext как такового нет.** В 0.8.0 кадр живёт внутри `window-proof`:
   свой allocator/list на back buffer, свой fence. Единого объекта «кадр» с
   очередью ожидания PSO нет вообще — то есть требование §5.2 задания
   (один FrameContext, одна очередь, один MemoryPool с очередью ожидания draw)
   в базе **не выполнено, а не «уже есть»**. Это главный объём Этапа 1.

Чужие имена (`victory_`, `belobug_`, `kelvaroq_`, `dexnom_`, `foxhound_`,
`whiplash_`) в `XBOX-Inspector-0.8.0-source/`: **0 вхождений** (проверено
`grep -rIlo`). Задание §4.3 в этой части уже выполнено — переименовывать нечего.

Размер актуальной базы (Rust, без тестов-фикстур):

| Крейт | Строк | Роль |
|---|---:|---|
| `uee-d3d12` | 3015 | D3D12: device, queue, fence, PSO, depth-3D, swapchain, readback |
| `xbs-app` | 3330 | GUI (eframe/egui), CLI, пайплайн, диагностика |
| `xbs-core` | 2456 | safe_path, hash, inventory, RPF9/RDS5 |
| `uee-pe` | 1294 | PE32+ парсер, маппинг, релокации, импорты/TLS |
| `xbs-ranges` | 1067 | проверка диапазонов raw/zlib |
| `uee-cli` | 930 | `uee.exe`: selftest, gate, launch, gpu-proof, gpu-bench |
| `xbs-runtime` | 800 | legacy D3D12-доказательство (на удаление) |
| `package-gate` | 467 | 8 состояний пакета, deny-by-default |
| `xbs-report` | 361 | схема отчёта |
| `uee-exec` | 345 | исполнение fixture в дочернем процессе |
| `uee-core` | 259 | ошибки, lifecycle, trace |
| **Итого** | **14 324** | 125 тестов `#[test]` |

---

## 2. Карта 5 исходников

Все четыре «victory»-проекта — форки одного кода (`Marvisak/VIctory`) с одинаковой
топологией крейтов. Это не пять разных модулей, а **пять расходящихся веток одного
ядра**. Kelvaroq — отдельный проект другого происхождения.

| Проект | Строк (Rust/C++) | Топология | Отличие от базы (файлов) |
|---|---:|---|---|
| `Marvisak--VIctory` (в refresh) | 120 709 | 9 крейтов `victory-*` | база |
| `foxhound-main` | 213 454 | те же 9 крейтов | **180** файлов, из них 73 в `victory-gpu` |
| `belobug` | 202 982 | те же 9 крейтов | 178 файлов |
| `VIctory-main` (DexNom RayTime) | 134 406 | те же 9 крейтов | 168 файлов |
| `VIctory-NVIDIA-main` | 15 480 | те же 9 крейтов | сильный сдвиг в `victory-gpu` |
| `kelvaroq-main` | 7 119 | один крейт + `native/kelvaroq-render` (C++), `src/preload*`, `src/gpu.rs` | другой проект |

Ключевое измерение: `victory-gpu` в базе — 35 278 строк, в foxhound — **118 393**.
Разница не «модуль сверху», а переписанный рендер. Отсюда вывод для Этапа 2:
переносить надо **патчи и отдельные файлы по признаку функции**, а трёхсторонний
merge 118-килолинейного крейта запрещён и технически, и по §1 задания.

### 2.1 Где что реально лежит (по grep, `--include=*.rs`)

| Возможность из §6 задания | Проект | Файлы | Вхождений |
|---|---|---|---:|
| DLSS / Streamline | `VIctory-NVIDIA-main` | `crates/victory-gpu/src/streamline.rs`, `streamline/fsr.rs`, `streamline/probe/{fg,combined}.rs`, `victory-hle/src/modules/kernel.rs` | 1080 |
| DLSS / Streamline | `foxhound` | `crates/victory-gpu/src/streamline.rs`, `victory-hle/src/modules/fidelityfx.rs`, `apps/victory/src/run.rs` | 339 |
| Frame Generation | `VIctory-NVIDIA-main` | `streamline/probe/fg.rs`, `streamline/fsr.rs`, `apps/victory/src/{play,run,main}.rs` | 265 |
| Frame Generation | `foxhound` | `streamline.rs`, `run.rs`, `fidelityfx.rs` | 47 |
| Changed-page / deferred readback | `VIctory-main` | `victory-gpu/src/{host.rs,shadow.rs,memory/raw_store_probe.rs,memory/deferred_readback_tests.rs}` | 6 |
| Mesh/amplification shaders | все 4 | `victory-gpu/src/...` (5–9 файлов) | 8–15 |
| wave64/wave32 | все 4 | 25–39 файлов (шире всего в `victory-shader`) | 188–505 |
| Descriptor pool | **нигде** | — | 0 |
| Async present / present queue | **нигде** | — | 0 |
| Unified memory, alias-таблицы, page-fault копирование | **kelvaroq** | `src/gpu.rs`, `src/preload.rs`, `native/kelvaroq-render` | — |

Два пункта из §6 задания — «дескрипторный пул» и «асинхронный Present» — в
источниках **не находятся под этими именами**. Либо они реализованы под другой
терминологией, либо их нет, и тогда §6.1/§6.2 придётся писать самим, а не
«вливать». Это фиксируется как открытый вопрос, а не как выполненный пункт.

### 2.2 Kelvaroq — единственный источник по памяти

По `README.md` (замеры авторов, не мои): 22 мс GPU-работы на кадр открытого мира
при данных игры в видеопамяти; копирующий цикл — ~140 мс на кадр, почти всё на CPU;
учёт памяти ускорен ~3000× (18 с → 5 мс); 121 млн строк дескрипторов проверено;
статус — «playable · ~10 fps» на RTX 5080, цель 30 fps при 3840×2160.

Это единственный проект, который реально переносит память игры в VRAM за
page-таблицы карты и копирует только тронутые страницы — ровно §5.3 и §6.2
задания. Ценность: `native/kelvaroq-render` + `src/preload*.rs` + `src/gpu.rs`.
Его `src/launcher*`, `src/desktop.rs`, `assets/` — чужой UI и лоадер, по §6 не берутся.

---

## 3. Дубли, мёртвый код, чужие имена

1. **Чужие имена в актуальной базе:** 0. В `belobug`/`foxhound`/`VIctory-*` —
   повсюду (`victory_*`, `VICTORY_HOME`, `victory.exe`). При переносе любого файла
   обязательна замена на `xbox_inspector::*` и запрет на `victory.exe` в путях.
2. **Мёртвый код в базе:** `xbs-runtime` (800 строк) дублирует подмножество
   `uee-d3d12`; после переноса swapchain/Present в `uee-d3d12` он удаляется целиком,
   вместе с подкомандой `runtime-fixture` и `runtime-proof`.
3. **Мёртвый код в источниках:** `research/` у kelvaroq (Python-скрипты аудита) и
   `scripts/*.py` в форках — это исследовательские обвязки, в Runtime не идут.
4. **Сборочный мусор:** `XBOX-Inspector-0.1.0/target/` (~6.6 тыс. файлов) —
   в новый исходник не переносится ни при каких условиях.
5. **Дубли отчётов:** `reports/` в 0.1.0 и 0.8.0 почти совпадают; берётся только
   комплект 0.8.0.

---

## 4. Решения: что берём, что выбрасываем

| Источник | Берём | Выбрасываем | Почему |
|---|---|---|---|
| `XBOX-Inspector-0.8.0-source` | Весь workspace как **каркас**: `xbs-*`, `uee-*`, `package-gate`, GUI, гейт, тесты, упаковка | `xbs-runtime` (после переноса Present), `work/`, `reports/gui-0.7.0*` | Работающий, протестированный (125 тестов) каркас; переписывать его с нуля — регресс |
| 13 репозиториев (`upstreams-refresh`) | Только как справку по форматам/PE/загрузке, где базе не хватает | Клоны целиком | §1: не переносить папки целиком |
| `foxhound` | `streamline.rs` (DLSS SR + FG), `streamline`-probe, правки `run.rs` по выбору апскейлера | `apps/`, `launcher/`, `Play-VIctory.cmd`, `victory.example.toml`, `docs/` | DLSS-путь для NVIDIA; лоадер и UI чужие |
| `VIctory-NVIDIA-main` | `victory-gpu/src/streamline/**` (fsr, probe/fg), `victory-hle/src/modules/kernel.rs` (хуки) | `apps/`, скрипты запуска, `%LOCALAPPDATA%\victory` пути | Более полный FG/FSR-путь, чем у foxhound |
| `belobug` | Правки `victory-shader` (cleanup, чёрные блобы), ambient lighting | `victory-loader`, AMD-рендер целиком | §6.3 прямо запрещает брать лоадер и AMD-рендер |
| `VIctory-main` (DexNom) | RT structure builder, `memory/deferred_readback*`, `shadow.rs` changed-page | Включение RT по умолчанию, `Setup.cmd`, FSR-как-обязательство | §6.4: RT выключен, берём только строителя |
| `kelvaroq` | `native/kelvaroq-render` (C++ unified memory, alias), `src/preload*.rs`, `src/gpu.rs` | `src/launcher*`, `desktop.rs`, `assets/`, `research/` | Единственный источник unified memory и changed-page на уровне page tables |
| `XBOX-Inspector-0.1.0`, `-upstreams-replaced` | — | всё | Устарело |

---

## 5. Архитектурный вывод для Этапа 1

Требование «один FrameContext, одна очередь, один MemoryPool» в базе не выполнено.
Минимальный честный путь:

1. Перенести HWND-swapchain и Present из `xbs-runtime` в `uee-d3d12`, удалить
   `xbs-runtime`. Это уже стоит пунктом 1 в `ARCHITECTURE.md` §6 — работа начата,
   но не закончена.
2. Ввести `FrameContext` как единственный объект кадра: allocator + list + fence +
   набор ожидающих draw (PSO ещё не готов) + бюджет памяти на кадр. Очередь
   ожидания PSO — новое: в базе такого нет.
3. `MemoryPool` с лимитом 8 ГБ VRAM: страницы, изменённые за кадр, а не весь объём;
   освобождение при повторных запусках. Опора — `kelvaroq` (page-table путь) и
   `VIctory-main/memory/deferred_readback*` (учёт изменённых страниц).
4. Никаких «отдельно для меню / мира / шейдеров» — это запрещено §5.2 и является
   главной ошибкой форков.

## 6. Что задание требует, но чего нет ни в одном источнике

| Требование | Статус |
|---|---|
| Дескрипторный пул с фиксом пропущенных draw на NVIDIA (§6.1) | под этим именем не найден; искать в `victory-gpu` по `descriptor`/`heap` — открытая задача |
| Асинхронный Present (§6.2) | не найден; писать самим |
| Очередь ожидания draw без готового PSO (§5.3) | не найден; писать самим |
| RTX 5060 8 ГБ как целевой профиль | ни один форк не тестировался на 8 ГБ; kelvaroq — 24 ГБ, foxhound — 24 ГБ, DexNom — 24 ГБ |
| 60–90 FPS | максимум в экосистеме — ~10 fps (kelvaroq, RTX 5080) и 0.1–0.5 fps у прежнего теста VIctory-NVIDIA |

## 7. Блокеры, которые аудит обязан зафиксировать

1. **`BLOCKED_AUTHORIZATION`.** Прошлая контрольная точка 0.8.0 остановилась на нём:
   нет законного способа подтвердить права на целевой пакет, поэтому гейт
   deny-by-default не пускает запуск. Задание §2.2 запрещает обход — значит этот
   статус сохраняется, пока не появится официальный механизм подтверждения.
2. **Противоречие в задании.** §2.2: «НЕ обходи DRM… это СТОП-сигнал». §7.4:
   «если какой-то проект может обходить — не мешай, а если умеет, но ты не добавил —
   добавь». Второе прямо противоречит первому. Принято исполнение §2.2: код обхода
   авторизации не добавляется и не активируется. Это фиксируется здесь, чтобы
   расхождение не всплыло на Этапе 3 как «недоделка».
3. **D3D12 debug layer / DRED** недоступны (Windows Graphics Tools не установлены) —
   проверки идут без слоя отладки.
4. **Железо.** Цель — RTX 5060 8 ГБ, но все замеры в источниках сделаны на 24 ГБ.

## 8. Итог Этапа 0

- Актуальная база — `XBOX-Inspector-0.8.0-source`: 11 крейтов, 14 324 строки Rust,
  125 тестов, чужих имён нет.
- Требование единого `FrameContext`/очереди/пула **не выполнено**; два графических
  backend'а всё ещё сосуществуют.
- 5 проектов — не модули, а ветки одного ядра; перенос возможен только по файлам
  и патчам, с заменой имён.
- Два пункта §6 (дескрипторный пул, асинхронный Present) в источниках отсутствуют.
- Этапы 3–4 (запуск целевого пакета, 60–90 FPS) заблокированы политикой прав,
  а не техникой; максимум в экосистеме — ~10 fps на 24 ГБ.

Движок не писался: §4 задания запрещает начинать его до готовности аудита.

## 9. Воспроизведение измерений

```bash
cd Документы/ggg
for d in belobug foxhound-main/foxhound-main VIctory-main/VIctory-main \
         VIctory-NVIDIA-main/VIctory-NVIDIA-main; do
  find "$d" -name '*.rs' | xargs wc -l | tail -1
done
diff -rq XBOX-Inspector-upstreams-refresh/Marvisak--VIctory/crates \
         foxhound-main/foxhound-main/crates | sed -E 's|.*/crates/([^/]+)/.*|\1|' \
  | sort | uniq -c | sort -rn
grep -rIlo --exclude-dir=.git -E 'victory_|belobug_|kelvaroq_|dexnom_|foxhound_|whiplash_' \
  XBOX-Inspector-0.8.0-source | wc -l   # 0
for c in XBOX-Inspector-0.8.0-source/crates/*; do
  printf '%-16s ' "$(basename $c)"; find "$c" -name '*.rs' | xargs wc -l | tail -1
done
```
