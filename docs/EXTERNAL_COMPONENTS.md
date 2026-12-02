# Происхождение внешних компонентов

Ревизии и лицензии зафиксированы в [sources.lock](../sources.lock).
Проверка лицензий относится к указанным снимкам. Функциональные
утверждения README внешних проектов остаются заявлениями авторов.

| Проект | Код в поставке | Результат |
| --- | --- | --- |
| [XCL](https://github.com/ivall/xcl/tree/64b3f35599bb7102f55d640e1a791e7d6dd3b175) | Нет | Остался отдельным процессом через существующий адаптер. Локальные эксперименты выполнены в своей временной копии XCL. |
| Leonida | Нет | Лицензия GPLv3 задокументирована в исследовании 0.3.2. Текущее обращение к репозиторию вернуло 404. Новый коммит и обновлённая лицензия не подтверждены. |
| [Xbox2Windows](https://github.com/R0Y00/Xbox2Windows/tree/f4a6caf4ad72b911ffeb3f4490bfac7828fda171) | Нет | MIT подтверждена по файлу лицензии. Самостоятельный запуск этим проектом не проверялся. |
| [OpenScarlett](https://github.com/californiaAlmonds/OpenScarlett/tree/bda9242f37ab45091b6d11cd6d6c1e0729cb4d60) | Нет | MIT подтверждена. Vulkan бэкенд не нужен для текущего Windows D3D12 стенда. |
| [ScarlettX](https://github.com/Freminet/ScarlettX/tree/01c642cf62a6d9978f535e2c438c488ebcb4cd39) | Нет | Проверенная лицензия отсутствует в материалах аудита. |
| [XValkyrie](https://github.com/sammwyy/xvalkyrie/tree/4e02c6815d254764a266a2de30994d96cfaef0b0) | Нет | GPLv3 подтверждена. Код, DLL и зависимости не переносились. |
| [RenderDoc](https://github.com/baldurk/renderdoc/releases/tag/v1.47) | Нет | Официальный диагностический инструмент, которым записаны собственные тестовые кадры. |
| [Microsoft GDK для Windows](https://github.com/microsoft/GDK) | Нет | Публичная PC-версия установочного пакета содержит SDK-библиотеку. [Документированный запуск GDK требует её линковки](https://learn.microsoft.com/en-us/gaming/gdk/docs/reference/system/xgameruntimeinit/functions/xgameruntimeinitialize?view=gdk-2610). |

Собственное графическое ядро написано на Rust. Привязки Win32/D3D12
получены из windows-rs. Компиляция шейдеров HLSL использует системный
D3DCompiler на Windows. Встроенные шейдеры, вершины и тестовая текстура
созданы в проекте. Закрытые SDK и исполняемые файлы игр в архивы не входят.
