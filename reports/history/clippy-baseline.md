# Clippy baseline (pre-existing findings)

Command (fails on these pre-existing findings; no crate-wide `allow` was added to hide them):

```
cargo clippy --workspace --all-targets --all-features --locked --offline --keep-going -- -D warnings
```

Files changed in this stage have no findings. Strict clippy passes on its own for these crates:

```
cargo clippy -p xbs-dstorage-abi --all-targets --all-features --locked --offline -- -D warnings   # PASS
cargo clippy -p xbs-render       --all-targets --all-features --locked --offline -- -D warnings   # PASS
cargo clippy -p xbs-upstream     --all-targets --all-features --locked --offline -- -D warnings   # PASS
```

`xbs-app` cannot be linted strictly while its dependency `xbs-core` has findings; its non-strict lint run reports nothing in the files changed here (`classify.rs`, `frames.rs`, `crt_audit.rs`, `launch.rs`, `main.rs`, `diagnostics.rs`, the Ctrl+C lines of `dbg.rs`). `xbs-shim/src/dstorage.rs` (rewritten here) has no findings.

Total distinct findings: 128

| File | Findings |
|---|---|
| `crates/xbs-shim/src/lib.rs` | 52 |
| `crates/xbs-shim/src/xg.rs` | 21 |
| `crates/xbs-shim/src/waits.rs` | 20 |
| `crates/xbs-shim/src/gpu.rs` | 13 |
| `crates/uee-d3d12/src/depth3d.rs` | 6 |
| `crates/xbs-shim/src/identity.rs` | 5 |
| `crates/uee-d3d12/src/gpu.rs` | 2 |
| `crates/uee-d3d12/src/raster.rs` | 2 |
| `crates/uee-d3d12/src/residency.rs` | 1 |
| `crates/uee-pe/src/map.rs` | 1 |
| `crates/uee-pe/src/synth.rs` | 1 |
| `crates/xbs-core/src/bink.rs` | 1 |
| `crates/xbs-core/src/rds5.rs` | 1 |
| `crates/xbs-core/src/scan.rs` | 1 |
| `crates/xbs-shim/src/vtable_thunks.rs` | 1 |

## Every finding

