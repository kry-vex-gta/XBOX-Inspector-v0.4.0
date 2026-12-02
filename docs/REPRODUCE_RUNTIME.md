# Повторная проверка Unified Runtime

Собственный графический тест работает в Windows x64 с D3D12. Для проверки из
готового ZIP нужен сеанс Windows с графическим устройством. Rust и права
администратора для запуска готового приложения не требуются.

```powershell
.\Start-XBOX-Inspector.cmd
.\bin\XBOX-Inspector.exe selftest
.\bin\XBOX-Inspector.exe runtime-proof .\test-runtime
Get-Content .\test-runtime\runtime-evidence.json
```

Сборка с Rust и GNU binutils. В исходном ZIP указаны версии в
`rust-toolchain.toml` и `Cargo.lock`. Каталог `dist` создаётся упаковщиком.

```powershell
.\packaging\make-zip.ps1 -Binutils 'C:\путь\к\mingw64\bin'
```

Дополнительная проверка кадров с установленным официальным RenderDoc
1.47. Отдельная папка `test-capture` нужна для файлов инструмента. Все входы
заданы в коде Inspector. В следующем примере `$renderdoc` — полный путь
к `renderdoccmd.exe`.

```powershell
$capture = (New-Item -ItemType Directory '.\test-capture').FullName
$inspector = (Resolve-Path .\bin\XBOX-Inspector.exe).Path
$env:XBS_CAPTURE_RENDERDOC = '1'
& $renderdoc capture --wait-for-exit --opt-api-validation -c (Join-Path $capture 'fixture') $inspector runtime-fixture $capture
Remove-Item Env:XBS_CAPTURE_RENDERDOC
foreach ($file in Get-ChildItem $capture -Filter '*.rdc') {
    & $renderdoc convert -f $file.FullName -o ($file.FullName + '.xml') -c xml
}
python tools\verify_capture.py .\test-runtime $capture
```

Сценарий Python находится в исходном ZIP. Он независимо сверяет RGBA
с журналом обычного запуска, а затем проверяет GPU-захваты на наличие одного
Draw и одного Present для каждой сцены. Встроенный отчёт выше содержит
вывод мониторинга и исходные хэши двух кадров.
