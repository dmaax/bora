# Implementation Status

Last update: 2026-12-01 · Reference: Prism Launcher 12.0.0 · Toolchain: Rust 1.100.1

Feature-level status lives in `FEATURE_PARITY.md` (single source of truth for
IT/IU/P/NI). This file tracks milestones, modules, tests and known gaps.

## Phase overview

| Phase | State | Notes |
|---|---|---|
| 1 Research | **Done (first pass)** | `FEATURE_PARITY.md`, `DATA_MODEL.md`. Deeper reads still needed per area as implementation reaches it (always at tag 12.0.0). |
| 2 Architecture | **In progress** | `ARCHITECTURE.md`, `DECISIONS.md`, `TESTING.md`; workspace with 2 crates compiles. UI toolkit pending spike S-UI-1. |
| 3 Core | **Started** | Configuration layer (1/11 of the Phase-3 list). |
| 4 UI | Not started | |
| 5 Compatibility | Blocked | Needs the Prism 12.0.0 oracle binary (see Blockers). |
| 6 Production | Not started | |
| 7 Audit | Not started | |

## Milestone log

### M1 — Configuration layer (2026-12-01)

| Feature | Prism behavior | Rust status | Module | Tests | Known limitations / remaining |
|---|---|---|---|---|---|
| QSettings INI codec | Qt 6.8 `qsettings.cpp` read/write rules | Implemented (direct port of `readIniLine`, `readIniFile`, `readIniSection`, `writeIniFile`, key/value (un)escaping, `variantToString`, `stringToVariant`), Unix and Windows flavors | `crates/qsettings` | 22 unit tests incl. 20k-case round-trip fuzz | Expectations hand-derived from Qt source; **byte-level oracle vs real Qt pending**. Invalid-UTF-8 replacement count may differ from Qt's decoder. Single-element `QVariantList` (streamed by Qt) not produced/handled. |
| `@Variant` decoding | QDataStream Qt_4_0 QVariant | Implemented for core types (map, list, string(list), ints, bool, double, bytearray) | `crates/qsettings/src/datastream.rs` | 2 tests | Other types kept as raw bytes (round-trip verbatim). |
| Prism `INIFile` | `settings/INIFile.cpp` | Implemented: legacy MultiMC parser (bug-compatible comment handling), 1.1/1.2 → 1.3 migrations, ConfigVersion insertion, save via QSettings semantics, atomic write | `crates/config/src/inifile.rs` | 12 tests incl. 3 ported from Prism `tests/INIFile_test.cpp` (the escape/save-load cases are ported in `crates/qsettings`) | — |
| Setting catalog | `Application.cpp`, `BaseInstance.cpp`, `MinecraftInstance.cpp`, `tools/*` | All 135 global + 90 instance registrations transcribed | `crates/config/src/catalog.rs` | `tests/catalog_parity.rs` re-extracts registrations from the pinned source | Compares ids/synonyms/kinds, **not default values** yet. Startup fix-ups (PastebinURL migration, URL override reset) not yet implemented. |
| Settings semantics | `SettingsObject`, `Setting`, `OverrideSetting`, `PassthroughSetting` | Implemented: synonyms, typed defaults, dynamic defaults, override gates, passthrough write-through, reset, batched saves | `crates/config/src/store.rs` | 6 tests | `QVariant` conversion edge cases (e.g. bool default `toInt`) follow Qt only for the kinds Prism uses. |

## Blockers / owner decisions

1. **Oracle binary** — running the official Prism 12.0.0 AppImage (download +
   `--appimage-extract` + headless runs) was blocked by the session's permission
   classifier. Without it, oracle parity tests (TESTING.md §3) cannot run.
2. D-005 (vendor Prism's Java launch helper), D-006 (GPL-3.0-only), D-007 (own MSA
   client ID / CurseForge key), D-012 (product name) need owner confirmation.

## Next steps (in order)

1. Oracle harness skeleton (`tests/parity`, `fakejava`) + first oracle test:
   instance.cfg read/write semantics through a launch.
2. `paths` (data-dir resolution, `portable.txt`, config file fallbacks
   `prismlauncher.cfg`/`polymc.cfg`/`multimc.cfg`).
3. `instance`: discovery, `instgroups.json`, `mmc-pack.json` model (incl. the
   `cachedVolatile`/`volatile` asymmetry), against fixtures from real Prism data.
4. `meta`: index client + OneSix/Mojang version parsing using Prism's
   `tests/testdata/MetaComponentParse`, `Libraries`, `MojangVersionFormat` fixtures.
5. UI spike S-UI-1 (Slint vs egui) in parallel once `instance` can list real data.
