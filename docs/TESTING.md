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
  Prism 12.0.0 (offscreen)                                         our `bora-cli`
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

### 3.1 How the oracle actually runs (D-013)

```sh
tests/parity/run-prism.sh tests/parity/scenarios/<name> tests/parity/out/<name>
```

- `oracle/prism-12.0.0/` — official AppImage 12.0.0 extracted with
  `--appimage-extract` (sha256 `272c0a32…6b6863`, matches the GitHub release digest).
- `tests/parity/oracle.Dockerfile` — Ubuntu 24.04 runtime, `QT_QPA_PLATFORM=offscreen`.
- `tools/mock-mcauth` — HTTPS mock of MSA/XBL/XSTS/Minecraft Services; its throwaway
  CA is installed in the container. `--add-host` sends only those hosts to it; meta,
  libraries and assets come from the real servers and are cached in `oracle/cache/`.
- `tests/parity/write-common.sh` — settings/accounts that keep Prism free of modal
  dialogs. Pitfalls found the hard way:
  * the setup wizard appears unless Language, themes, Java wizard/auto-Java flags are
    set **and** an MSA account that owns Minecraft exists;
  * Prism only launches in Normal mode if that account refreshes *Online*; otherwise it
    launches offline and downloads nothing;
  * a profile without `skin{id,url,variant}` and `capes[]` is silently dropped, so
    `--profile <name>` finds nothing and Prism idles with no window.
  * `fakejava` must report a Java major listed in the components'
    `compatibleJavaMajors` (scenario file `java-version`), otherwise
    `VerifyJavaInstall` fails and Prism blocks on an error dialog.
- Scenario files besides `data/`: `instance-id`, `prism-args` (CLI arguments, one per
  line), `java-version`, `host-files`, `mock-args` (one line of extra `mock-mcauth`
  arguments, e.g. `--no-ownership`) and `drive.sh`. With a `drive.sh` the run uses the
  `oracle-gui` image: Prism runs on Xvfb (xcb) and the script answers its dialogs with
  `gui-lib.sh`'s helpers while the launch goes on; the capture is the same. Used by
  `demo-mode` (M63: setup wizard → Escape, "Play demo?" → Play Demo, "Player name" →
  Return). M63 also added `instance-account` (no `--profile`: the instance's
  `InstanceAccountId` chooses the account), so `tests/fixtures/prism-12/` has 23 scenarios. `ORACLE_DIR` points at the
  oracle folder (worktrees).
- Run everything with `tests/parity/run-all.sh [scenario…]` (refreshes fixtures).
- Comparators must treat launch-script `traits` lines as a set (Prism keeps them in a
  `QSet`, whose iteration order changes between runs).
- Outputs in `tests/parity/out/<name>/`: `fakejava.jsonl` (checker calls + launch
  argv/env/cwd/stdin), `auth.jsonl` (every auth request), `prism.stdout`, the whole
  data dir as Prism left it (instance.cfg, mmc-pack.json, metacache, …).

Bora's own GUI shows the same first-run wizard (M58): GUI checks in Docker on a fresh data dir
must write the settings of `tests/parity/write-common.sh` (`Language`, `ApplicationTheme`,
`IconTheme`, `UserAskedAboutAutomaticJavaDownload=true`) or press Escape first.

### 3.2 GUI-driven oracle (`run-gui.sh`)

```
tests/parity/run-gui.sh tests/parity/scenarios/<name> tests/parity/out/<name>
python3 -I tests/parity/capture-gui.py tests/parity/out/<name> tests/fixtures/prism-12-gui/<name> tests/parity/scenarios/<name>
```

- Image `oracle-gui.Dockerfile` (Xvfb, xdotool, xclip, python3); Prism uses its xcb platform.
- `--network none`: meta is served from `oracle/cache/meta` on 127.0.0.1:8765
  (`MetaURLOverride`); `prismlauncher_update.cfg` has `auto_check=false` (otherwise an
  "Update Check Error" box blocks); `HOME=/work/home` (desktop, applications menu).
- A scenario has `data/`, `drive.sh` (sources `gui-lib.sh`: prism_start/stop, wait_window,
  wait_file, key, click, click_in, shot, copy_text) and optionally `prepare.py` (host side,
  builds `<out>/input`). `ORACLE_DIR` points at the oracle folder, `DRIVE` swaps the script.
- Goldens go to `tests/fixtures/prism-12-gui/`, not `prism-12/`: the launch tests read every
  folder of `prism-12/` as a launch capture. Compared in `crates/engine/tests/oracle_gui.rs`.
- Pitfalls: there is no window manager (focus with `windowfocus`, not `windowactivate`);
  coordinates are relative to dialogs on a 1280x1024 screen; Prism's message boxes are
  selectable, so their text is read by clicking into it, Ctrl+A, Ctrl+C and xclip; a local
  zip import has no Minecraft version; Prism re-saves `mmc-pack.json` with `cached*` fields
  once it resolves an instance. Normalisations: D-044.
- Scenarios: technic-import, shortcut, ftb-app-import.

## 4. Contract tests for remote APIs

`net` exposes a `Transport` trait; tests replay recorded exchanges
(`tests/fixtures/http/<service>/<case>.json`). Recording uses real endpoints with our
own credentials (never Prism's, D-007) and strips secrets. MSA/XBL/XSTS/Minecraft
services are always mocked in CI (GOAL §9: no real Microsoft credentials in CI).

## 5. E2E (real game)

`tests/e2e/run.sh <out dir> <mc version> [component uid@version…]` builds `bora-cli`,
then in a container with OpenJDK 21 + Temurin 8, Xvfb and Mesa (software
OpenGL) creates a fresh data dir with one instance, runs `bora-cli -d … launch inst
--offline Steve`, waits for `Created: …minecraft:textures/atlas` in the game
log (title screen), captures `screen.png` from the virtual display and stops
the game. Component versions match the oracle scenarios (e.g.
`net.fabricmc.fabric-loader@0.20.1`); LWJGL2-era versions get the Java 8 JRE
and `E2E_LEGACY=1` switches the "menu" marker to "still running after
E2E_SETTLE seconds" (they log no atlas line). Asset objects and libraries are
borrowed read-only from the oracle cache to save bandwidth; everything else
(meta, asset index) is downloaded by `bora-cli`. Result in `<out>/result`
(`menu` = success).

## 6. Commands

```sh
cargo test --workspace                 # unit + fixture + contract (replay)
cargo test -p bora-parity -- --ignored   # oracle tests (needs ORACLE_PRISM=<path to Prism 12.0.0>)
```
