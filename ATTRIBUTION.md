# Attribution and Component Provenance

XBOX-Inspector is an independent Rust implementation and integration project.

The repository contains original code, adapted code, documented interfaces, and third-party dependencies. Every imported or adapted component must retain its applicable copyright and license notice.

## Project components

The module origin and integration boundaries are documented in:

```text
engine/MODULES.md
third_party/README.md
licenses/
```

These files identify:

- the source project;
- the imported or adapted path;
- the applicable license;
- the local destination;
- integration changes;
- excluded components;
- redistribution notes.

## Standards and public specifications

The project uses public technical specifications and interfaces including:

- Portable Executable format documentation;
- Direct3D 12 and DXGI interfaces;
- DirectStorage interfaces;
- DXIL validation interfaces;
- ZLIB and related public format specifications;
- Windows API documentation;
- Rust ecosystem dependency metadata.

Use of a public interface does not imply endorsement by the specification owner.

## Third-party dependencies

Rust dependency license files are retained under:

```text
licenses/rust/
```

Third-party source and shader components are documented under:

```text
third_party/
```

Each component remains subject to its original license and notice requirements.

## Distribution boundary

No proprietary game assets, game archives, user credentials, private package data, or private runtime logs are included in this repository.

The repository contains source code, documentation, reports, build resources, and the separately identified Windows delivery artifact.
