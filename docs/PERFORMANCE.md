# Performance evidence — 0.8.0 checkpoint

Host: Ryzen 5 5600X, RTX 5060 8 GB (driver `32.0.16.1088`), 32 GB RAM, Windows x64, 60 Hz display. The separate 0.7.0 baseline records `cargo -Vv`, `rustc -Vv`, display driver and build logs. The supplied 0.7.0 `gpu-bench.json` reports approximately 2,156 vs 3,475 **offscreen** FPS on its 1920×1080 fill workload; these numbers are neither windowed nor a performance prediction for any title.

`uee window-proof` performs one Draw of 12 triangles per frame, logs successful Present returns, and writes the actual back-buffer RGBA bytes and SHA-256. It presents six poses at 320×240 and six at 384×272 after `ResizeBuffers`. The swap chain is double-buffered `R8G8B8A8_UNORM`, flip-discard, sync interval 1, no tearing flag. CPU time includes synchronous fence and readback; the GPU timestamp delta covers graphics commands before the copy. The measured Present return cadence is not display cadence, guest-rendered FPS, or a performance acceptance result. No performance optimization is claimed.

```powershell
python .\tools\verify_window_checkpoint.py --out .\work\performance-recheck
```

The script records three separate proof runs and validates `frames.csv`, back-buffer hashes and GPU/CPU agreement. `gpu-bench` repeats the existing offscreen A/B test after its warm-up; the window proof is intentionally a correctness test with no discarded warm-up sample. Use [GPU_EVIDENCE.json](../reports/GPU_EVIDENCE.json) for the recorded artifacts. An eventual gameplay test must measure displayed and guest-rendered frames separately, confirm identical quality and workload, and record frame-time percentiles, 1% low, VRAM, CPU/GPU bottlenecks and audio synchronization for three comparable repeated runs.