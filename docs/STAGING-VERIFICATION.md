# Staging verification

`scripts/stage-inspector.ps1` produces the single delivery file:
- built at `target\release\XBOX-Inspector.exe`;
- staged as `<package root>\Inspector.exe`.

The source tree (`ggg\xbox-inspector-v0.4.0`) is for developers. Only `Inspector.exe` goes into the game folder. It carries the shim and the DirectStorage runtime inside itself and writes them, hash-verified, to a fresh run directory under `%LOCALAPPDATA%\XBOX-Inspector\work\` on every launch.

## Steps

1. **Package detection, deny by default.**
   - The root must exist and contain `MicrosoftGame.Config`, `appxmanifest.xml` and `game_scarlett_master.exe`.
   - Otherwise: `package_gate_failure`, exit 3, nothing is copied.
2. `cargo build --release --locked --offline`: the whole workspace, because the shim must carry the workspace's unified features.
3. Copy `target\release\xbs_shim.dll` to `crates\xbs-app\assets\xbs_shim.dll`.
4. Release build again, so the app embeds the new asset.
5. **Verify the embedding:**
   - asset SHA-256 must equal the built shim's;
   - `XBOX-Inspector.exe embedded-info` (a static query) must report the same SHA-256.
6. **Destination check.** Open `Inspector.exe` without sharing. If any process holds it: `staging_blocked_destination_in_use`, exit 4. Nothing is killed.
7. **Copy without partial writes.**
   - Copy to `Inspector.exe.staging`.
   - Verify its SHA-256 (`staging_hash_mismatch`, exit 5, temporary file removed, destination unchanged).
   - Rename it into place.
8. **Before/after snapshot.** Game exe SHA-256, RPF/XVD size and time, the package's DLL list, and the `package-gate` source hashes. Any change, or a new DLL, is an error.
9. **Reports:** `work\staging-report.json` and `work\artifact-hashes.json`.

## Self-test (fixtures only)

```
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\stage-inspector.ps1 -SelfTest
```

Fixture packages live in `%TEMP%\xbs-stage-selftest-*`; the real package root is never touched. Result in `work\staging-selftest.json`:

| Scenario | Expected exit | Extra checks |
|---|---|---|
| missing root | 3 | — |
| missing entry | 3 | — |
| locked destination | 4 | previous file intact |
| hash mismatch (fault injection) | 5 | previous file intact, no `.staging` left |
| success | 0 | staged hash equals the source; only `Inspector.exe` added |

`Inspector.exe staging-selftest` checks the Rust side of the same contract on fixtures:
- package detection, rejection of a random folder, missing entry, entry resolution;
- shim copy verification and refusal on hash mismatch;
- unique run directories;
- a locked destination refused without a partial write.

## Last results (2026-12-02)

- Staging: staged.
  - `Inspector.exe` `d45a6accd9b9fc00474725979ec33136228ab48774c5e0ba7bf0999ba6c6f4e6`;
  - embedded shim `7750bd83d6f83fe129767b736e6f46f76c1d0f2146c9a67f8f5c9d16f4ef830f`.
- Game exe `e95020b2…08993`: unchanged before and after.
- Self-test 5/5. `staging-selftest` 8/8.
