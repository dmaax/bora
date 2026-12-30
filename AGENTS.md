# AGENTS.md — start here

Onboarding for any AI agent (or human) continuing this project. Read this file
fully, then the documents it points to, before changing anything.

## 1. What this is

A from-scratch **Rust rewrite of Prism Launcher** (Minecraft launcher) that must stay
compatible with existing Prism/MultiMC data. Full brief: `GOAL.md` (owner's text,
do not edit). Owner's extra instructions (2026-12-01):

- Tauri is not a given — Slint, egui and Iced must be evaluated (see ARCHITECTURE §4).
- Reuse Prism/MultiMC formats; never invent a new instance format.
- Feature parity must be proven by automated comparison against the real Prism, not
  by "a screen exists".

The **reference is Prism Launcher 12.0.0** (tag `12.0.0`, commit `9e44e92`). Prism's
`main` branch already differs (e.g. `PermGen`); always read the tagged source.

## 2. Where the project state lives

| File | Purpose | Update when |
|---|---|---|
| `docs/FEATURE_PARITY.md` | Every Prism feature (186 rows) with status IT / IU / P / NI and the test kind that proves it | a feature's status changes |
| `docs/IMPLEMENTATION_STATUS.md` | Milestone log (M1…), oracle findings, known gaps, **next steps** | after every milestone |
| `docs/DECISIONS.md` | Numbered decisions (D-001…) with rationale; "Needs owner" = open | any architectural/compat decision |
| `docs/ARCHITECTURE.md` | Workspace layout, runtime model, UI toolkit evaluation | design changes |
| `docs/DATA_MODEL.md` | Prism on-disk formats (INI, mmc-pack.json, metacache, …) | new format learned |
| `docs/TESTING.md` | Test layers, oracle harness, E2E, pitfalls | harness changes |
| git history | Conventional Commits, one logical change per commit | always |

`python3 scripts/parity_status.py` prints the current status counts.

## 3. Rules (non-negotiable)

1. **Prism 12.0.0 is the specification.** When behaviour is unclear, read
   `reference/PrismLauncher` (tag 12.0.0) — do not guess. Cite the source file in
   code comments (`// port of minecraft/LaunchProfile.cpp`).
2. **Status IT requires evidence from Prism**: an oracle test (real Prism output in
   `tests/fixtures/prism-12/`) or Prism's own test data/expectations
   (`tests/fixtures/prism-src/`). Our own output is never the expectation. Write
   expectations *before* implementing when possible; when a test fails, first check
   whether the expectation was invented (it happened several times — see history).
3. **Byte compatibility** for files Prism reads: write them exactly like Qt does
   (`bora-qsettings`, `bora-qtjson`). Unknown keys/files must survive our writes.
4. **Deliberate divergences** from Prism (bugs we do not reproduce, safety
   improvements) need a `D-xxx` entry and a test documenting them (e.g. D-014, D-015).
5. **Never reuse Prism's API credentials** (MSA client ID, CurseForge key, Imgur) —
   D-007. Auth is tested against `tools/mock-mcauth`.
6. License is GPL-3.0-only (D-006). Code ported from Prism keeps that license.
7. After each milestone: update `FEATURE_PARITY.md` statuses,
   `IMPLEMENTATION_STATUS.md`, and commit with Conventional Commits
   (`feat(scope): …`, `test(parity): …`, `docs: …`). Keep `cargo clippy --workspace
   --all-targets` warning-free and `cargo test --workspace` green.

## 4. Environment setup

The project lives on the build host at `~/git-projects/prismlauncher-inspired`
(Linux x86_64, Docker available).

```sh
# Rust (installed with rustup in the user's home)
source ~/.cargo/env

# Reference source (git-ignored): Prism 12.0.0 + Qt's qsettings.cpp
git clone --depth 1 --branch 12.0.0 https://github.com/PrismLauncher/PrismLauncher.git reference/PrismLauncher
mkdir -p reference/qt && curl -sSfL -o reference/qt/qsettings.cpp \
  https://raw.githubusercontent.com/qt/qtbase/6.8/src/corelib/io/qsettings.cpp

# Oracle binary (git-ignored): official AppImage, sha256 272c0a32…b6863
mkdir -p oracle && cd oracle
curl -sSfL -o PrismLauncher-12.0.0-x86_64.AppImage \
  https://github.com/PrismLauncher/PrismLauncher/releases/download/12.0.0/PrismLauncher-Linux-x86_64.AppImage
sha256sum PrismLauncher-12.0.0-x86_64.AppImage   # must match the GitHub release digest
chmod +x PrismLauncher-12.0.0-x86_64.AppImage && ./PrismLauncher-12.0.0-x86_64.AppImage --appimage-extract
mv squashfs-root prism-12.0.0 && cd ..

# In-JVM helper + JavaCheck jars (Docker, JDK 8 image)
java/build.sh          # -> target/java/{NewLaunch,NewLaunchLegacy,JavaCheck}.jar
```

## 5. Workspace map

