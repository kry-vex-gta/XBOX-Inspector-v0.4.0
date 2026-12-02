# Stage 3 Phase 3 — runs (2026-12-01)

| launch | first-chance | second-chance | notes |
|---|---|---|---|
| launch-1796132354002 | 325 | 0 |  |
| launch-1796132653228 | 324 | 0 | watch	target  |
| launch-1796132760541 | 324 | 0 | watch	target  |
| launch-1796132876523 | 325 | 0 | watch	target  |
| launch-1796133003368 | 325 | 0 | watch	target  |
| launch-1796133122887 | 324 | 0 | watch	target  |
| launch-1796133231435 |  | 0 | watch	target  |
| launch-1796133387205 | 362 | game_scarlett_master.exe+0xCC95BA (обращение по 0xA2CDBB00000) | handoff-break  |
| launch-1796133446916 | 324 | 0 | graph	owner  |
| launch-1796133685688 | 323 | 0 | graph	owner  |
| launch-1796133856760 | 224 | 0 | compute-pso graph	owner pso-standin  |
| launch-1796133996850 | 10 | nvwgf2umx.dll+0xEC29DC | compute-pso  |
| launch-1796134042187 | 10 | nvwgf2umx.dll+0xEC29DC | compute-pso  |
| launch-1796134082379 | 11 | game_scarlett_master.exe+0x2215C35 (обращение по 0x0) | compute-pso  |
| launch-1796134161935 | 11 | game_scarlett_master.exe+0x2215C35 (обращение по 0x0) | compute-pso  |
| launch-1796134222346 | 11 | game_scarlett_master.exe+0x2215C35 (обращение по 0x0) | compute-pso  |
| launch-1796134323914 | 11 | game_scarlett_master.exe+0x2215C35 (обращение по 0x0) | compute-pso cxx	type  |
| launch-1796134425687 | 326 | 0 | cxx	type graph	owner  |
| launch-1796134511081 | 324 | 0 | cxx	type graph	owner  |
| launch-1796134614473 | 325 | 0 | cxx	type graph	owner  |

Notes: launch-1796133231435 was a deliberate diagnostic run without --debug (DR watch check), so it has no debug.log. Runs 1796133996850..1796134323914 are the slot-62/86 experiments (reverted / opt-in). The last three rows are the default build.
