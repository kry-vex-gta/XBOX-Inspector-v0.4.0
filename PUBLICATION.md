# XBOX-Inspector — publication bundle

This folder is a publication-ready copy of the project for source review and forks.

Included:

- `Inspector.exe`;
- the Rust workspace and source crates;
- `engine` source materials;
- `assets`, `scripts`, `tools`, `third_party`, `licenses`;
- documentation, reports and attribution files;
- source materials required by forks.

Excluded from this copy:

- root and nested Cargo `target` directories;
- local `work` directories;
- temporary logs, dumps, ETL files, temporary files and backup files;
- local crash/debug/stdout/stderr/shim journal files;
- CI workflow files that are not required for the published source bundle.

The source workspace was not modified. This copy contains neutralized documentation paths and does not contain user-specific runtime reports. The executable is included for convenience; a reproducible build remains the authoritative way to produce it from the pinned `Cargo.lock`.

Build checks:

```powershell
cargo fmt --all -- --check
cargo check --workspace --locked --offline
cargo test --workspace --locked --offline
cargo build --release --locked --offline
```

Do not commit local absolute paths, runtime logs, memory dumps, credentials, tokens or machine-specific reports to a fork.