| Path | Role |
|---|---|
| `crates/qsettings` | Qt QSettings INI codec (byte-compatible, Unix/Windows flavors) |
| `crates/config` | Prism `INIFile` (legacy MultiMC format, migrations), setting catalog, override/passthrough semantics |
| `crates/qtjson` | JSON output identical to `QJsonDocument` |
| `crates/paths` | Data-dir resolution (portable, `--dir`, env, platform defaults) |
| `crates/instance` | `mmc-pack.json`, `instgroups.json`, instance discovery, icons, sorting, Prism zip import/export (`.packignore`) |
| `crates/migration` | Finding Prism/PolyMC/MultiMC data (incl. Flatpak, portable), preview, migrate (copy) or open in place with a backup |
| `crates/meta` | Version files, libraries, rules, `LaunchProfile`, dependency resolution, meta indexes |
| `crates/net` | Download engine (reqwest + rustls) and Prism-compatible `metacache` |
| `crates/gamefiles` | Meta chain loading, library / FML / asset planning and download |
| `crates/auth` | Microsoft login/refresh, account list, keychain |
| `crates/modplatform` | Modrinth search/install/update, Technic, ATLauncher and FTB modpacks, blocked files, `.mrpack` export, packwiz metadata |
| `crates/serverping` | Server List Ping and `_minecraft._tcp` SRV resolution (`McClient`, `McResolver`) |
| `crates/qm` | Qt `.qm` and Prism `.po` translation catalogs (`QTranslator`, `POTranslator`) |
| `crates/java` | Finding and installing Java |
| `crates/launch` | JVM args, launch script, environments, Java check, natives, spawning |
| `crates/update` | Updater logic: GitHub-format releases, asset selection, minisign signatures, update lock/markers, install with backup and rollback, launcher-side check (D-047) |
| `crates/peer` | Single-instance lock and argument forwarding (LocalPeer, ApplicationMessage) |
| `apps/updater` | `bora-updater` binary: `--check-only`, `--install-version`, `--update-url`, … (Prism's updater, headless) |
| `tools/mock-curseforge` | Mock CurseForge API for contract tests (hand-written fixtures in `tests/fixtures/curseforge/`, D-049a) |
| `packaging/` | Release packaging: `bora.conf` (identity), Linux/Windows/macOS templates ported from Prism's `program_info`, icons, Docker builder, `release.sh` (build + sign), `test.sh` (offline smoke tests) |
| `apps/cli` | `bora-cli` binary: `bora-cli [-d DIR] launch <id> [--profile NAME \| --offline NAME]`, `login`, `accounts`, `logout` |
| `java/` | Vendored Prism launch helper + JavaCheck (Java, GPL-3.0) |
| `tools/fakejava`, `tools/mock-mcauth` | Oracle test doubles (fake JVM, mock Microsoft auth) |
| `tests/parity` | Oracle harness (real Prism in Docker) and scenarios |
| `tests/fixtures/prism-12` | Golden output captured from Prism, one dir per scenario |
| `tests/e2e` | Real Minecraft launched by `bora-cli` (Xvfb + Mesa) |

## 6. Testing commands

```sh
cargo test --workspace                                   # unit + fixtures + oracle goldens (offline)
cargo clippy --workspace --all-targets
tests/parity/run-all.sh [scenario…]                      # rerun real Prism, refresh fixtures
cargo test -p bora-net --test live_meta -- --ignored       # live: meta.prismlauncher.org
BORA_ORACLE_CACHE=$PWD/oracle/cache cargo test -p bora-gamefiles --test live_vs_oracle -- --ignored
tests/e2e/run.sh tests/e2e/out/vanilla-1.21.4 1.21.4     # real game to title screen
```

Oracle pitfalls (details in `docs/TESTING.md` §3.1): Prism blocks forever on any
modal dialog, so scenarios must avoid them — setup wizard settings, an MSA account
that owns Minecraft and refreshes *online* (mock), a profile with `skin` and
`capes`, and a Java major listed in `compatibleJavaMajors` (`java-version` file).
Launch-script `traits` order is random in Prism (QSet): compare as a set.

## 7. Current state and next steps

See `docs/IMPLEMENTATION_STATUS.md` → "Next steps" and the latest milestone. As of
2026-12-03: core formats, meta/profile assembly, dependency resolution, launch
command construction, download engine, game file update, post-launch state
materialisation (uuid, full settings write, JavaSignature), jar modding, the
pre-load/pre-launch/post-exit commands, the loader E2E matrix (vanilla,
Fabric, Quilt, NeoForge, Forge modern/legacy — all to the main menu), the
game-log parsing layer (log4j XML + level guessing, validated against Prism's
own test data), the UI-toolkit spike (D-004 accepted: Slint primary, egui
fallback) and the first UI layer (api/engine crates + the GUI window (`bora` binary) with
instance list, launch and live console — M15) and Microsoft accounts (M24 engine
and CLI, M25 GUI) and Modrinth search/install/update (M26, M27) and modpacks (M28–M30) and Java management (M31), instance settings (M32), launcher settings (M33), the version and loader picker (M34), copying, renaming and deleting instances (M35), changing their version and loader (M36), the worlds page (M37), the servers page (M38), the screenshots page (M39) and shader and data packs (M40), the mods page (M41), the console page (M42), server status (M43), exporting instances (M44), the instance list with icons, notes and sorting (M45), importing instances and migration (M46), texture packs, components and other logs (M47), Technic modpacks (M48), texture pack downloads, the rest of the components dialog and log upload (M49), shortcuts, the Folders menu and collapsed groups (M50), ATLauncher modpacks (M51), FTB modpacks (M52), themes, the menu bar and drag and drop (M53), the blocked mods dialog and Windows shortcuts (M54), translations and external tools (M55), GUI oracle scenarios for imports and shortcuts (M56), the product name, Bora (M57), the setup wizard (M58), the launch lifecycle (M59) and the updater and single instance (M60), packaging (M61), CurseForge (M62) and accounts with skins and demo mode (M63) are done. Not started: release infrastructure (keys, CI, signing certificates).

Open owner decisions: D-007 (own MSA client ID + CurseForge key), D-050a (offline play and demo
mode), D-048 (app ID, URL schemes), the release minisign key and publishing location (D-047).
Product name: **Bora** (D-012) — binaries `bora` (GUI) and `bora-cli`, crates `bora-*`,
environment variables `BORA_*`.
