# XBOX-Inspector — Public Distribution

This directory is a sanitized publication copy of the XBOX-Inspector source tree.

## Included

- the Rust workspace;
- the `xbs-engine` source tree;
- Windows x64 build and staging scripts;
- Direct3D 12 and DirectStorage interface code;
- shader translation and validation components;
- third-party notices and dependency license records;
- documentation, reports, tests, and source indexes;
- the Windows x64 delivery artifact `Inspector.exe`.

## Excluded

The publication copy does not include:

- Cargo build output directories;
- local runtime work directories;
- temporary logs;
- crash dumps;
- ETL traces;
- debugger session files;
- credentials or access tokens;
- machine-specific absolute paths;
- private package data;
- unrelated launcher or user-interface projects;
- game archives or proprietary game assets.

## Reproducibility

The executable included in this directory is a convenience delivery artifact.

The authoritative build process is the source workspace together with the pinned manifests and `Cargo.lock`.

Recommended checks:

```powershell
cargo fmt --all -- --check
cargo check --workspace --locked --offline
cargo test --workspace --locked --offline
cargo build --release --locked --offline
```

The exact result can depend on the installed Rust toolchain, Windows SDK, compiler target, and host hardware.

## Path hygiene

Do not commit:

- absolute user paths;
- local usernames;
- access tokens;
- credentials;
- private crash dumps;
- runtime package files;
- generated build directories;
- unreviewed binary artifacts.

## Licensing

The root `LICENSE` file contains the GPL-3.0-or-later license text used for GPL-covered engine and translator components.

Independent crates and third-party dependencies may use different licenses. Their notices are retained in:

```text
licenses/
third_party/
ATTRIBUTION.md
engine/MODULES.md
```

Review the applicable notice before redistributing a modified component.
