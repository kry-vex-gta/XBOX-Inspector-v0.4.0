# Third-party code inside Inspector.exe

`Inspector.exe` combines code from several projects. Because GPL-3.0-or-later
code is linked into it (the shader translators) and embedded in it (the
engine), the combined `Inspector.exe` is distributed under
**GPL-3.0-or-later**. The workspace's own crates stay MIT where they stand
alone.

## Shader translators (this folder)

All six are linked into `crates/xbs-shader`, which runs them as one cascade
(the first whose DXIL passes `dxil.dll` wins). Package names were made unique;
the code is otherwise as published.

| Folder | Origin | Licence | Shaders it won in the measured run |
|---|---|---|---|
| `leonida-shader` | mandy, `d3d12/crates/leonida-shader` | GPL-3.0-or-later | 26,273 |
| `nvidia-shader` | VIctory-NVIDIA, `crates/victory-shader` | GPL-3.0-or-later | 54 |
| `foxhound-shader` | foxhound, `crates/victory-shader` | GPL-3.0-or-later | 0 |
| `belobug-shader` | belobug (VIctory-Belobug-AMD), `crates/victory-shader` | GPL-3.0-or-later | 1 |
| `victory-shader` | VIctory-xmem, `crates/victory-shader` | GPL-3.0-or-later | 0 |
| `dexnom-shader` | DexNom RayTime (VIctory-main), `crates/victory-shader` | GPL-3.0-or-later | 0 |

`crates/xbs-shader/src/carve.rs` is a Rust port of mandy's `tools/shader_carve.py`.

## The engine

`engine/` holds **xbs-engine**, built from modules of several projects; the
list with the origin of each module is `engine/MODULES.md`. Our own changes to
those modules are also kept as patches in `patches/`. Rebuild:

```
cd engine
set RUSTUP_TOOLCHAIN=1.98.1-x86_64-pc-windows-gnu
cargo build --release --locked -p victory --target x86_64-pc-windows-gnu
strip -o ..\crates\xbs-app\assets\xbs-engine.exe target\x86_64-pc-windows-gnu\release\victory.exe
```

Nothing of the game is in this tree or in `Inspector.exe`.
