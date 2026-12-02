# Интеграционный patch для существующего GUI XBOX-Inspector

**Статус: NOT APPLIED.** Исходники GUI 0.6.0 отсутствуют (`sources/` в архиве пустая), поэтому
GUI не изменялся и новый GUI не создавался. Этот документ — точный контракт, который нужно
применить к существующему коду окна выбора папки, когда исходники появятся.

## 1. Единственное визуальное изменение

На экране выбора папки, над/под существующим полем пути, **до** проверки пакета — один текстовый блок:

- RU: `package_gate::TARGET_WARNING_RU`
  «ТРЕБУЮТСЯ ПРАВОМЕРНО ПОЛУЧЕННЫЕ ФАЙЛЫ ПОДДЕРЖИВАЕМОГО XBOX-ПРИЛОЖЕНИЯ. Для целевого тестового сценария ожидается game_scarlett_master.exe. Наличие файла не подтверждает право на запуск»
- EN: `package_gate::TARGET_WARNING_EN` — через существующую систему строк локализации.

Требования: красный цвет в светлой и тёмной теме (контраст ≥ 4.5:1 к фону темы; например `#B00020`
на светлом, `#FF6B6B` на тёмном), иконка/префикс «⚠» или слово «Внимание», чтобы смысл не
передавался только цветом; accessible role `alert` / `LiveSetting=Assertive`, accessible name = текст.
Показывается только для профилей с `warning_ru = Some(..)`; для остальных — существующая нейтральная подсказка.
Тема, шрифты, кнопки «Выбрать папку» и «Запустить», расположение окон — **без изменений**.

## 2. Статус после выбора папки

GUI вызывает (in-process через крейт `package-gate`, или CLI):

```
uee gate <папка> --profile <id>      → одна строка JSON
```

Поля: `status` (одно из 8), `label_ru`, `label_en`, `detail`, `launchable`.

| status | Показ | Кнопка «Запустить» |
|---|---|---|
| PATH_NOT_FOUND | текст + иконка ошибки | disabled |
| FILE_NOT_FOUND | текст + иконка ошибки | disabled |
| FILE_PRESENT_UNVERIFIED | текст + иконка предупреждения (НЕ зелёная галочка) | disabled |
| UNSUPPORTED_FORMAT | текст + иконка ошибки | disabled |
| BLOCKED_AUTHORIZATION | текст + иконка блокировки | disabled |
| PACKAGE_VALIDATED | текст + иконка информации | disabled |
| MISSING_CAPABILITY | текст + список `detail` | disabled |
| READY_FOR_AUTHORIZED_TEST | текст + иконка успеха | **enabled** |

Только `launchable == true` включает кнопку.

## 3. «Запустить»

```
uee launch --package <папка> --profile <id> [--timeout-ms N] [--log-dir <dir>]
```

Код выхода: 0 — успех; 11 UNSUPPORTED_FORMAT/INVALID_ABI; 12 MISSING_CAPABILITY; 13 INVALID_PACKAGE;
14 NOT_AUTHORIZED; 15 RESOURCE_UNAVAILABLE; 17 GUEST_FAULT (crash/timeout гостя).
Путь к JSON-логу печатается в stderr (`[uee] log: ...`). Отмена = завершение процесса `uee`; гость
исполняется в дочернем процессе и завершается вместе с ним по таймауту.

Приватность: путь пакета остаётся только в локальном логе; сетевых вызовов нет.

## 4. GUI-тесты, которые нужно добавить вместе с patch

1. Пустая папка → FILE_NOT_FOUND, красное предупреждение видно, «Запустить» disabled.
2. Только EXE → FILE_PRESENT_UNVERIFIED, не зелёная галочка.
3. `uee make-fixture <dir>` + профиль `uee-fixture` → READY_FOR_AUTHORIZED_TEST → «Запустить» → exit 0.
4. После закрытия GUI нет процессов `uee.exe`.
