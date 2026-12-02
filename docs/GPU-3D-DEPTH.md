# GPU 3D: depth-тест и независимая CPU-верификация (uee-d3d12)

## 0.8.0 texture and window proofs

The offscreen array fixture uploads two RGBA8 layers, each with a 4×4 base level
and a supplied 2×2 mip. D3D12 supplies the buffer offsets, row pitches, and
unpadded row sizes via `GetCopyableFootprints`. The uploader copies each
subresource, transitions the image for pixel-shader sampling, and waits on the
queue fence before dropping the upload buffer. The shader selects an integer
layer and mip through root constants and uses bilinear clamp within that mip.

```powershell
cargo test -p uee-d3d12 --release --locked --offline --test depth3d depth_texture -- --nocapture --test-threads=1
```

The tests require hardware D3D12. They compare both original palettes and each of
the four array selections against the CPU sampler and z-buffer. Wrong-layer and
wrong-mip references are independent negative controls. This does not test mip
generation, automatic LOD, trilinear filtering, or selective live updates.
The separate windowed depth proof uses the same cube geometry without textures.
See [GPU evidence](../reports/GPU_EVIDENCE.json) for the measured results.

The sections below describe the original 0.7.0 offscreen depth proof.

Документ фиксирует, что реально реализовано в `crates/uee-d3d12` на стадии C/D:
3D-геометрия с depth-буфером на D3D12, CPU-эталон с z-буфером и тесты, доказывающие,
что глубина действительно участвует в конвейере. Всё измеренное ниже получено на
реальной машине (RTX 5060, драйвер 32.0.16.1088), а не выведено из спецификации.

Крейт остаётся **std-only**: raw COM через `extern "system"` (`d3d12.dll`, `dxgi.dll`,
`d3dcompiler_47.dll`, `advapi32.dll` только для чтения `DriverVersion` из реестра), без
крейтов `windows`/`windows-sys`. Единственная зависимость — `uee-core` (типы ошибок).

## 1. Что реализовано

| Компонент | Где | Суть |
| --- | --- | --- |
| Depth-ресурс `D32_FLOAT` | `gpu.rs::render_with` | `CreateCommittedResource` (DEFAULT heap, flags `ALLOW_DEPTH_STENCIL`, начальное состояние `DEPTH_WRITE`), clear value 1.0 |
| DSV heap | `gpu.rs::render_with` | `D3D12_DESCRIPTOR_HEAP_TYPE_DSV` (3), 1 дескриптор, `CreateDepthStencilView` |
| Depth-stencil state | `gpu.rs` | `DepthEnable=TRUE`, `DepthWriteMask=ALL`, `DepthFunc=LESS_EQUAL`, `StencilEnable=FALSE` (stencil-операции `KEEP`/`ALWAYS`) |
| PSO 3D | `gpu.rs::pso_ex` | `DSVFormat=D32_FLOAT`, `RasterizerState.CullMode=NONE`, `DepthClipEnable=TRUE`, `NumRenderTargets=1` (RGBA8) |
| PSO-негативный контроль | `gpu.rs::pso_ex` | то же, но `DepthFunc=ALWAYS` (фрагмент всегда проходит и пишет depth) |
| Root signature 3D | `gpu.rs::root_signature_constants` | один параметр `32BIT_CONSTANTS`, 32 DWORD, `b0`, `SHADER_VISIBILITY_ALL` |
| Сцена `Scene::DepthCube` | `lib.rs` | 8 вершин, 12 треугольников, 36 неиндексированных вершин, вращение от номера кадра |
| HLSL `vs_depth` | `lib.rs::SHADERS_HLSL` | берёт clip-координаты из `b0` (8 × float4), цвет — из статической таблицы |
| CPU-эталон | `depth3d.rs` | перспективно-корректный растеризатор с `LESS_EQUAL` z-буфером, top-left rule |
| Сравнение с допуском на рёбра | `depth3d.rs::compare_depth` | 1 LSB на канал вне рёбер, `mismatch_edge ≤ 0.5 %` |
| Тесты | `tests/depth3d.rs` | 7 тестов, включая негативный контроль и детерминизм |
| Evidence | `tests/depth3d.rs` | `work/evidence/depth3d-<unix_ms>.json` + 4 PPM-дампа |

