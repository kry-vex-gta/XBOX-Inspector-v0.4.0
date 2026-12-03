# Third-Party Components

This directory contains imported or adapted third-party source components used by the XBOX-Inspector workspace.

Each component must retain:

- its upstream copyright notices;
- its original license;
- any required attribution;
- the local integration record;
- the applicable redistribution conditions.

## License model

The repository contains components under multiple licenses.

GPL-covered engine and translator components are distributed under:

```text
GPL-3.0-or-later
```

Independent crates and dependencies may use MIT, Apache-2.0, BSD, Zlib, or other licenses. Those licenses remain applicable to the corresponding component.

The root `LICENSE` file contains the GPL-3.0-or-later text used for GPL-covered project components. The complete dependency and component mapping is available in:

```text
licenses/
ATTRIBUTION.md
engine/MODULES.md
```

Do not treat the presence of an MIT-licensed dependency as a license change for the GPL-covered engine or translator components.

## Redistribution

When redistributing a modified build:

1. retain the applicable copyright notices;
2. retain the original license files;
3. identify modified components;
4. provide the corresponding source where required by the applicable license;
5. include the relevant notices with the binary distribution;
6. do not remove third-party attribution.

Nothing in this directory contains proprietary game assets or private runtime data.

## Shader translators (this folder)

All six are linked into `crates/xbs-shader`, which runs them as one cascade
(the first whose DXIL passes `dxil.dll` wins). Package names were made unique;
the code is otherwise as published.

| Folder | Origin | License | Shaders it won in the measured run |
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
Set-Location engine
$env:RUSTUP_TOOLCHAIN = "1.98.1-x86_64-pc-windows-gnu"
cargo build --release --locked -p victory --target x86_64-pc-windows-gnu
strip -o ..\crates\xbs-app\assets\xbs-engine.exe `
  target\x86_64-pc-windows-gnu\release\victory.exe
Set-Location ..
```

No game files, game archives, or proprietary game assets are included in this tree or embedded in `Inspector.exe`.