- `crates/uee-d3d12/src/depth3d.rs:203` using `chunks_exact` with a constant chunk size
- `crates/uee-d3d12/src/depth3d.rs:252` using `chunks_exact_mut` with a constant chunk size
- `crates/uee-d3d12/src/depth3d.rs:461` using `chunks_exact` with a constant chunk size
- `crates/uee-d3d12/src/depth3d.rs:562` using `chunks_exact` with a constant chunk size
- `crates/uee-d3d12/src/depth3d.rs:563` using `chunks_exact` with a constant chunk size
- `crates/uee-d3d12/src/depth3d.rs:567` using `chunks_exact` with a constant chunk size
- `crates/uee-d3d12/src/gpu.rs:23` name `HRESULT` contains a capitalized acronym
- `crates/uee-d3d12/src/gpu.rs:623` using `chunks_exact` with a constant chunk size
- `crates/uee-d3d12/src/raster.rs:94` using `chunks_exact` with a constant chunk size
- `crates/uee-d3d12/src/raster.rs:150` using `chunks_exact` with a constant chunk size
- `crates/uee-d3d12/src/residency.rs:378` manual implementation of `.is_multiple_of()`
- `crates/uee-pe/src/map.rs:112` manual implementation of `.is_multiple_of()`
- `crates/uee-pe/src/synth.rs:38` this function has too many arguments (8/7)
- `crates/xbs-core/src/bink.rs:211` manual implementation of `.is_multiple_of()`
- `crates/xbs-core/src/rds5.rs:166` casting to the same type is unnecessary (`u64` -> `u64`)
- `crates/xbs-core/src/scan.rs:104` manual implementation of `.is_multiple_of()`
- `crates/xbs-shim/src/gpu.rs:62` empty line after doc comment
- `crates/xbs-shim/src/gpu.rs:534` this OR pattern can be rewritten using a range
- `crates/xbs-shim/src/gpu.rs:1290` redundant closure
- `crates/xbs-shim/src/gpu.rs:1311` constant `SLOT_PIPELINE_STATE` is never used
- `crates/xbs-shim/src/gpu.rs:1331` redundant closure
- `crates/xbs-shim/src/gpu.rs:1528` direct cast of function item into an integer
- `crates/xbs-shim/src/gpu.rs:1529` direct cast of function item into an integer
- `crates/xbs-shim/src/gpu.rs:1584` direct cast of function item into an integer
- `crates/xbs-shim/src/gpu.rs:1664` casting raw pointers to the same type and constness is unnecessary (`*const usize` -> `*const usize`)
- `crates/xbs-shim/src/gpu.rs:1669` direct cast of function item into an integer
- `crates/xbs-shim/src/gpu.rs:1670` direct cast of function item into an integer
- `crates/xbs-shim/src/gpu.rs:1671` direct cast of function item into an integer
- `crates/xbs-shim/src/gpu.rs:1795` this method chain can be written more clearly with `if .. else ..`
- `crates/xbs-shim/src/identity.rs:145` casting to the same type is unnecessary (`usize` -> `usize`)
- `crates/xbs-shim/src/identity.rs:146` casting to the same type is unnecessary (`usize` -> `usize`)
- `crates/xbs-shim/src/identity.rs:147` casting to the same type is unnecessary (`usize` -> `usize`)
- `crates/xbs-shim/src/identity.rs:148` casting to the same type is unnecessary (`usize` -> `usize`)
- `crates/xbs-shim/src/identity.rs:163` casting to the same type is unnecessary (`usize` -> `usize`)
- `crates/xbs-shim/src/lib.rs:57` function `raw_seq` is never used
- `crates/xbs-shim/src/lib.rs:124` unreachable statement
- `crates/xbs-shim/src/lib.rs:147` manually constructing a nul-terminated string
- `crates/xbs-shim/src/lib.rs:184` unused import: `super::journal as _journal`
- `crates/xbs-shim/src/lib.rs:389` manual `!Range::contains` implementation
- `crates/xbs-shim/src/lib.rs:547` this `let...else` may be rewritten with the `?` operator
- `crates/xbs-shim/src/lib.rs:632` casting to the same type is unnecessary (`u8` -> `u8`)
- `crates/xbs-shim/src/lib.rs:713` direct cast of function item into an integer
- `crates/xbs-shim/src/lib.rs:719` direct cast of function item into an integer
- `crates/xbs-shim/src/lib.rs:747` casting raw pointers to the same type and constness is unnecessary (`*mut u8` -> `*mut u8`)
- `crates/xbs-shim/src/lib.rs:899` manually constructing a nul-terminated string
- `crates/xbs-shim/src/lib.rs:900` manually constructing a nul-terminated string
- `crates/xbs-shim/src/lib.rs:1136` manual `Range::contains` implementation
- `crates/xbs-shim/src/lib.rs:1170` casting raw pointers to the same type and constness is unnecessary (`*mut u8` -> `*mut u8`)
- `crates/xbs-shim/src/lib.rs:1186` casting raw pointers to the same type and constness is unnecessary (`*mut u8` -> `*mut u8`)
- `crates/xbs-shim/src/lib.rs:1261` casting raw pointers to the same type and constness is unnecessary (`*mut u8` -> `*mut u8`)
- `crates/xbs-shim/src/lib.rs:1381` manual `RangeInclusive::contains` implementation
- `crates/xbs-shim/src/lib.rs:1406` unused variable: `ret_site`
- `crates/xbs-shim/src/lib.rs:1584` you seem to be trying to use `match` for destructuring a single pattern. Consider using `if let`
- `crates/xbs-shim/src/lib.rs:1697` manually constructing a nul-terminated string
- `crates/xbs-shim/src/lib.rs:1698` manually constructing a nul-terminated string
- `crates/xbs-shim/src/lib.rs:1829` manual implementation of an assign operation
- `crates/xbs-shim/src/lib.rs:2094` function `VirtualProtect` is never used
- `crates/xbs-shim/src/lib.rs:2343` this `if` has identical blocks
- `crates/xbs-shim/src/lib.rs:2523` unused variable: `d`
- `crates/xbs-shim/src/lib.rs:2535` unused variable: `d`
- `crates/xbs-shim/src/lib.rs:2570` casting raw pointers to the same type and constness is unnecessary (`*mut u64` -> `*mut u64`)
- `crates/xbs-shim/src/lib.rs:2751` unused variable: `c`
- `crates/xbs-shim/src/lib.rs:2752` unused variable: `d`
- `crates/xbs-shim/src/lib.rs:2756` match can be simplified with `.unwrap_or_default()`
- `crates/xbs-shim/src/lib.rs:2764` unused variable: `a`
- `crates/xbs-shim/src/lib.rs:2765` unused variable: `b`
- `crates/xbs-shim/src/lib.rs:2766` unused variable: `c`
- `crates/xbs-shim/src/lib.rs:2767` unused variable: `d`
- `crates/xbs-shim/src/lib.rs:2835` unused variable: `c`
- `crates/xbs-shim/src/lib.rs:2836` unused variable: `d`
- `crates/xbs-shim/src/lib.rs:2909` unused variable: `b`
- `crates/xbs-shim/src/lib.rs:2910` unused variable: `c`
- `crates/xbs-shim/src/lib.rs:2911` unused variable: `d`
- `crates/xbs-shim/src/lib.rs:2925` unused variable: `b`
- `crates/xbs-shim/src/lib.rs:2926` unused variable: `c`
- `crates/xbs-shim/src/lib.rs:2927` unused variable: `d`
- `crates/xbs-shim/src/lib.rs:2945` unused variable: `b`
- `crates/xbs-shim/src/lib.rs:2946` unused variable: `c`
- `crates/xbs-shim/src/lib.rs:2947` unused variable: `d`
- `crates/xbs-shim/src/lib.rs:2979` unused variable: `c`
- `crates/xbs-shim/src/lib.rs:2980` unused variable: `d`
- `crates/xbs-shim/src/lib.rs:3008` unused variable: `b`
- `crates/xbs-shim/src/lib.rs:3009` unused variable: `c`
- `crates/xbs-shim/src/lib.rs:3010` unused variable: `d`
- `crates/xbs-shim/src/lib.rs:3056` unused variable: `flags`
- `crates/xbs-shim/src/lib.rs:3057` unused variable: `d`
- `crates/xbs-shim/src/vtable_thunks.rs:40` direct cast of function item into an integer
- `crates/xbs-shim/src/waits.rs:39` empty lines after doc comment
- `crates/xbs-shim/src/waits.rs:47` empty lines after doc comment
- `crates/xbs-shim/src/waits.rs:63` empty line after outer attribute
- `crates/xbs-shim/src/waits.rs:91` empty lines after doc comment
- `crates/xbs-shim/src/waits.rs:141` empty lines after doc comment
- `crates/xbs-shim/src/waits.rs:297` unused variable: `run_len`
- `crates/xbs-shim/src/waits.rs:297` variable does not need to be mutable
- `crates/xbs-shim/src/waits.rs:406` variable `best_start` is assigned to, but never used
- `crates/xbs-shim/src/waits.rs:411` value assigned to `best_start` is never read
- `crates/xbs-shim/src/waits.rs:569` empty lines after doc comment
- `crates/xbs-shim/src/waits.rs:581` empty lines after doc comment
- `crates/xbs-shim/src/waits.rs:739` empty line after doc comment
- `crates/xbs-shim/src/waits.rs:741` function `thunk_name` is never used
- `crates/xbs-shim/src/waits.rs:759` empty lines after doc comment
- `crates/xbs-shim/src/waits.rs:815` direct cast of function item into an integer
- `crates/xbs-shim/src/waits.rs:816` direct cast of function item into an integer
- `crates/xbs-shim/src/waits.rs:855` direct cast of function item into an integer
- `crates/xbs-shim/src/waits.rs:857` direct cast of function item into an integer
- `crates/xbs-shim/src/waits.rs:884` empty lines after doc comment
- `crates/xbs-shim/src/waits.rs:917` empty line after doc comment
- `crates/xbs-shim/src/xg.rs:140` fields `slices` and `depth` are never read
- `crates/xbs-shim/src/xg.rs:186` the loop variable `i` is used to index `out.mip`
- `crates/xbs-shim/src/xg.rs:480` function `slot03` is never used
- `crates/xbs-shim/src/xg.rs:481` function `slot04` is never used
- `crates/xbs-shim/src/xg.rs:482` function `slot05` is never used
- `crates/xbs-shim/src/xg.rs:498` direct cast of function item into an integer
- `crates/xbs-shim/src/xg.rs:499` direct cast of function item into an integer
- `crates/xbs-shim/src/xg.rs:500` direct cast of function item into an integer
- `crates/xbs-shim/src/xg.rs:501` direct cast of function item into an integer
- `crates/xbs-shim/src/xg.rs:502` direct cast of function item into an integer
- `crates/xbs-shim/src/xg.rs:503` direct cast of function item into an integer
- `crates/xbs-shim/src/xg.rs:504` direct cast of function item into an integer
- `crates/xbs-shim/src/xg.rs:505` direct cast of function item into an integer
- `crates/xbs-shim/src/xg.rs:506` direct cast of function item into an integer
- `crates/xbs-shim/src/xg.rs:507` direct cast of function item into an integer
- `crates/xbs-shim/src/xg.rs:508` direct cast of function item into an integer
- `crates/xbs-shim/src/xg.rs:509` direct cast of function item into an integer
- `crates/xbs-shim/src/xg.rs:510` direct cast of function item into an integer
- `crates/xbs-shim/src/xg.rs:511` direct cast of function item into an integer
- `crates/xbs-shim/src/xg.rs:512` direct cast of function item into an integer
- `crates/xbs-shim/src/xg.rs:513` direct cast of function item into an integer