2D-конвейер (`Triangle`, `Quad`, `Fill`) не изменён: у тех PSO `DSVFormat=UNKNOWN`,
`DepthEnable=FALSE`, depth-ресурс не создаётся и DSV не биндится.

## 2. Сцена, камера, матрицы

Геометрия — куб с полуребром `0.6` в мировых координатах, 8 вершин, у каждой свой RGB:

| # | позиция (x,y,z) | цвет RGB |
| ---: | --- | --- |
| 0 | (−0.6, −0.6, −0.6) | красный (1, 0, 0) |
| 1 | (+0.6, −0.6, −0.6) | зелёный (0, 1, 0) |
| 2 | (+0.6, +0.6, −0.6) | синий (0, 0, 1) |
| 3 | (−0.6, +0.6, −0.6) | жёлтый (1, 1, 0) |
| 4 | (−0.6, −0.6, +0.6) | пурпурный (1, 0, 1) |
| 5 | (+0.6, −0.6, +0.6) | циан (0, 1, 1) |
| 6 | (+0.6, +0.6, +0.6) | оранжевый (1, 0.5, 0) |
| 7 | (−0.6, +0.6, +0.6) | белый (1, 1, 1) |

12 треугольников заданы списком из 36 индексов в `depth3d::CUBE_INDICES`; GPU рисует
`DrawInstanced(36, 1, 0, 0)` как `TRIANGLELIST`, а вершинный шейдер разворачивает
`SV_VertexID → CUBE_IDX[]`. Порядок треугольников одинаков на CPU и GPU и важен только
для негативного контроля (при `DepthFunc=ALWAYS` побеждает последний нарисованный).

Камера — right-handed look-at: глаз `(0, 0, 3)`, цель — начало координат, up `+Y`,
взгляд вдоль `−Z`. Матрицы (row-major, вектор-столбец, `clip = P·V·M·v`):

```
V = translate(0, 0, -3)                      // z_cam = z_world − 3, w = −z_cam > 0
P = [[f/aspect, 0,        0,          0],
     [0,        f,        0,          0],
     [0,        0,        far/(near−far),  near·far/(near−far)],
     [0,        0,        −1,         0]]     // f = 1/tan(60°/2), near = 0.1, far = 10
M = Ry(yaw) · Rx(pitch)
yaw   = 0.55 + 0.043·frame   (рад)
pitch = 0.35 + 0.031·frame   (рад)
```

`P` отображает near-плоскость в `z_ndc = 0`, far-плоскость в `z_ndc = 1` (диапазон D3D).
`aspect = w/h`, поэтому кадры 320×240 и 192×108 дают разные проекции. Кадр 0 —
фиксированная поза верификации (`yaw=0.55`, `pitch=0.35`); каждый следующий кадр
поворачивает куб, так что `frames=1` и `frames=2` дают разные изображения. Куб при всех
углах целиком находится в пирамиде видимости (проверяется unit-тестом
`cube_stays_inside_the_frustum_for_rotating_frames` для кадров 0..40), поэтому
отсечение по near/far на CPU не реализуется — оно не нужно для этой сцены.

### Одинаковые клип-координаты на CPU и GPU

Ключевое решение верификации: матрица считается **только на CPU** в `f64`
(`depth3d::mvp_for_frame`), результат `P·V·M·v` округляется до `f32` один раз
(`depth3d::cube_clip_for_frame`) и передаётся GPU как 32 root-константы (8 × float4).
`vs_depth` не делает матричных умножений:

```hlsl
cbuffer DepthClip : register(b0) { float4 g_clip[8]; };
V vs_depth(uint id : SV_VertexID) { uint vi = CUBE_IDX[id]; V o; o.pos = g_clip[vi]; o.col = float4(CUBE_COL[vi], 1.0); return o; }
```

CPU-растеризатор использует те же самые `f32` значения. Поэтому расхождение GPU/CPU не
может возникнуть из-за разной матрицы, другого порядка умножений или FMA — только из-за
самого растеризатора (fill rule, интерполяция, округление UNORM8). Цвета вершин
(`CUBE_COLORS` / `CUBE_COL`) — точные двоичные значения (0, 0.5, 1), так что и здесь
расхождения литералов нет; совпадение таблиц индексов/цветов косвенно проверяется
негативным контролем (GPU-кадр `ALWAYS` сравнивается с CPU painter-эталоном, который
использует `CUBE_INDICES`/`CUBE_COLORS`).

