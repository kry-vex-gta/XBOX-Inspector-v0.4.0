# Воспроизводимость 0.7.0

Цель: любой инженер с теми же входными файлами получает тот же результат без
сетевых загрузок и без «магии».

## 1. Зафиксированные входы

| Вход | Значение |
|---|---|
| Toolchain | `rust-toolchain.toml`: channel `1.100.0`, target `x86_64-pc-windows-gnu`, profile minimal |
| Cargo.lock | зафиксирован в репозитории (workspace 0.7.0) |
| Cargo registry | офлайн-кэш `%USERPROFILE%\.cargo\registry` с точными версиями из lock |
| MinGW binutils | `as.exe`, `dlltool.exe`, `ld.exe` (нужны для GNU import-library generation) |
| Python | 3.11+ (упаковка, только stdlib) |
| Шрифты | `assets/fonts/NotoSans-Regular.ttf` (sha256 в `sources.lock`), NotoSansSC |

Сборка выполняется `--locked --offline`; отсутствие крейта в кэше — ошибка, а не
повод скачать из сети.

## 2. Воспроизводимая сборка

```powershell
$env:PATH="C:\msys64\mingw64\bin;$env:USERPROFILE\.cargo\bin;$env:PATH"
git clone <repo> xbox-inspector && cd xbox-inspector
.\scripts\build-test.ps1
.\packaging\make-zip.ps1
```

`build-test.ps1` останавливается на первой ошибке и пишет JSON с хешами
артефактов в `work/logs/build-<ts>.json`.

## 3. Что считается доказательством воспроизводимости

1. `cargo test --workspace --locked --offline` → 99 PASS, exit 0.
2. `selftest` → 10/10, exit 0.
3. `runtime-proof` → `runtime-evidence.json` с `executable_sha256`, совпадающим с
   хешем запущенного EXE.
4. `gpu-proof` → `image_sha256` GPU == `reference_sha256` CPU для детерминированных
   сцен (triangle, fill); для quad4/1080p допускается Δ ≤ 1 LSB по каналу,
   coverage mismatch обязан быть 0.
5. Повторный прогон `gpu-proof` на той же машине даёт тот же SHA-256 кадра
   (детерминизм; проверяется тестом `deterministic_across_repeats`).
6. `SHA256SUMS` в ZIP: каждая строка проверяется распаковкой, набор файлов совпадает.

## 4. Известные источники недетерминизма

- Драйвер GPU и версия Windows влияют на 1-LSB различия растеризации; допуск
  зафиксирован в тестах, а не «подогнан».
- `frame time`/FPS зависят от нагрузки системы; отчёты содержат три повтора,
  медианы и разброс, а не одно «лучшее» число.
- `commit` в JSON — короткий git-hash на момент сборки (`build.rs`), для
  незакоммиченного дерева — `unknown`.
- Время (`timestamp_unix_ms`) намеренно не входит в критерии совпадения.

## 5. Проверка целостности поставки

```powershell
Get-FileHash .\dist\XBOX-Inspector-0.7.0-win64.zip -Algorithm SHA256
# внутри распакованной папки:
Get-Content SHA256SUMS
Get-FileHash .\bin\XBOX-Inspector.exe -Algorithm SHA256
Get-FileHash .\bin\uee.exe -Algorithm SHA256
```

`tools/verify_release.py` дополнительно: распаковывает ZIP, сверяет SHA256SUMS,
проверяет отсутствие `target/`, `work/`, абсолютных путей и `..` в записях,
затем гоняет матрицу фикстур на распакованном EXE.

## 6. Ограничения воспроизводимости

- Полный байт-идентичный EXE между машинами не гарантируется (GNU ld, порядок
  секций, версии binutils); гарантируется воспроизводимость поведения, тестов и
  проверяемых хешей артефактов.
- Отчёты GPU привязаны к адаптеру/драйверу; на другой GPU числа другие, тесты
  обязаны остаться PASS или дать объяснённый отказ.
