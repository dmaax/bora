# Testing & Feature-Parity Strategy

Rule (D-003): a row in `FEATURE_PARITY.md` becomes **IT** only when its parity test
exists, runs in CI (or in the documented local oracle job) and passes. Expected values
come from Prism — never from our own output.

## 1. Test layers

| Layer | Where | Runs in CI | Network |
|---|---|---|---|
| Unit | `crates/*/src` `#[cfg(test)]` | yes | no |
| Fixture | `crates/*/tests`, data in `tests/fixtures/` | yes | no |
| Contract | `crates/*/tests/contract_*`, recorded HTTP in `tests/fixtures/http/` | yes (replay) | record mode only |
| Oracle (differential) | `tests/parity/` | nightly / manual (needs Prism binary + cached game files) | yes, first run |
| E2E | `tests/e2e/` | manual on real machines per OS | yes |

## 2. Fixture sources (in priority order)

1. **Prism's own test data** (`reference/PrismLauncher/tests/testdata`, GPL-3.0) and the
   expectations encoded in Prism's QTest files (`tests/*_test.cpp`). Each ported test
   names the Prism test it mirrors.
2. **Real Prism data directories** produced by running Prism 12.0.0 (oracle) — e.g. a
   freshly created vanilla/Fabric/Forge/NeoForge/Quilt instance, an imported
   `.mrpack`, a CurseForge zip — captured as tarballs under `tests/fixtures/prism-12/`.
3. **User-donated real installs** (anonymised: accounts removed, paths rewritten).
4. Hand-written fixtures only for edge cases Prism cannot produce (malicious archives,
   corrupted files).

## 3. The oracle harness (`tests/parity/`)

Prism has a CLI (`-d <dir> --launch <id> --profile <name> | --offline <name>`) and can
run headless with `QT_QPA_PLATFORM=offscreen`. The harness exploits that:

```
            ┌────────────── same fixture data dir (copied twice) ─────────────┐
            ▼                                                                  ▼
  Prism 12.0.0 (offscreen)                                         our `rl` CLI
  -d A --launch inst --profile Steve                    -d B launch inst --profile Steve
            │  JavaPath = fakejava                                     │ JavaPath = fakejava
            ▼                                                          ▼
   fakejava records: argv, env, cwd, stdin (launch script)  ──►  normalise  ──►  diff
   + resulting files: instance.cfg, mmc-pack.json, natives/, libraries/, assets/ …
```

- **`fakejava`** (small Rust bin in `tests/parity/fakejava`): when called as a Java
  checker it prints the property set of a configured JDK (version, arch, vendor);
  otherwise it writes `{argv, env, cwd, stdin}` as JSON and exits with a configurable
  code (to exercise crash handling).
- **Normalisation**: data-dir prefixes → `<DATA>`, helper jar paths → `<LAUNCHER_JAR>`,
  launcher brand/version lines, host environment variables not set by the launcher.
  Everything else must be byte-identical.
- **Scenario matrix** (each = fixture instance + settings):
  vanilla latest release, latest snapshot, 1.12.2, 1.7.10, 1.5.2 (legacy Forge),
  1.2.5 / b1.7.3 / a1.1.2 (legacy launcher, applet), Fabric, Quilt, Forge (1.20+),
  NeoForge, LiteLoader 1.12.2; with variants: custom JVM args, Env JSON, wrapper
  command, pre-launch command, window size/maximized, join server, join world,
  quick play, memory min>max, native-lib overrides, jar mods, custom patches,
  per-instance Java override, `OverrideCommands` off/on.
- **INI semantics** are covered implicitly: tricky values placed in `instance.cfg`
  (names with `;,="\#@`, unicode, multi-line notes, JSON `Env`) show up in the launch
  script/argv/env, proving we *read* them as Prism does. Prism rewrites `instance.cfg`
  after a launch (`lastLaunchTime`), which proves how it *writes* them; our writer must
  produce a file Prism reads back identically (MIG-05).
- **Import/export oracles**: import the same `.mrpack`/CF zip/Prism zip into both and
  diff the resulting instance trees (ignoring timestamps); export the same instance
  from both and diff archive listings + manifest JSON.

## 4. Contract tests for remote APIs

`net` exposes a `Transport` trait; tests replay recorded exchanges
(`tests/fixtures/http/<service>/<case>.json`). Recording uses real endpoints with our
own credentials (never Prism's, D-007) and strips secrets. MSA/XBL/XSTS/Minecraft
services are always mocked in CI (GOAL §9: no real Microsoft credentials in CI).

## 5. E2E (real game)

Per OS, nightly/manual: create instance → install loader → download → launch real
Minecraft with an offline account → detect "Sound engine started"/"Created: … textures"
log line → kill → verify exit handling. One run per loader family.

## 6. Commands

```sh
cargo test --workspace                 # unit + fixture + contract (replay)
cargo test -p rl-parity -- --ignored   # oracle tests (needs ORACLE_PRISM=<path to Prism 12.0.0>)
```