## 3. Depth на GPU: формат, состояние, порядок команд и барьеров

* Формат: `DXGI_FORMAT_D32_FLOAT = 40` (полноценный float32 depth, без stencil-битов).
* Ресурс: `TEXTURE2D w×h`, `D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL`, clear value
  `{Depth = 1.0, Stencil = 0}`, начальное состояние `D3D12_RESOURCE_STATE_DEPTH_WRITE`.
* DSV: отдельный `D3D12_DESCRIPTOR_HEAP_TYPE_DSV` (не shader-visible, 1 дескриптор),
  `CreateDepthStencilView(resource, null, handle)`.
* PSO: `DSVFormat = D32_FLOAT`, `DepthEnable = TRUE`, `DepthWriteMask = ALL`,
  `DepthFunc = LESS_EQUAL`. `LESS_EQUAL` выбран (а не `LESS`), чтобы совпадать с
  CPU-сравнением `z ≤ z_buffer` и порядок совпадающих по глубине фрагментов был
  определён; в самой сцене совпадающих глубин нет, поэтому выбор на результат не влияет
  и зафиксирован в evidence (`depth.func = "LESS_EQUAL"`).
* `CullMode = NONE` намеренно: обе стороны куба растеризуются, видимость решает z-буфер.
  Это делает негативный контроль осмысленным — при отключённом depth-тесте задние грани
  «проступают» сквозь передние.

Порядок команд в одном кадре (command list):

```
Reset(allocator, PSO)                          // PSO: 2D или depth (LESS_EQUAL/ALWAYS)
BeginQuery(TIMESTAMP)
SetGraphicsRootSignature(root_depth)           // только для Scene::DepthCube
SetGraphicsRoot32BitConstants(0, 32, clip, 0)  // 8 clip float4 — фиксируется в command list
RSSetViewports / RSSetScissorRects
OMSetRenderTargets(1, &RTV, FALSE, &DSV)       // DSV только для 3D
ClearRenderTargetView(RTV, {0,0,0,1})
ClearDepthStencilView(DSV, DEPTH, 1.0, 0)      // только для 3D
IASetPrimitiveTopology(TRIANGLELIST)
DrawInstanced(36, 1, 0, 0)                     // число вершин: 3/6/36 по сцене
ResourceBarrier(RT: RENDER_TARGET → COPY_SOURCE)   // только последний кадр
CopyTextureRegion(readback ← RT)
ResourceBarrier(RT: COPY_SOURCE → RENDER_TARGET)   // только последний кадр
EndQuery / ResolveQueryData(TIMESTAMP)         // GPU-время кадра
Close → ExecuteCommandLists → Signal(fence)
```

Depth-ресурс создаётся в состоянии `DEPTH_WRITE` и за всю жизнь используется только как
DSV (clear/тест/запись), никогда не читается шейдером и не копируется, поэтому
**транзишена для него не требуется** — барьеризуется только render target перед readback
copy. Это осознанное ограничение: depth в evidence не читается (см. §9).

## 4. CPU-эталон (`src/depth3d.rs`)

Отдельный модуль, не использующий GPU-код. Для каждого треугольника:

1. `clip → NDC` делением на `w`, затем viewport-преобразование D3D:
   `sx = (x_ndc+1)·w/2`, `sy = (1−y_ndc)·h/2`, `z_ndc = clip.z/clip.w`,
   `inv_w = 1/clip.w` (в `f64`, значения берутся из тех же `f32`, что у GPU).
2. Отбраковка `w ≤ 0` (за глазом) и вырожденных треугольников (`area == 0`).
3. Нормализация обхода (как в `raster.rs`) и **top-left rule** для не-MSAA
   треугольников: сэмпл в центре пикселя `(px+0.5, py+0.5)`, ребро включается, если
   `e > 0` или (`e == 0` и ребро top/left). Это те же правила, что у растеризатора
   D3D11/12.
4. Бар. координаты `λ = e/area` в экранном пространстве.
5. **Depth**: `z = λ0·z0 + λ1·z1 + λ2·z2` — линейно в экранном пространстве. Это
   корректно: `z_ndc = a + b/w`, а `1/w` линейна в экранном пространстве, поэтому
   `z_ndc` линейна по экранным барицентрикам (именно так интерполирует железо).
   Фрагмент пишется, если `z ≤ z_buffer[i]` (LESS_EQUAL) и `0 ≤ z ≤ 1`.
