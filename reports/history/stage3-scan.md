# XBOX-Inspector 0.4.0 — отчёт проверки

- Схема: `xbox-inspector-report/1`
- Время (UTC): 2026-11-30T06:08:05Z
- Источник: `C:/Users/1/Documents/GTA6.Xbox.v1.0.2.1-CYBERLEEK`
- Файлов: **111** · логический размер: **224001114781 байт** (208.62 GiB (224001114781 B))

## Готовность к запуску

- Объявленный исполняемый файл: `game_scarlett_master.exe`
- Найден: **да
- TitleId: `7952987A` · StoreId: `9NL3WWNZLZZN` · версия: 1.0.2.1
- Слой совместимости: not_tested: XCL/ScarlettX are external layers; a full permitted package is required
- **Блокеры:**
  - Отсутствуют зависимости: xmem.dll, d3d12_xs.dll, MFPlat.DLL, MFReadWrite.dll, GameInput.dll, chad.dll, xg_xs.dll, XCRDAPI.dll, xapu.dll, AcpHal.dll
  - Статическая проверка. Тестовый запуск не выполнялся.

## Сводка ресурсов

| Показатель | Значение |
|---|---:|
| RPF9 контейнеров | 22 |
| RDS5 хранилищ | 57 |
| Дескрипторов ETPF | 357115 |
| Блоков RDS5 AVAILABLE | 918228 |
| Блоков RDS5 проверено (deep) | 0 |
| PE DLL | 16 |
| Bink записей проверено | 0 |
| Открытых ZLIB потоков найдено | 0 |
| Диапазонов VERIFIED_HASH | 0 |
| Из них встроенные проверки | 0 |
| Из них дополнительные индексы | 0 |
| Диапазонов VERIFIED_STREAM | 0 |
| Неподтверждённых диапазонов | 0 |

## Проходы (имя, режим, время, счётчики)

- **inventory+preflight** [metadata] 2026-11-30T06:08:05Z — files=111, logical_bytes=224001114781
- **rds5-tables** [metadata] 2026-11-30T06:08:05Z — blocks_available=918228, blocks_verified=0, descriptors=357115, stores=57
- **indexes** [bundled+additional] 2026-11-30T06:08:05Z — additional_ranges_verified_hash=0, bink_records_verified=0, bundled_ranges_verified_hash=0, ranges_unconfirmed=0, ranges_verified_hash=0, ranges_verified_stream=0

## Self-тесты метода: 10/10

- [x] zlib/normal — обычный поток: распаковка и длина совпали
- [x] zlib/zero-output — нулевой выход принят
- [x] zlib/bad-adler — битая контрольная сумма отклонена
- [x] zlib/truncated — обрезанный поток отклонён
- [x] zlib/concatenated — два сцепленных потока: хвост обнаружен
- [x] zlib/wrong-length — неверная ожидаемая длина отклонена
- [x] zlib/cap — превышение лимита расширения остановлено
- [x] zlib/dictionary — FDICT: требуется разрешённый словарь, поток не распакован
- [x] accounting/union — перекрывающиеся интервалы учтены один раз (35 байт)
- [x] zlib/unknown-signature — неизвестная сигнатура отклонена

## Примечания

- Закрытые каталоги RPF9 и XVD не расшифровывались; статус ENCRYPTED_OR_UNRESOLVED не устанавливает алгоритм шифрования.
- Полное хеширование всех файлов не выполнялось в этом проходе.

Статусы не означают полной расшифровки: закрытые каталоги RPF9 остаются ENCRYPTED_OR_UNRESOLVED.
