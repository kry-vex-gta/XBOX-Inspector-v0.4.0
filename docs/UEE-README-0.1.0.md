# XBOX-Inspector — Unified Execution Engine (UEE) 0.1.0

Новая архитектурная линия XBOX-Inspector. **UEE 0.1.0 — версия нового движка**, начатая на базе
исторической поставки XBOX-Inspector 0.6.0 (см. «История»). Это не официальный продукт Microsoft,
Xbox, Rockstar Games или Take-Two и не связан с ними.

## Что реально есть

| Крейт | Назначение | Статус |
|---|---|---|
| `uee-core` | Ошибки (NOT_IMPLEMENTED, INVALID_ABI, MISSING_CAPABILITY, INVALID_PACKAGE, NOT_AUTHORIZED, RESOURCE_UNAVAILABLE, INVALID_STATE, GUEST_FAULT), lifecycle Select→Validate→Prepare→Initialize→Execute→FrameLoop→Shutdown/Recover с трассой | тесты PASS |
| `uee-pe` | PE32+/x64: парсер, маппинг, релокации, импорт/экспорт/TLS, синтетические fixtures | тесты PASS + оракул загрузчика Windows |
| `uee-exec` | **Execution backend**: capability table, W^X, VirtualAlloc, релокация, IAT, защита секций, TLS callbacks, вызов entry | собственный fixture исполняется entry→exit |
| `uee-d3d12` | **Графическое ядро D3D12** (raw COM): device, queue, fence, PSO, RTV, barriers, offscreen render, readback, GPU timestamps, DXGI VRAM budget; CPU-эталонный растеризатор | readback = эталон на RTX 5060 |
| `package-gate` | 8 статусов выбора пакета, SHA-256, deny-by-default | тесты PASS |
| `uee-cli` | `selftest`, `pe-check`, `gate`, `launch`, `make-fixture`, `gpu-proof`, `gpu-bench` | e2e-тесты PASS |

Внешних crate-зависимостей нет: только `std` и системные DLL Windows (d3d12, dxgi, d3dcompiler_47).
Весь код репозитория написан в рамках UEE 0.1.0.

### Чего нет (честно)

- Present/swap chain, окно, ввод, звук, 3D с depth, MSAA, compute, стриминг ресурсов, BCn.
- Исполняются только собственные fixtures с контрактом `u64 entry(void)`; GDK/Xbox-импорты → `MISSING_CAPABILITY`.
- GUI не изменён: исходники 0.6.0 отсутствуют → [docs/GUI-INTEGRATION-PATCH.md](docs/GUI-INTEGRATION-PATCH.md).
- Инсталлятора нет. D3D12 debug layer на этой машине недоступен.

Подробно: [docs/STATUS.md](docs/STATUS.md).

## Целевой профиль GTA VI: BLOCKED_AUTHORIZATION

Профиль `gta6-xbox-series` всегда даёт `BLOCKED_AUTHORIZATION` (`NOT_AUTHORIZED`, exit 14):
у инструмента нет механизма проверить законность доступа. Файлы такого пакета не открываются
(gate проверяет только наличие); `uee pe-check` отказывается разбирать файлы внутри такой папки.

## Запуск (разработчик)

```powershell
.\scripts\start.ps1                                     # сборка (--locked --offline) + selftest
.\scripts\start.ps1 make-fixture work\fixture
.\scripts\start.ps1 launch --package work\fixture       # исполнение в дочернем процессе, лог в work\logs
.\scripts\start.ps1 gpu-proof                           # D3D12 render + readback vs CPU-эталон
.\scripts\start.ps1 gpu-bench                           # A/B frames-in-flight, 3 повтора
```

Коды выхода: 0 — успех, 2 — usage, 10–17 — классы `UeeError`.

## Проверка

```powershell
cargo test --workspace --locked
```

## История: XBOX-Inspector 0.6.0

Поставка `XBOX-Inspector-0.6.0-win64.zip` (sha256 `de2c4c02…3066`) содержит пустую `sources/`,
бинарник GUI, внешний `xcl.exe` (сторонний, со своей лицензией) и DXC. Заявленные в ней результаты
не воспроизводимы без исходников и в UEE не переносятся. Запуск в 0.6.0 шёл через внешний `xcl.exe`.

Лицензия: MIT (см. LICENSE).
