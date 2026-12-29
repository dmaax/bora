# Bora

A Minecraft launcher for the players of the PlayMC server network (name: D-012).
It is a from-scratch Rust rewrite of [Prism Launcher](https://github.com/PrismLauncher/PrismLauncher)
that stays compatible with Prism/MultiMC data (instances, settings, meta, mods).
Goal and rules: `GOAL.md`. Reference version: **Prism Launcher 12.0.0**.

## Layout

| Path | What |
|---|---|
| `crates/qsettings` | Qt `QSettings` INI format, byte-compatible |
| `crates/config` | Prism `INIFile`, setting catalogs, override/passthrough semantics |
| `docs/` | `FEATURE_PARITY.md` (what "done" means), `ARCHITECTURE.md`, `DATA_MODEL.md`, `TESTING.md`, `DECISIONS.md`, `IMPLEMENTATION_STATUS.md` |
| `reference/` (git-ignored) | Prism source at tag 12.0.0 and Qt `qsettings.cpp`, read-only |
| `oracle/` (git-ignored) | Prism 12.0.0 binary for differential tests |

## Build & test

```sh
cargo test --workspace
```

`crates/config/tests/catalog_parity.rs` reads `reference/PrismLauncher` (clone tag
`12.0.0` there, or set `BORA_PRISM_SRC`). It skips if absent unless
`BORA_REQUIRE_REFERENCE=1`.
