# xbs-engine: what each project contributes

`xbs-engine` is the one engine `Inspector.exe` runs the title with. It is one
source tree, because modules of different forks only work together once they
are compiled against the same internal interfaces. Every module below states
where it comes from. All of them are GPL-3.0-or-later, and so is the
combined `Inspector.exe`.

| Area | Module | From | Where in this tree |
|---|---|---|---|
| Loader, PE mapping, console HLE (memory, DirectStorage, XApu, GameInput…) | skeleton | VIctory-NVIDIA (after Marvisak's VIctory) | `crates/victory-loader`, `crates/victory-hle`, `crates/victory-pe` |
| GPU command translation to D3D12, descriptors, residency | skeleton | VIctory-NVIDIA | `crates/victory-gpu` |
| Renderer ports 1, 2, 5, 7 (constants heap in place, descriptor-table stores reported, constant buffers read in place, heap journal) | renderer ports | belobug, merged upstream | `crates/victory-gpu/src/port*.rs`, `heap_marks.rs` (off until measured on this PC) |
| Textures made in the PC's memory when the card is full, brought back when it has room | in-PC textures | foxhound | `crates/victory-gpu/src/resource.rs` (`textures_in_pc`, `InPc`, `back_to_card`), `draw.rs` |
| The last whole picture held while a scene's pipelines are made (no black frames with subtitles) | held picture | foxhound, extended by us | `crates/victory-gpu/src/pipeline.rs::hold_present`, `host.rs` |
| A pipeline the driver refused for lack of memory is put off and made again, not refused for the run | OOM deferral | XBOX-Inspector | `crates/victory-gpu/src/memguard.rs::defer_driver_oom`, `pipeline/refused.rs` |
| Memory governor: the levers above sized from the card's free memory at start | governor | XBOX-Inspector | `xbox-inspector-v0.4.0/crates/xbs-app/src/engine.rs::memory_governor` |
| Window named "XBOX-Inspector v0.4.0" (not the title's region name) | window name | XBOX-Inspector (idea of kelvaroq's patch 0043) | `crates/victory-hle/src/modules/lifecycle.rs`, `crates/victory-gpu/src/host.rs` |
| 8 GB profile: two pipeline workers, 1536 MiB target reserve, synchronous recording | rig profile | VIctory-NVIDIA docs (`docs/windows-memory.md`) | `engine.rs::rig_switches` |
| Shader translation ahead of time: GFX10 → DXIL, six translators in one cascade, dxil.dll validation | shader compiler | mandy (leonida), VIctory-NVIDIA, foxhound, belobug, VIctory-xmem, DexNom | `xbox-inspector-v0.4.0/crates/xbs-shader`, `third_party/*-shader` |
| Supervised precompile (stall → restart, resume) | precompile | XBOX-Inspector | `engine.rs::precompile` |
| Memory pre-flight (what else holds RAM/VRAM) | pre-flight | XBOX-Inspector | `engine.rs::preflight` |

Not merged yet, with the reason:
- belobug's renderer port 6 (`VICTORY_PORT_GUARD`): it changes the guards'
  locking throughout `watch.rs`, which differs by 600+ lines between the
  forks; a port needs its own careful pass.
- kelvaroq's unified-memory layer: not public yet. Its 61 published patches
  target an older VIctory; the ones about textures (0002, 0015, 0028, 0054)
  are the next candidates.
- DexNom's texture streaming: measured on AMD only; to be compared on this
  PC before it replaces anything.

Rebuild:

```
cd engine
set RUSTUP_TOOLCHAIN=1.98.1-x86_64-pc-windows-gnu
cargo build --release --locked -p victory --target x86_64-pc-windows-gnu
strip -o ..\crates\xbs-app\assets\xbs-engine.exe target\x86_64-pc-windows-gnu\release\victory.exe
```
