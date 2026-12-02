# XBOX-Inspector 0.4.0

Один файл, `Inspector.exe`, запускает Xbox Series-сборку игры на Windows-ПК.
Положите его в папку игры (рядом с `game_scarlett_master.exe`) и запустите
двойным щелчком. Всё нужное — движок, компилятор шейдеров, профили памяти —
находится внутри этого файла. Файлы игры только читаются и не изменяются.

Эта папка — исходный код инструмента для разработчиков, которые хотят
изучить его, собрать сами или сделать форк (в том числе под другую ОС).

## Что происходит при двойном щелчке

1. Встроенный движок **xbs-engine** записывается (с проверкой SHA-256) в
   `%LOCALAPPDATA%\XBOX-Inspector\runtime\…\Inspector.exe`. В папку игры
   ничего не пишется.
2. Проверка перед запуском: какие программы занимают ОЗУ и видеопамять.
3. Первый запуск: прекомпиляция всех шейдеров и пайплайнов (на R5 5600X +
   RTX 5060 — около 7 минут). Сторож перезапускает зависший шаг через 15 минут
   без вывода; продолжение идёт с кеша.
4. Регулятор памяти под видеокарту (8 ГБ: потоки сборки пайплайнов по
   свободной памяти, линия текстур 80 %, текстуры сверх неё — в ОЗУ, удержание
   кадра на время сборки пайплайнов).
5. Игра. Окно называется **XBOX-Inspector v0.4.0**. Генерация кадров
   выключена всегда (`--framegen` отклоняется), апскейлер выключен —
   родное разрешение.
6. FPS считается по реально показанным кадрам и пишется в
   `%LOCALAPPDATA%\XBOX-Inspector\work\play-<время>\fps-report.json`
   отдельно для интро/меню и для 3D-мира.

## Структура исходника

| Папка | Что там |
|---|---|
| `engine/` | **xbs-engine** — движок, который запускает игру: загрузчик PE, эмуляция консольных модулей, перевод команд GPU в Direct3D 12. Собран из модулей нескольких проектов, см. [`engine/MODULES.md`](engine/MODULES.md). |
| `crates/xbs-app/` | Сам `Inspector.exe`: запуск, прекомпиляция, регулятор памяти, замер FPS (`src/engine.rs`), диагностика, GUI. |
| `crates/xbs-shader/` | Компилятор шейдеров: вырезает шейдеры из `shaders.rpf` и бинарников пакета, переводит GFX10 → DXIL каскадом из шести трансляторов, проверяет и подписывает через `dxil.dll`. |
| `third_party/` | Шесть трансляторов шейдеров (mandy, VIctory-NVIDIA, foxhound, belobug, VIctory-xmem, DexNom), см. [`third_party/README.md`](third_party/README.md). |
| `crates/xbs-shim/`, `crates/xbs-dstorage-abi/` | Ранний путь запуска через прокси консольных DLL (`Inspector.exe launch`), оставлен для диагностики. |
| `crates/xbs-core`, `xbs-ranges`, `xbs-report`, `uee-*`, `xbs-render`, `xbs-upscale`, `package-gate` | Разбор пакета, RPF/RDS, PE, отчёты, собственный тестовый рендерер. |
| `patches/` | Наши изменения в модулях движка отдельными патчами (для форков). |
| `scripts/` | `stage-inspector.ps1` — сборка и выкладка `Inspector.exe` в папку игры с проверкой хешей. |
| `docs/`, `reports/` | Описание запуска, ABI DirectStorage, замеры по этапам. |

## Сборка

Нужны Rust (тулчейны из `rust-toolchain.toml` и `engine/rust-toolchain.toml`),
MinGW-w64 (`C:\msys64\mingw64\bin` в `PATH`), Windows SDK (для `dxil.dll`).

```powershell
# 1. движок
cd engine
$env:RUSTUP_TOOLCHAIN = "1.98.1-x86_64-pc-windows-gnu"
cargo build --release --locked -p victory --target x86_64-pc-windows-gnu
strip -o ..\crates\xbs-app\assets\xbs-engine.exe target\x86_64-pc-windows-gnu\release\victory.exe
cd ..

# 2. Inspector.exe (встраивает движок) и выкладка в папку игры
powershell -ExecutionPolicy Bypass -File scripts\stage-inspector.ps1 -PackageRoot "<папка игры>"
```

Тесты: `cargo test --workspace --offline`.

## Команды `Inspector.exe`

| Команда | Что делает |
|---|---|
| *(без аргументов, в папке игры)* | запуск игры движком xbs-engine |
| `play [--res 1440\|1080to1440\|4k] [--seconds N] [--set NAME=VALUE]` | то же с параметрами; `--seconds` — ограниченный замер |
| `bench [--seconds N]` | замер FPS с отчётом |
| `compile-shaders [папка] [--threads N] [--no-validate]` | компиляция всех шейдеров объединённым компилятором с отчётом |
| `launch …` | ранний путь через прокси DLL (диагностика) |
| `scan`, `exe-check`, `crt-audit`, `static-audit`, `abi-selftest`, `embedded-info` | статические проверки, процессы не запускаются |

## Портирование на другую ОС

Платформенно-зависимы три слоя:
- `engine/crates/victory-hle` — консольные API поверх Win32 (потоки, память,
  файлы, окна, ввод);
- `engine/crates/victory-gpu` — вывод в Direct3D 12 (на Linux — через
  vkd3d-proton или собственный бэкенд Vulkan);
- `crates/xbs-app/src/engine.rs` — запуск, запросы `nvidia-smi`/PowerShell
  для профиля памяти.

Компилятор шейдеров (`crates/xbs-shader`, `third_party/*-shader`) — чистый
Rust: он выдаёт DXIL и переносится без изменений; проверка через `dxil.dll`
отключается флагом `--no-validate`.

## Измерено (R5 5600X, RTX 5060 8 ГБ, 32 ГБ, без генерации кадров, родное разрешение)

| Этап | FPS |
|---|---|
| Интро и меню | 50–775, медиана ≈ 340–610 по прогонам |
| 3D-мир, первый вход (пайплайны собираются) | 0,3–5 |
| 3D-мир, когда пайплайны собраны | 9,8–9,9 при ~5300 draw-вызовах на кадр |
| 3D-мир, сцена 1080p → 1440p апскейлером игры + перехват кучи дескрипторов | медиана 14,6, устойчиво 14–17,7 |

Подробно: [`reports/STAGE-3-ENGINE.md`](reports/STAGE-3-ENGINE.md).

## Лицензия

`Inspector.exe` объединяет код под GPL-3.0-or-later (движок и трансляторы),
поэтому распространяется под **GPL-3.0-or-later**. Самостоятельные крейты
этого репозитория остаются под MIT. Происхождение каждого модуля указано в
`engine/MODULES.md` и `third_party/README.md`. Ничего из файлов игры в этом
исходнике нет.
