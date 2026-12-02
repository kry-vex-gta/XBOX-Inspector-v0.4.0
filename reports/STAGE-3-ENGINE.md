# Stage 3 — xbs-engine (2026-12-02)

PC: Ryzen 5 5600X, GeForce RTX 5060 8 GB (driver 610.88), 32 GB DDR4, Windows 11.
Frame generation: off in every run. Upscaler: off (native resolution, Series X quality).
FPS: the engine's own presentation counters (every 5 s), real presented frames only.

## What runs now

`Inspector.exe` in the game folder, double-clicked:
1. writes the embedded **xbs-engine** (one runtime, `engine/`, modules of every project: `engine/MODULES.md`) to `%LOCALAPPDATA%\XBOX-Inspector\runtime\…`;
2. first start: supervised precompile of every shader and pipeline (429 s on this PC; stall guard 15 min, resume from cache);
3. memory pre-flight: names the programs that hold RAM/VRAM;
4. memory governor and 8 GB profile;
5. plays the title; window named **XBOX-Inspector v0.4.0** (the title's region name "Americas" is no longer shown).

Shader compiler (`Inspector.exe compile-shaders`): six translators in one cascade
(mandy leonida, VIctory-NVIDIA, foxhound, belobug, VIctory-xmem, DexNom), dxil.dll validation:
**26,328 of 26,594** containers (shaders.rpf + 91 embedded in the exe and DLLs). Not translated:
195 GI voxelization geometry shaders (no bitcode in the console container, no engine supports GS)
and 71 mesh shaders whose output exceeds D3D12's 32 KB limit.

## Measured

| Run | Intro / menus (before 3D) | 3D world | Conditions |
|---|---|---|---|
| 20261202-160513 (first, no precompile) | 370–600 FPS, dips to 31 FPS while pipelines were made | not reached (1,261 pipelines refused: driver out of memory) | — |
| 20261202-162023 (precompiled) | **16 samples, min 63.3, median ~610 FPS** | 0.1 FPS, world drawing 60–120 draws, textures over budget | VRAM 7.8 of 8.1 GB used by other programs before start |
| 20261202-170939 (xbs-engine, in-PC textures, held picture, OOM deferral, governor) | 612–713 FPS intro, 229–409 menus; one loading transition 41 FPS | **3.5 FPS at 764 draws**, then 0.1–0.2 FPS at 400–1,050 draws | system commit 1.2 GB free of 74.8 GB: two Python processes held 26.5 GB |

## Why 3D is not at 10 FPS yet on this PC (measured, not guessed)

In the last run the engine's memory guard put off pipeline compiles 4,096 times with
"the commit left would fall under its floor" (free commit 966–1,806 MB). Without those
pipelines up to 1,233 draws a frame are dropped and the title waits ~10 s a frame.

Processes holding commit during the run:
- the game, 17.7 GB;
- `python.exe` (pid 6024), 15.8 GB;
- `pythonw.exe` (pid 31740), 10.7 GB;
- other Python processes, ~2.5 GB.

Before the start, other programs also held 7,024 of the card's 8,151 MiB
(the Python process on the GPU, another running game `TOTClient`, browsers).

Inspector does not close other people's programs. The next measurement needs them closed.

## Modules added in this pass

| Module | From | Effect seen in the log |
|---|---|---|
| OOM deferral | XBOX-Inspector | "driver out of memory making a pipeline: put off, made again later": pipelines no longer refused for the run (was 1,197–1,261) |
| Held picture | foxhound + our OOM trigger | "the picture stays as it was while the pipelines … are made", 149 waiting |
| Textures in the PC's memory | foxhound | in place; the card did not reach its line in this run |
| Memory governor | XBOX-Inspector | sets the levers from free VRAM |
| Window name | XBOX-Inspector | "XBOX-Inspector v0.4.0" |
| Pre-flight | XBOX-Inspector | named the programs and the 7,024 MiB already in use |

Game files: `game_scarlett_master.exe` SHA-256 `e95020b2…08993`, unchanged before and after every staging.

## Clean-PC runs (other programs closed: 36.8 GB commit free, 706 MiB VRAM in use before start)

| Run | Configuration | Intro / menus | 3D world |
|---|---|---|---|
| 20261202-173642 | governor v1 (2 pipeline workers), world pipelines not yet cached | min 50.5, median 344 | median 1.7, rising to **9.8–9.9** once the pipelines were made |
| 20261202-174701 | adaptive governor: 6 workers (by free commit), texture line 80 % | min 75.9, median 419 | **median 10.7, max 16.7** (82 samples); late dips to 2–5 with the card 435 MB over budget |
| run 3 | + belobug renderer ports 1, 2, 5, 7 | min 64.5, median 650 | median 3.9 (29 samples): **worse on this NVIDIA PC; ports stay off** |
| run 4 | + pool keeps 4 empty texture blocks, scaled to the budget | 289–885 (one 12.4 sample is the world-load transition) | **median 10.6, 9.5–13 across 58 samples at 1,100–7,500 draws**, max 16.3 |

Screenshot during run 4: the prologue scene fully textured, window title
"XBOX-Inspector v0.4.0 | 11 FPS 87.9 ms".

What limits the 3D rate now (run 4 log): the engine's submitting thread spends
74–120 ms a frame translating and synchronising the console's memory with the card,
while the card is ~40 % busy. 60 FPS needs that loop removed, not tuned — the
direction kelvaroq describes (the game's memory living on the card), which is the
next engine project, not a switch.

## FPS work after the first playable build

| Run | Change (one at a time) | 3D world |
|---|---|---|
| 4 | baseline: native 1440p | median 10.6 (58 samples) |
| 5 | scene 1080p, the title's own upscaler to 1440p (the console's scheme; no frame generation) | median 11.7 (87); collapse at the end with 11.3 GB of shared memory |
| 6 | + descriptor-heap hooks (`VICTORY_HEAP_HOOKS=1`: the title's heap stores say which slots they wrote, instead of 400,000 slots compared a frame) | **median 14.6 (95); the last ~60 samples 14.2–17.7, no collapse** |
| 7 | defaults now: run 6 + PC-memory textures let go after 10 s idle + green-probe scrub | 8 samples only, median 12.2 (too short to judge) |

Where the frame goes in 3D (run 4 log, 1440p): the card ~100 % busy, 69–110 ms of
GPU time per frame spread over many compute passes (lighting, GI); the submitting
thread 64 ms. Both limits are close, so both must fall for the next steps.

## Picture faults still open

- **Neon-green bright surfaces** (windows, lamps, lip highlights) and **black specks
  on skin**. Listed upstream as known and unfixed. Not ambient-probe garbage: the
  engine's chroma scrub (now on) does not remove them; the NaN scrub is on too.
  Suspects: the BCPack → BC6H decoder (HDR emissive textures; modes 13–14 use a
  non-standard bit order) and the 64-lane wave emulation on a 32-lane card. Next
  step: a diagnostics build with frame capture to find the pass that writes them.