6. **Цвет**: перспективно-корректно
   `c = Σλᵢ·cᵢ·inv_wᵢ / Σλᵢ·inv_wᵢ`, затем `round(c·255)` (`to_unorm8` из `raster.rs`,
   round-to-nearest). Альфа = 1.
7. Z-буфер инициализируется 1.0; цвет — `CLEAR = (0,0,0,1)`.

Режим `depth_test = false` воспроизводит PSO с `DepthFunc = ALWAYS`: сравнения нет,
цвет пишется в порядке отрисовки (painter's order) — это CPU-эталон негативного
контроля (`reference_depth_disabled`).

Публичный API модуля: `cube_clip_for_frame(frame, w, h) -> [[f32;4];8]`,
`cube_triangles(frame, w, h) -> Vec<DepthTri>`,
`rasterize_depth(w, h, clear, tris, depth_test) -> Vec<u8>`,
`rasterize_cube(w, h, clear, frame, depth_test) -> Vec<u8>`,
`compare_depth(gpu, cpu, clear, tol) -> DepthDiff`, а также константы
`CUBE_POSITIONS`, `CUBE_COLORS`, `CUBE_INDICES`, `DEPTH_FUNC`, `DEPTH_CLEAR`,
`YAW_BASE/YAW_PER_FRAME/PITCH_BASE/PITCH_PER_FRAME`, `FOV_Y_DEG`, `NEAR`, `FAR`.

## 5. Допуски и как они проверяются

Сравнение (`depth3d::compare_depth`) классифицирует каждый пиксель:

* **контрактный** — обе стороны согласны, что пиксель покрыт: цвет должен совпасть
  с точностью **≤ 1 LSB на канал**; `color_over_tolerance` обязан быть 0, иначе тест
  падает;
* **ребро** — стороны разошлись в классе «покрыт/фон» (следствие округления fill rule
  на границе треугольника): такие пиксели считаются в `coverage_mismatch`
  (`mismatch_edge`) и допускаются в количестве **≤ 0.5 %** пикселей кадра. Цвет на них
  не сравнивается (одна сторона там фон);
* покрытие (число непокрытых фоном пикселей) должно совпадать: тест дополнительно
  проверяет `|covered_gpu − covered_cpu| / total ≤ 0.5 %`;
* глубина в сравнении цвета не участвует — вместо этого работает негативный контроль
  (§6): если depth-тест сломан, цветовая картинка поменяется, что и проверяется.

Это ровно тот контракт, который заявлен в задаче: 0 mismatch вне рёбер + отчёт
`mismatch_edge ≤ 0.5 %`.

## 6. Негативный контроль

`DepthMode::Always` создаёт второй PSO, отличающийся **только** `DepthFunc`
(`LESS_EQUAL → ALWAYS`) и использующий тот же root signature/VS/PS/DSV. При
`ALWAYS` каждый фрагмент проходит и пишет depth, поэтому цвет определяется порядком
треугольников (задние грани перекрывают передние там, где нарисованы позже). Тест
`depth_test_changes_image` требует одновременно:

1. обычный кадр совпадает с CPU z-буферным эталоном;
2. кадр `ALWAYS` **отличается** от обычного (≥ 500 пикселей);
3. кадр `ALWAYS` совпадает с CPU painter-эталоном (`reference_depth_disabled`), т.е.
   разница вызвана именно depth-функцией, а не сломанным конвейером.

Измерено на 320×240: `differing_pixels = 6656` из `11484` покрытых (~58 %), что
визуально соответствует «проступившим» задним граням.

## 7. Измеренные результаты (RTX 5060, драйвер 32.0.16.1088)

Кадр 0, `frames=1`, `in_flight=1`, настоящий аппаратный D3D12-адаптер (крейт выбирает
первый адаптер без `DXGI_ADAPTER_FLAG_SOFTWARE`; на этой машине — NVIDIA RTX 5060,
vendor 0x10de, device 0x2d05).

| Размер | covered (GPU/CPU) | mismatch_edge | доля рёбер | max Δ канал | color mismatch вне рёбер | differing vs ALWAYS | GPU-время кадра |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 320×240 | 11484 / 11485 | 1 | 0.0013 % | 1 | 0 | 6656 | ≈0.028 мс |
| 192×108 | 2327 / 2327 | 0 | 0 % | 1 | 0 | 1347 | ≈0.011 мс |

SHA-256 RGBA кадра куба (кадр 0, 320×240):
`9459eda70aac809ba3c2c18b5bc62e4f4f21387a48138923146dae8f1aa929f6`

SHA-256 RGBA кадра без depth-теста (`DepthFunc=ALWAYS`, 320×240):
`d000563df225e23cf1b1fb89c384319ace2731d01b8fbe3a9c22eb90ab715fa7`

SHA-256 RGBA 192×108: normal `f8ce5fb3b7bd4504f9c3f7a6bcdf0ca0d87300aae645834feaf836e4b566251d`,
ALWAYS `16e42cb27cb9a12c522dec505f20a8a20068d9239f063ef1605f7de573b4fe19`.

Детерминизм: два прогона кадра 0 на одном устройстве, прогон с `in_flight=3` и прогон
на заново созданном устройстве дают один и тот же SHA-256. Единственное расхождение
с эталоном — 1 пиксель на ребре при 320×240 (0.0013 %, внутри допуска 0.5 %) — это
ожидаемое следствие разной точности fill-rule/округления, оно видно в отчёте как
`mismatch_edge`, вне рёбер расхождений ноль.

## 8. Тесты (`crates/uee-d3d12/tests/depth3d.rs`)

| Тест | Что доказывает |
| --- | --- |
| `depth_cube_matches_cpu_reference` | 320×240 и 192×108: попиксельное совпадение с CPU z-буфером (1 LSB, 0 mismatch вне рёбер), 12 треугольников, `frame_index=0` |
| `depth_test_changes_image` | негативный контроль: normal ≠ ALWAYS (6656 px), normal совпадает с z-эталоном, ALWAYS совпадает с painter-эталоном |
| `deterministic_across_repeats` | два прогона + `in_flight=3` + новое устройство → одинаковый SHA-256 |
| `depth_cube_rotates_with_frame_number` | кадр 1 отличается от кадра 0 и совпадает со своим CPU-эталоном (вращение настоящее) |
| `depth_mode_always_is_rejected_for_2d_scenes` | `DepthMode::Always` для 2D-сцены возвращает `INVALID_STATE` (не «молча игнорируется») |
| `sha256_known_vectors` | самописный SHA-256 проверен на эталонных векторах (крейт остаётся std-only) |
| `depth3d_evidence_written` | пишет evidence JSON + PPM и повторно проверяет все инварианты |

Unit-тесты в `src/depth3d.rs`: near/far → z_ndc 0/1; куб в frustum для кадров 0..40;
детерминизм кадра 0 и отличие кадров; CPU depth-эталон отличается от painter-эталона
(> 500 px); «ближний фрагмент побеждает независимо от порядка отрисовки»; проверка
перспективно-корректной интерполяции на аналитически известном пикселе (ожидаемые
180/30/45 против аффинных 128/64/64); проверка допусков `compare_depth`.

## 9. Evidence

Каждый прогон `depth3d_evidence_written` создаёт
`work/evidence/depth3d-<unix_ms>.json` (`work/` в `.gitignore`) и 4 PPM-дампа
(`<stem>-<w>x<h>-normal.ppm` и `-always.ppm`; P6, RGB, как в существующем коде дампов).
JSON содержит:

* `git` — `git rev-parse --short HEAD` + `+uncommitted`, если рабочее дерево грязное;
* `adapter` — имя, vendor/device id, dedicated VRAM;
* `driver_version` — `IDXGIAdapter::CheckInterfaceSupport` (на этом драйвере отдаёт
  `DXGI_ERROR_UNSUPPORTED`) с fallback на `DriverVersion` из class-ключа реестра
  `{4d36e968-…}`, сопоставленного по `DriverDesc`; на этой машине —
  `32.0.16.1088`;
* `debug_layer` — честно `unavailable: ... D3D12SDKLayers.dll not installed`
  (debug layer не установлен, поэтому валидационный слой D3D12 не проверял вызовы);
* `scene` / `depth` / `tolerance` — параметры сцены, формат depth и допуски;
* по каждому размеру: `sha256_rgba_normal`, `sha256_rgba_depth_always`,
  `covered_pixels`, `mismatch_edge`, `mismatch_edge_ratio`,
  `color_mismatch_outside_edges`, `max_channel_delta`,
  `differing_pixels_normal_vs_always`, `gpu_ms` (из существующих GPU timestamp-запросов),
  флаги совпадения с обоими CPU-эталонами;
* `repeat_sha256_rgba_frame0_320x240` — два повторных прогона (детерминизм);
* `ppm_files` — имена дампов.

Пример (сокращённо) находится в `work/evidence/depth3d-*.json` последнего прогона.

## 10. Как воспроизвести одной командой

```powershell
$env:PATH="C:\msys64\mingw64\bin;$env:USERPROFILE\.cargo\bin;$env:PATH"
Set-Location '<workspace>'
cargo test -p uee-d3d12 --release --offline --test depth3d -- --nocapture --test-threads=1
```

Полный пакет (включая 2D-регрессии):

```powershell
cargo test -p uee-d3d12 --release --offline
```

Если D3D12-устройства нет, GPU-тесты печатают `NOT_TESTED: no D3D12 device: ...` и
возвращаются без PASS-утверждения (это поведение существующих тестов, сохранено);
на этой машине все тесты идут по реальной ветке.

## 11. Ограничения (честно)

* **Нет MSAA**: `SampleDesc{count=1}`, растеризатор и CPU-эталон — только не-MSAA.
* **Нет текстур и сэмплеров в 3D**: цвета — вершинные атрибуты, PS возвращает `COLOR`;
  SRV/UAV/sampler в 3D-пути не используются, в root signature только константы.
* **Нет чтения depth-буфера**: D32_FLOAT не копируется в readback; корректность depth
  доказывается цветом + негативным контролем (проверка «цвет изменился ровно так, как
  предсказывает CPU z-буфер»). Прямая проверка значений z на GPU — не реализована,
  это следующий шаг.
* **Нет near/far-клиппинга на CPU**: сцена гарантированно целиком внутри пирамиды
  (unit-тест), треугольники, пересекающие near-плоскость, CPU-эталон не поддерживает.
* **CullMode=NONE** (намеренно, ради негативного контроля) и **нет индексированной
  отрисовки** (36 вершин non-indexed; индекс-лист разворачивается в VS).
* **Одна сцена, один depth-формат**: `Scene::DepthCube`, `D32_FLOAT`, FOV 60°, near 0.1,
  far 10, камера на фиксированной позиции. Это верификационный стенд, а не общий
  рендерер: RHI, материала, освещения, скелетной анимации в крейте нет.
* **Нет Present/swap-chain**: всё offscreen, единственный выход — readback.
* **Debug layer не установлен** (Graphics Tools), поэтому D3D12 validation layer не
  участвовал; корректность подтверждена тестами и сравнением с CPU, а не валидатором.
* **Драйвер читается из реестра**: `CheckInterfaceSupport` на этом драйвере возвращает
  `DXGI_ERROR_UNSUPPORTED`; fallback по `DriverDesc` надёжен для установленного
  NVIDIA-драйвера, но при нескольких адаптерах/переименованном `DriverDesc` может не
  найти ключ — тогда в evidence будет `unavailable: ...`.

## 12. Новый публичный API (uee-d3d12)

```rust
// lib.rs
pub enum Scene { Triangle, Quad, Fill { instances: u32 }, DepthCube }
pub fn reference_at(scene: Scene, w: u32, h: u32, frame: u32) -> Vec<u8>;
pub fn reference(scene: Scene, w: u32, h: u32) -> Vec<u8>;              // frame 0
pub fn reference_depth_disabled(w: u32, h: u32, frame: u32) -> Vec<u8>; // ALWAYS-эталон

// gpu.rs
pub enum DepthMode { Test, Always }                                     // Default = Test
pub fn Gpu::render_with(&mut self, scene: Scene, w: u32, h: u32, frames: u32,
                        in_flight: u32, depth: DepthMode) -> Result<FrameRun>;
pub fn Gpu::render(...) -> Result<FrameRun>;                            // = render_with(Test)
pub struct AdapterInfo { /* + */ pub driver_version: String, .. }
pub struct FrameRun { /* + */ pub triangles: u64, pub frame_index: u32, .. }

// depth3d.rs — см. §4
```

Существующий API `Gpu::render`, `reference`, `raster::*`, `perf::*` не изменён по
смыслу; `reference` теперь просто `reference_at(..., 0)`.
