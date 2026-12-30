# Implementation Status

Last update: 2026-12-03 (after M40) · Reference: Prism Launcher 12.0.0 · Toolchain: Rust 1.100.1

Feature-level status lives in `FEATURE_PARITY.md` (single source of truth for
IT/IU/P/NI). This file tracks milestones, modules, tests and known gaps.

## Phase overview

| Phase | State | Notes |
|---|---|---|
| 1 Research | **Done** | `FEATURE_PARITY.md`, `DATA_MODEL.md`; deeper reads per area as work reaches it (tag 12.0.0). |
| 2 Architecture | **Mostly done** | Workspace, `ARCHITECTURE.md`, `DECISIONS.md`. UI toolkit pending spike S-UI-1 (D-004). |
| 3 Core | **~35%** | Done: config/INI, instance formats, meta + resolution, launch builder + runtime, net, game files, post-launch state materialisation (M1–M10). Missing: Java management, mods/resources, mod platforms, modpacks, console/logs, updater, migration. |
| 4 UI | **Started** | D-004 accepted: Slint. `api` + `engine` crates, GUI (`bora`) main window (instance list, launch, live console) — M15. |
| 5 Compatibility | **Ongoing** | Oracle harness with 23 launch scenarios (+ GUI-driven ones); E2E with a real game (vanilla 1.21.4). |
| 6 Production | Not started | |
| 7 Audit | Not started | |

Status counts: run `python3 scripts/parity_status.py`.

## Milestone log

### M1 — Configuration layer (2026-12-01)

| Feature | Prism behavior | Rust status | Module | Tests | Known limitations / remaining |
|---|---|---|---|---|---|
| QSettings INI codec | Qt 6.8 `qsettings.cpp` read/write rules | Implemented (direct port of `readIniLine`, `readIniFile`, `readIniSection`, `writeIniFile`, key/value (un)escaping, `variantToString`, `stringToVariant`), Unix and Windows flavors | `crates/qsettings` | 22 unit tests incl. 20k-case round-trip fuzz | Expectations hand-derived from Qt source; **byte-level oracle vs real Qt pending**. Invalid-UTF-8 replacement count may differ from Qt's decoder. Single-element `QVariantList` (streamed by Qt) not produced/handled. |
| `@Variant` decoding | QDataStream Qt_4_0 QVariant | Implemented for core types (map, list, string(list), ints, bool, double, bytearray) | `crates/qsettings/src/datastream.rs` | 2 tests | Other types kept as raw bytes (round-trip verbatim). |
| Prism `INIFile` | `settings/INIFile.cpp` | Implemented: legacy MultiMC parser (bug-compatible comment handling), 1.1/1.2 → 1.3 migrations, ConfigVersion insertion, save via QSettings semantics, atomic write | `crates/config/src/inifile.rs` | 12 tests incl. 3 ported from Prism `tests/INIFile_test.cpp` (the escape/save-load cases are ported in `crates/qsettings`) | — |
| Setting catalog | `Application.cpp`, `BaseInstance.cpp`, `MinecraftInstance.cpp`, `tools/*` | All 135 global + 90 instance registrations transcribed | `crates/config/src/catalog.rs` | `tests/catalog_parity.rs` re-extracts registrations from the pinned source | Compares ids/synonyms/kinds, **not default values** yet. Startup fix-ups (PastebinURL migration, URL override reset) not yet implemented. |
| Settings semantics | `SettingsObject`, `Setting`, `OverrideSetting`, `PassthroughSetting` | Implemented: synonyms, typed defaults, dynamic defaults, override gates, passthrough write-through, reset, batched saves | `crates/config/src/store.rs` | 6 tests | `QVariant` conversion edge cases (e.g. bool default `toInt`) follow Qt only for the kinds Prism uses. |

### M2 — Oracle harness + first golden fixtures (2026-12-01)

| Item | Status | Where |
|---|---|---|
| Prism 12.0.0 headless in Docker, mocked MSA/XBL/XSTS/MC services, real meta/libraries/assets (D-013) | Working | `tests/parity/`, `tools/mock-mcauth`, `tools/fakejava` |
| Capture → golden fixtures (launch argv/cwd/stdin/env, Java checker call, auth requests, files Prism wrote) | Working | `tests/parity/capture.py`, `tests/fixtures/prism-12/vanilla-1.21.4/` |
| Golden: Qt-written `instance.cfg` / `prismlauncher.cfg` re-saved byte-identically | **Pass** | `crates/config/tests/prism_golden.rs` |
| Golden: Prism-written `mmc-pack.json` re-serialised byte-identically | **Pass** | `crates/instance/tests/prism_golden.rs` |
| `bora-qtjson` (QJsonDocument Indented/Compact writer) | Implemented | `crates/qtjson` |
| `bora-paths` (data-dir resolution incl. portable/env/Snap/Flatpak candidates) | Implemented, unit-tested | `crates/paths` |
| `bora-instance::pack` (`mmc-pack.json` model incl. `cachedVolatile`/`volatile` quirk) | Implemented | `crates/instance` |

Findings from the first oracle run (all must be reproduced):
- After a launch Prism writes **every** instance setting into `instance.cfg`, including
  values inherited from global settings (e.g. `JavaPath` with `OverrideJavaLocation=false`).
- Prism 12 assigns a `uuid` (32 hex chars, no dashes) to every instance on load.
- `JavaSignature` is a SHA-1 Prism stores after the Java check; algorithm still to port.
- JVM args include the component's `+jvmArgs` from meta (`-XX:+UnlockDiagnosticVMOptions
  -XX:-UseBASE64Intrinsics` for 1.21.4).
- The classpath for 1.21.4 on x86_64 contains the `linux-aarch_64` netty native as well.
- `sessionId` in the launch script is `token:<access token>:<profile id>`; `userType msa`.
- A profile without `skin{id,url,variant}` makes Prism drop the whole account profile.

### M3 — Oracle scenario matrix (2026-12-01)

12 scenarios captured from Prism 12.0.0 into `tests/fixtures/prism-12/` (≈1 MB):
vanilla 1.21.4, 1.7.10, 1.2.5, b1.7.3; Fabric 0.20.1 and Quilt 0.30.2 on 1.21.1;
Forge 47.4.28 (1.20.1), 14.23.5.2859 (1.12.2), 7.8.1.738 (1.5.2); NeoForge 21.1.268;
LiteLoader 1.12.2; `tricky-settings`.

| Test | Result |
|---|---|
| 24 Qt-written `.cfg` files re-saved byte-identically (`crates/config/tests/prism_golden.rs`) | Pass |
| `tricky-settings`: values Prism *used* (launch argv/stdin/env) equal what `bora-config` reads (`prism_read_semantics.rs`) | Pass |
| 12 Prism-written `mmc-pack.json` re-serialised byte-identically | Pass |
| `bora-instance`: discovery + `instgroups.json` | Unit-tested (no oracle yet: Prism only writes groups on UI changes) |

More findings (to reproduce in the launch pipeline):
- Launch script `traits` lines come from a `QSet`: order varies between runs; compare as a set.
- `INST_JAVA_ARGS` seen by pre-launch/post-exit commands differs from the game's: it is
  computed before meta/Java are known (has `-XX:PermSize=128m`, lacks meta `+jvmArgs`).
- Join-server with quick-play-capable versions still goes through the launch script
  (`serverAddress`/`serverPort`), not `--quickPlayMultiplayer`.
- Wrapper command values containing `=` are stored quoted; wrapper env reaches the game.
- `-DLWJGL_DISABLE_XRANDR=true` is added for LWJGL2 versions when `xrandr` is missing.
- Legacy (≤1.5.2): `NewLaunchLegacy.jar` prepended to the classpath, `launcher legacy`,
  positional `<user> <session>` params, assets reconstructed into `minecraft/resources`;
  Forge 1.5.2 adds `-Dfml.ignoreInvalidMinecraftCertificates=true
  -Dfml.ignorePatchDiscrepancies=true`, FML libs land in `minecraft/lib`, the classpath
  uses the jar-modded `minecraft.jar`.
- Forge ≥1.13 and NeoForge launch through `io.github.zekerzhayard.forgewrapper.installer.Main`.

### M4 — `bora-meta`: version files and LaunchProfile (2026-12-01)

| Part | Prism source | Tests |
|---|---|---|
| `Version` comparison | `Version.cpp` | Prism `Version_test` cases + all FlexVer vectors (`tests/fixtures/prism-src/Version`) |
| `GradleSpecifier` | `GradleSpecifier.h` | Prism `GradleSpecifier_test` cases |
| `RuntimeContext`, `Rule` | `RuntimeContext.h`, `Rule.cpp` | unit (incl. `os` without `name` = global rule) |
| `Library` parse/resolve, storage paths, natives `${arch}`, local hint, planned downloads | `Library.cpp`, `MojangVersionFormat.cpp`, `OneSixVersionFormat.cpp` | Prism `Library_test` cases (legacy, local override, natives, `test_onenine_*`) |
| `VersionFile` parse + `applyTo` | `OneSixVersionFormat.cpp`, `VersionFile.cpp` | via oracle test |
| `LaunchProfile` + `getLibraryFiles` | `LaunchProfile.cpp`, `MinecraftInstance` | **oracle**: for all 12 scenarios the classpath (incl. jar-modded `minecraft.jar`, LiteLoader, ForgeWrapper, the x86_64 + aarch_64 netty quirk), main/applet class, traits (as set), tweakers, `+jvmArgs` and asset index equal what Prism 12.0.0 launched with |
| Instance → profile (patches vs meta files, disabled components) | `PackProfile`/`Component` | oracle (meta-file path only; no patch scenario yet) |

Fixtures now also contain the exact meta version files each scenario resolved
(`tests/fixtures/prism-12/*/meta/`). Not yet ported: meta *index* files
(`index.json`, `<uid>/index.json`), `ComponentUpdateTask` dependency resolution,
native extraction (`ExtractNatives`), jar-mod building (`ModMinecraftJar`).

### M5 — `bora-launch`: launch command construction (2026-12-01)

Pure functions, no spawning: `java_arguments`, `extra_arguments`,
`minecraft_arguments` (token replacement), `launch_script`, `game_command`
(classpath + helper jars + natives path + entry point), `process_invocation`
(wrapper), `env::{clean_environment, variables, create_environment,
create_launch_environment}`, `cmdline::{split_args, expand_variables, process}`,
`JavaVersion`, `MinecraftTarget::parse`, `AuthSession`/offline UUID. Filesystem
probes go through a `HostFs` trait.

| Test | Result |
|---|---|
| **Oracle, 12 scenarios**: full argv, stdin launch script (traits as a set, plus Prism's trailing `launch` line), game environment, pre-launch and post-exit command environments | **Pass** — byte-identical |
| Mutation check (wrong launcher version / inverted PermGen rule) | Test fails as expected (not vacuous) |
| Offline UUID | Equal to `java.util.UUID.nameUUIDFromBytes` on a real JVM |
| `splitArgs`, `expandVariables`, `CleanEnviroment`, `QDir::absolutePath`, `MinecraftTarget::parse` (incl. quint16 truncation), `JavaVersion` | unit |

Follow-up scenarios (21 total now) added and passing: `maximized` (offscreen screen
reports 800x800 available), `maximized-legacy` (`windowParams maximized`),
`performance` (Zink overrides the discrete-GPU fallback's GLX vendor; MangoHud is a
no-op without detected support), `native-overrides` (existing custom GLFW path used,
missing OpenAL path ignored), `online-fixes` (Java 21 + IgnoreJavaCompatibility →
`--add-opens`, `onlineFixes true`), `offline-mode` (`--offline Steve` → `sessionId -`),
`offline-account` (Offline account → `token:0:<offline uuid>`, user type `offline`),
`custom-patch` (patch component: `+jvmArgs` tokens incl. unknown → empty, local
agent `-javaagent:…=foo=bar`, `+tweakers`, `+traits`, local libs, osx-only lib
filtered), `dot-minecraft` (`.minecraft` game root).

Still not covered: demo mode (Prism asks via a dialog), macOS/Windows arguments,
server SRV lookup, MangoHud with a real library, switcheroo GPU env.

### M6 — Dependency resolution and meta indexes (2026-12-01)

| Part | Prism source | Tests |
|---|---|---|
| `bora_meta::resolve` — `ComponentUpdateTask` resolution (load files, `updateCachedData`, gather/compose requirements, trivial removals of volatile dependency-only components, add missing deps at the first dependee's index in uid order, change dependency-only versions, recurse) | `minecraft/ComponentUpdateTask.cpp`, `Component.cpp`, `PackProfile.cpp` | **oracle**: every scenario's input `mmc-pack.json` resolves to the byte-identical file Prism wrote (21/21; `offline-mode` compared to the online result, D-014). Mutation (append instead of insert) → 21 failures. |
| `bora_meta::index` — `index.json`, `<uid>/index.json`, format version rules, newest-first ordering, `recommended`, `getRecommendedForParent`, `getLatestForParent`, `getLatest` | `meta/JsonFormat.cpp`, `meta/VersionList.cpp` | real index snapshot (`tests/fixtures/prism-meta-index`, gzip) parses; selections consistent with the oracle scenarios |

Prism bug found by the oracle and deliberately not reproduced: offline-mode launches
fail component resolution and start the game without LWJGL (D-014).

Not yet: fetching/caching meta over HTTP (with sha256 check against the index), the
UI-driven update actions (`UpdateActionChangeVersion`, `…LatestRecommendedCompatible`,
`…ImportantChanged`, `…Remove`).

### M7 — `bora-net`: download engine and metacache (2026-12-01)

| Part | Prism source | Tests |
|---|---|---|
| `cache::MetaCache` — `metacache` index (version "1", sorted bases/paths, omitted empty strings, eternal vs age fields), `resolveEntry` staleness (missing file, ETag, mtime→md5, expiry), `updateEntry`, Prism's 15 bases | `net/HttpMetaCache.cpp` | **oracle**: the `metacache` Prism wrote in each of 21 scenarios reloads and re-saves byte-identically; unit tests for every staleness rule and lifetime header (`Cache-Control max-age`, `Expires`, `Age`, default 7 days, eternal) |
| `job::NetJob` — concurrency limit, inactivity timeout, job retries (`NetworkRetryLimit`), 429 backoff / `Retry-After`, conditional requests + 304, cache hits, checksum validation before atomic rename, `AcceptLocalFiles`, cancellation, progress events, **resumable `Range` downloads** | `net/NetJob.cpp`, `net/Request.cpp`, `net/MetaCacheSink.cpp`, `net/FileSink.cpp` | integration tests against a scripted local HTTP server (7 tests); live smoke test against meta.prismlauncher.org (`--ignored`) |
| `checksum` — MD5/SHA-1/SHA-256/SHA-512 | `net/ChecksumValidator.h` | known vectors |
| Proxy (None / System / SOCKS5 / HTTP with auth) via reqwest + rustls | `Application::updateProxySettings` | builds only — not exercised against a proxy yet |

Not yet: API header proxies (CurseForge key, Modrinth token), paste upload,
`ProxyType` settings wiring, downloads for the game itself (next).

### M8 — `bora-gamefiles`: game file update (2026-12-01)

| Part | Prism source | Tests |
|---|---|---|
| `plan::plan_libraries` (libraries, natives, maven files, agents, main jar; jar mods from `jarmods/`; missing `local` artifacts reported) | `LibrariesTask`, `Library::getDownloads` | **oracle**: for all 20 scenarios that download, the planned set equals the `libraries` entries Prism recorded in its fresh metacache |
| `plan::plan_fml_libs` + `fmllibs` table | `LegacyFMLLibrariesTask`, `VersionFilterData` | **oracle**: equals Prism's `fmllibs` entries (Forge 1.5.2) |
| `plan::plan_asset_index`, `assets::{parse_index, plan_objects}` | `AssetUpdateTask`, `AssetsUtils` | **oracle** for the index id; unit test for objects (missing/size mismatch, duplicate hashes once) |
| `run::Updater` (folders, eternal SHA-1-checked library cache entries, FML copy into `<game>/lib`, forced asset-index refresh, object downloads) | the four update tasks | end-to-end against a local server (files, metacache entries, no re-download on second run, local-missing is fatal) |
| `meta_files::MetaFiles` (BaseEntity: local file if its SHA-256 matches, else download with SHA-256 + JSON validation; offline uses local only) | `meta/BaseEntity.cpp` | local server: chain index → list → version, offline reuse, tampered local file refetched, mismatching server file rejected and not kept |
| **Live**: vanilla 1.21.4 libraries + asset index downloaded from the real Mojang servers | — | 71 libraries + index 19 **byte-identical** to the files Prism downloaded (`--ignored`, needs `BORA_ORACLE_CACHE`) |

Deliberate improvement (D-015): legacy FML libraries are SHA-1 verified (Prism has
the hashes but does not check them).

Not yet: asset reconstruction for legacy versions (`ReconstructAssets`, virtual
/ `resources` copies), native extraction, jar-mod building, wiring the update into a
launch task, progress reporting to a UI.

### M9 — First real launch (2026-12-01)

| Part | Prism source | Tests |
|---|---|---|
| In-JVM helper `NewLaunch.jar` / `NewLaunchLegacy.jar` and `JavaCheck.jar`, vendored from Prism 12.0.0 (D-005), built as Java 7 bytecode in a JDK 8 container (`java/build.sh`) | `libraries/launcher`, `libraries/javacheck` | class sets identical to the jars shipped in the Prism AppImage |
| `bora_launch::runtime` — `create_game_folders`, `java_signature`, `check_java`/`parse_java_check`, `extract_natives` (all entries like 12.0.0, `.jnilib`→`.dylib`, **path-traversal and symlink entries rejected**), `remove_natives`, `reconstruct_assets`, `spawn_game` (script + `launch` on stdin, stdout/stderr lines) | `CreateGameFolders`, `CheckJava`, `JavaChecker`, `ExtractNatives`, `ReconstructAssets`, `LauncherPartLaunch` | unit tests incl. a malicious native jar |
| `apps/cli` — `bora-cli [-d DIR] launch <id> --offline <name>`: data dir, settings, discovery, meta chain + resolution (saves `mmc-pack.json`), Java check writing `Java*` settings, compatibility check, library / FML / asset update, natives, assets, command, launch, play-time and `lastLaunchTime` | `createLaunchTask` | **E2E** (`tests/e2e/run.sh`): real OpenJDK 21 + Xvfb + Mesa launches vanilla 1.21.4 to the title screen (texture atlases created, screenshot captured) |

Known gaps: Microsoft accounts (offline only), auto Java download, no log
level parsing, no crash detection, legacy/loader E2E runs not done. (Jar mods
and pre/post commands: done in M11.)

### M10 — Post-launch instance state materialisation (2026-12-01)

Prism's `LaunchController::launchInstance` calls `BaseInstance::reloadSettings`
before creating the launch task; `SettingsObject::reload()` re-`set()`s every
registered setting to its resolved value, and `Setting::set` only writes when
the stored value differs. Together with the constructor-assigned `uuid` this
is why an `instance.cfg` that starts with 4 keys has 83 after one launch —
including values inherited from the globals (`JavaPath` with
`OverrideJavaLocation=false`) and, for passthrough settings, writes into
`prismlauncher.cfg` instead (`Java*`, `ConsoleMaxLines`).

| Part | Prism source | Tests |
|---|---|---|
| `Setting::set` changed check (write only when the stored value differs; `@Invalid` acts as absent; invalid new value removes the keys) | `settings/Setting.cpp`, `INISettingsObject.cpp` | unit (unchanged string/bool/int values, synonym cleanup, no-op saves) |
| `InstanceSettings::reload` + `GlobalSettings`/`InstanceSettings` set gating | `SettingsObject::reload`, `LaunchController.cpp:374`, `BaseInstance.cpp` | **oracle**: replaying uuid assignment + `reload` + the three play-time keys on every scenario's `before` instance reproduces the real Prism's `after` `instance.cfg` **byte-identically (21/21)**; mutation (reload no-op) → 21 failures |
| `uuid` assignment on load (`QUuid::createUuid().toString(Id128)`: 32 lowercase hex, v4 bits) | `BaseInstance.cpp:89-96, 275-280` | shape checked against every fixture uuid; unit test for ours |
| CLI: negative `totalTimePlayed` reset, uuid, `reload()` at launch start, play-time writes gated on `RecordGameTime` (`setMinecraftRunning`) | `BaseInstance.cpp` constructor + `setMinecraftRunning`, `LauncherPartLaunch.cpp:220` | offline smoke launch through `fakejava` reproduces the fixture `instance.cfg` (modulo uuid/times) and materialises `ConsoleMaxLines`/`ConsoleOverflowStop`/`JavaSignature` into the global cfg |

The passthrough semantics were already implemented in M1; this milestone adds
the `reload` driver, the `Setting::set` changed check and the CLI wiring, and
proves all of it against the oracle fixtures (CFG-05, INST-02 now IT).

Known gaps: settings Prism writes through UI-only paths (rename dialog's
folder renaming, icon picker, managed-pack dialogs) are not wired; those
belong to their own features. `JavaSignature` is written globally when the
Java location override is off, exactly like Prism.

## M11 — Jar mods and launch commands (2026-12-01)

| Part | Prism source | Tests |
|---|---|---|
| `bora_launch::jarmods::create_modded_jar` — reverse component order, `addedFiles` dedup, `.disabled` skipped, zip/single-file/folder mods, source jar merged last with the `META-INF` filter, target deleted on failure; `mod_minecraft_jar` (bin folder, stale jar removal) and `remove_modded_jar` (`finalize`) | `minecraft/launch/ModMinecraftJar.cpp`, `MMCZip.cpp::createModdedJar/mergeZipFiles`, `minecraft/mod/Resource.cpp` (type detection), Prism's error strings | unit (merge precedence, META-INF filter, disabled, folder/single-file, unknown type incl. missing files, stale rebuild, finalize removal, no-op without mods) |
| **Oracle**: fakejava now records the entry list (name, size, crc32) of the `bin/minecraft.jar` Prism built while the "game" runs (Prism deletes the jar again at finalize); re-ran `forge-1.5.2` → fixture `launch.json` gained `main_jar` (3088 entries, META-INF from the mod itself survives) | — | `crates/launch/tests/modded_jar_vs_oracle.rs` (`--ignored`, needs `BORA_ORACLE_CACHE`): our build from the same inputs (fixture meta + oracle-cache universal/client jars) is **identical in name, size, crc32 and order** |
| `bora_launch::runtime::run_launch_command` — `substituteVariables`, program+args split, game-root cwd, output lines returned, Prism's success/failure messages | `launch/steps/LaunchCommand.cpp`, `LoggedProcess.cpp` | tokio unit test (variable substitution, env passing, cwd, success + both failure modes with Prism's exact strings) |
| CLI: Pre-Load before meta load, Pre-Launch after the Java checks, Post-Launch after the game exits; all three share the environment captured at task-assembly time (stored settings, empty profile — matching `LaunchCommand`'s ctor); jar mods built after the update tasks and removed after game exit / spawn failure (`finalizeSteps` runs on failure too); play-time writes before the Post-Launch command, natives/jar removal after it (`finalizeSteps` order) | `MinecraftInstance::createLaunchTask` step order, `LaunchTask::finalizeSteps` | offline smoke: `tricky-settings` through fakejava with the commands redirected into the instance dir — captured prelaunch/postexit envs match the fixture byte-for-byte (all 10 keys incl. `INST_NAME` with quotes/commas/unicode, `INST_JAVA_ARGS` without meta `+jvmArgs`); `forge-1.5.2` smoke: FML jar-mod flags in the JVM args, jar built and cleaned up |

The commands' env semantics (computed before components/Java are known) were
already oracle-tested in M5; M11 adds the execution, the CLI step ordering,
and the jar-mod builder with its oracle evidence (VER-14, LAUNCH-03 now IT;
LDR-02 pending its E2E run).

## M12 — Loader and legacy E2E matrix (2026-12-01)

Real Minecraft launched by `bora-cli` to the main menu, one run per family
(`tests/e2e/run.sh <out> <mc> [uid@version…]`, Xvfb + Mesa llvmpipe; the
screenshot and game log land in `<out>`):

| Scenario | JVM | Result | Notes |
|---|---|---|---|
| vanilla 1.21.4 (M9) | 21 | menu | title screen, atlas lines |
| Fabric 0.20.1 on 1.21.1 | 21 | menu | "Loading Minecraft 1.21.1 with Fabric Loader 0.20.1" |
| Quilt 0.30.2 on 1.21.1 | 21 | menu | |
| NeoForge 21.1.268 on 1.21.1 | 21 | menu | |
| Forge 47.4.28 on 1.20.1 | 17 | menu | ForgeWrapper entry point |
| Forge 14.23.5.2859 on 1.12.2 | 8 | menu | LaunchWrapper/FML tweaker |
| vanilla 1.7.10 | 8 | menu | LWJGL 2.9.4 |
| Forge 7.8.1.738 on 1.5.2 | 8 | menu | jar-modded `bin/minecraft.jar` built by our `ModMinecraftJar` port, FML loads 3 mods, jar removed at finalize |

The JVM is picked per Minecraft era from the version's `compatibleJavaMajors`
(21 / OpenJDK 17 / Temurin 8 in the image). Two fixes came out of the matrix:

- **Regression** (introduced in M11): moving the game `InstanceInfo` ahead of
  component resolution froze `has_lwjgl2` at its pre-resolution value, so
  `-DLWJGL_DISABLE_XRANDR=true` was never passed — LWJGL2 versions crashed in
  `LinuxDisplay.getAvailableDisplayModes` (AIOOBE). The game context is now
  built after resolution (the launch-commands context stays pre-resolution,
  matching Prism); verified equal to the oracle argv for forge-1.5.2.
- The e2e image now ships `xrandr` (`x11-xserver-utils`): LWJGL2's XRandR
  helper shells out to the `xrandr` binary to enumerate display modes, so a
  desktop-like environment needs it. With both fixes all three legacy runs
  reach the menu.

LDR-01…05 → IT (oracle launch argv had covered them partially since M5; the
e2e runs complete the evidence). Not covered by e2e yet: LiteLoader, beta
versions, legacy Forge 1.12- (coremod-heavy packs).

## M13 — Game log parsing and crash detection (2026-12-01)

| Part | Prism source | Tests |
|---|---|---|
| `bora_launch::logparse` — `MessageLevel` (names, `fromName`, `takeFromLine` for the in-JVM helper's `!![LEVEL]!` prefix, `takeFromLauncherLine`), `guess_level` (log4j `[thread/LEVEL]` regexp, old Forge markers, Exception/Caused by, `overwriting existing`, indentation continues the previous level) | `MessageLevel.h/.cpp`, `logs/LogParser.cpp` | unit, ported from Prism's `XmlLogs_test` cases |
| `LogParser` — line-at-a-time state machine: complete log4j `Event` extraction (attributes, milliseconds timestamp, CDATA **content** without markers, entity decoding in character data), partial-event buffering across lines, the `<log4j:eventually`/`>`w<` anti-regression scan path, missing-`logger`/`timestamp`/`message` errors with Prism's exact strings | `logs/LogParser.cpp` | unit ports of `parseEventTimestamp`/`parseAngleBrackets` + fixture test `crates/launch/tests/xml_logs.rs` against Prism's own `tests/testdata/TestLogs`: vanilla 1.21.5 (25 entries) and TerraFirmaGreg (945/869) — **level sequences identical to Prism's expected-levels files, all 4 cases** |
| CLI console output: one `LogParser` per stdout/stderr (`LaunchTask::parseXmlLogs`), entries rendered as `[HH:mm:ss] [thread/LEVEL] [logger]: msg` (local time), plain lines through `takeFromLine`/`guess_level` with the shared previous-level state, `[Log4j Parse Error]` on parse failure | `LaunchTask::onLogLine/parseXmlLogs` | e2e: real vanilla 1.21.4 game output parsed in `game.log` |
| Crash detection: signal or non-zero exit → `Process crashed.`/`Process exited with code N.` then `Game crashed.` fails the launch (Post-Launch step skipped, finalizeSteps still run) | `LoggedProcess::on_exit`, `LauncherPartLaunch::onState`, `LaunchTask::emitFailed` | smoke: fakejava exiting 255 → exact Prism messages, `bora-cli` exit 1 |

Notes:
- Prism's 12.0.0 copy of `XmlLogs_test::parseEventTimestamp` omits the second
  event's `<log4j:Message>` line (fixed on their develop branch). The real
  `LogParser.cpp` (compiled and run with Qt as the oracle) rejects such an
  event with "Missing required attribute: message" — our port does the same;
  our test uses the corrected input.
- `takeFromLauncherLine` expects the launcher log's `0.000 LEVEL: ` format
  (no `:` inside the timestamp); a `12:34:56.789` prefix stops the scan on the
  first colon and yields Unknown, exactly like the C++.
- Still missing for LOG-06: crash-report scanning/marking (runtime UI state in
  Prism) — hence P.

## M14 — Spike S-UI-1: Slint vs egui (2026-12-02)

The UI-toolkit spike gating D-004 ran to completion: identical apps (four
scenarios — 1000-instance grouped list, 5000-row sortable/filterable mods
table, 100k-line console stream at 5000 lines/s with the real `guess_level`
colouring, Modrinth-markdown + converted-CurseForge-HTML changelog) driven
by an identical scripted lifecycle, logged with the same PHASE/STAT
protocol, measured in the metrics container (Xvfb + llvpipe, release,
stripped). Thresholds were written before any run (`docs/S-UI-1.md`).

| | Slint 1.19.1 | egui 0.38 |
|---|---|---|
| Result | **pass (all)** | **pass (all)** |
| first frame | 11 ms | 1 ms |
| idle RSS | 180 MB | 153 MB |
| 100k-line stream | sustained, loop p95 1.0 ms | sustained, loop p95 5.4 ms |
| search 100k | 8.3 ms | 4.6 ms |
| binary | 25.6 MB | 23 MB |

Both pass → decided on the qualitative columns: **Slint primary** (declarative
separation, `@tr()` i18n, AccessKit), **egui fallback** (its 0.38 API rewrite
churn hit the spike itself: `App::update`→`App::ui`, `SidePanel`→`Panel`).
D-004 → Accepted. Spike apps and fixtures kept under `spikes/`
(`spikes/*/target` git-ignored; logs in `spikes/out/`).

## M15 — UI layer begins: `api` crate + GUI (Slint) + engine extraction (2026-12-02)

D-004 accepted (M14) → the UI layer starts, shaped by `ARCHITECTURE.md` §5
(UI never duplicates business logic):

- **`crates/api`** — the typed UI interface as pure serde types:
  `Command` (LaunchInstance/CreateInstance/StopInstance/SaveGroups),
  `Query` (ListInstances/InstanceDetails), `Event` (TaskStarted/…Finished,
  LauncherLine, GameLogLines, InstanceChanged, InstancesChanged) plus
  `InstanceSummary`/`InstanceStatus`/`LogLine`/`MessageLevel`. Wire format
  pinned by a JSON round-trip test (GUI-internal, CLI and future IPC use the
  same encoding).
- **`crates/engine`** — the launch pipeline extracted from the CLI's
  `main.rs` wholesale (all oracle-verified behaviour unchanged): the pipeline
  is now `launch(LaunchOptions, Arc<dyn EventSink>)` reporting through
  `EventSink` (launcher lines, parsed game lines, crashed). The CLI is a
  thin front-end again (`bora_engine::run_launch`).
- **`apps/gui`** (binary `bora`, Slint per D-004): main window with the instance
  list (discovery + names via the real settings stack), selection, launch
  button, live console with level colours fed by the engine's parsed
  `LogLine`s (channel → event-loop pump), status bar, busy/crashed state.
  Verified headless in the metrics container: window renders with content
  (screenshot vs empty-root baseline), runs a full offline lifecycle without
  crash. The GUI itself carries no business logic: every decision goes
  through `bora-engine`/`bora-api`.

Status of the affected feature rows: this milestone makes the UI layer
*exist* (INST-18 partial: flat list, no groups yet; console streaming works,
search/filter pending) — none of it counts as IT; the e2e-UI evidence rows
stay NI/P as before. The parity-relevant behaviours (discovery, settings,
launch, log parsing) were already oracle-tested in M4–M13 and are unchanged by
the extraction (CLI output identical on the smoke run).

## M16 — GUI v2: groups, console search, instance details (2026-12-02)

Grows the GUI (M15) toward the real main window:

- **Grouped instance list** (`INST-04` UI half): rows interleaved with group
  headers read from the real `instgroups.json` (`bora_instance::groups`, the
  oracle-verified parser from M2); ungrouped instances stay on top. Headers
  carry the group name; collapse is pending (row model keeps one flat list).
- **Console search** (`LOG-03` partial): the search field filters the
  visible model (rebuild over all parsed lines) and shows `n / total lines`;
  incoming lines respect the active filter.
- **Instance details tab** (`Query::InstanceDetails` rendering): id,
  `mmc-pack.json` components (`uid@version`), name/memory/java/playtime
  settings — read through the real settings stack on selection.
- GUI carries no business logic (rule §5): discovery, groups, settings and
  parsing all come from the core crates; the launch pipeline runs in
  `bora-engine` on a background thread, reporting through the channel pump.

Verified headless in the metrics container with a 4-instance/2-group data
dir: window renders with content (12.3 KB screenshot, group-header pixels
present at the expected ~27k count for 3 headers × 30 px), full offline
launch lifecycle without crash.

## M17 — `bora-resources`: JSON text components + `pack.mcmeta` (2026-12-02)

First piece of the local-resources block (RES), ported with Prism's own test
data as the evidence:

- `bora_resources::process_component` — port of
  `DataPackUtils::processComponent` (`LocalDataPackParseTask.cpp`):
  Minecraft JSON text components → the HTML-ish descriptions Prism shows.
  Parity semantics mirrored exactly: `underlined`/`strikethrough` inheritance
  with override, wrap order `<u>` inner → `<s>` → `<span style>`, explicit
  `font-weight: normal` resets when `bold: false`, `extra` must be an array,
  `QString::number` double formatting, `open_url`-only click events.
- `bora_resources::process_mcmeta` (`PackMcmeta`) — port of `processMCMeta`:
  `pack_format`, `min_format`/`max_format` (scalar → `(n, 0)`, array → first
  two), description rendered through `process_component`; invalid JSON or
  missing `pack` object → `None` (Prism marks the pack invalid).

**Evidence: `tests/MetaComponentParse_test.cpp` ported against Prism's
`tests/testdata/MetaComponentParse` (vendored)** — all 5 cases
(basic/format/extra/link/mixed) pass byte-identically on first run,
mutation-verified (dropping `<u>` fails 3 cases). Plus unit tests for the
mcmeta format parsing.

This lands RES-02's description-rendering core (a quarter of the feature;
the mod metadata formats themselves are still NI). The crate joins the
workspace (`bora-resources` in `[workspace.dependencies]`).

## M18 — Mod metadata parsing (2026-12-02)

RES-02's core, ported from `LocalModParseTask.cpp` (`bora_resources::modmeta`):

- `ModDetails` (+ `LoaderType`, `ModLicense` in `bora_resources::licenses`) —
  everything Prism shows about a mod.
- `read_fabric_mod_info` — `fabric.mod.json`: authors as strings or
  `{name}` objects (schemaVersion ≥ 1), contact homepage/issues, license
  string/array/object forms, icon object picking the largest `WxH` key,
  depends keys except `fabricloader`/`minecraft`/`fabric-*` (note: `java`
  stays — Prism does not filter it either).
- `read_quilt_mod_info` — `quilt.mod.json` (schema_version 1 only): loader
  metadata, name defaulting to the mod id, contributors' *keys* as authors,
  contact homepage/issues, license forms, icon largest-square logic with
  first-entry fallback, depends array of ids or `{id, optional}` (optional
  skipped), `minecraft`/`quilt_*` filtered.
- `read_mcmod_info` — legacy `mcmod.info`: first object of `modlist`/
  `modList`, `mod_` prefix stripped, `Example Mod` name ignored, url scheme
  fixup, `authorList`/`authors`, `mod_MinecraftForge`/`Forge` dependencies
  skipped with `group:artifact@version` trimming.
- `read_mods_toml` — `META-INF/mods.toml` (Forge) /
  `META-INF/neoforge.mods.toml` (NeoForge): first `[[mods]]` table,
  optional properties from the root or the mod table, dependencies as array
  or table keyed by mod id (fallback: first key), Forge `mandatory` and
  NeoForge `type: "required"` gating, `""`/`forge`/`neoforge`/`minecraft`
  ignored.

**Evidence**: real mods — Fabric API 0.166.2+26.3 (`fabric.mod.json`),
Quilted Fabric API 7.7.0+0.92.2-1.20.1 (`quilt.mod.json`), Cloth Config
11.1.136-forge (`mods.toml`) — jars from Modrinth, metadata vendored in
`tests/fixtures/mod-metadata` (jars git-ignored; re-fetchable via
`download.sh`). Expectations hand-derived from the files + C++ semantics.
Two expectations were corrected *against* the implementation's first run by
re-reading the C++ (java dependency kept; TOML multiline trailing newline) —
both are Prism behaviours we now mirror knowingly.

Not yet: zip scanning (`processMod`'s archive walk), `forgeversion.properties`,
nilloader, litemod, `META-INF/MANIFEST.MF` version fallback.

## M19 — GUI v3: collapse, instance creation, console cap (2026-12-02)

- **Group collapse** (`INST-18` partial): headers clickable, collapsed
  groups keep only their header; state survives refreshes; list logic
  extracted to `apps/gui/src/list.rs` with unit tests.
- **Instance creation** (`INST-05` core): `bora-instance::create` — port of
  `VanillaCreationTask` + `InstanceList` staging/commit: staging dir under
  the data root, `instance.cfg` written through the settings machinery,
  `mmc-pack.json` with `net.minecraft` important=true + optional loader,
  commit by rename, group recorded in `instgroups.json`, staging cleaned
  on failure, bad ids / existing dirs rejected. GUI: New… dialog
  (id/name/version/group) wired to the core (no loader picker yet —
  that needs the meta index UI).
- **Console cap** (`LOG-04` partial): Prism's `ConsoleMaxLines` semantics —
  trim from the front past 100k lines.

## M20 — `bora-resources::modfolder` — the resource folder model (2026-12-02)

RES-01's core, ported from `ResourceFolderModel.cpp` (the base of the mods
folder model) with Prism's own test as evidence:

- `ResourceFolder` — list a folder of resources: classification by extension
  only (`Resource::parseFile`: `.jar`/`.zip`/`.nilmod` → zipfile,
  `.litemod`, folders; a *corrupt* jar still lists as a zipfile — metadata
  parsing just yields no details), `.disabled` suffix = disabled, zip/litemod
  entries parsed through M18's `process_zip`, sorted by file name.
- `install` (`installResource`): files overwrite (the plain destination is
  deleted first, keeping an existing `.disabled` twin), folders refuse to
  merge, self-install refused, trailing-slash normalization (GH-1178).
- `uninstall` (`uninstallResource`): match by file name with a chopped
  `.disabled` suffix, delete, rescan.
- `enable` (`Resource::enable`): rename to/from `.disabled`; folders and
  unknown refuse; no-op returns false; the `getUniqueResourceName` collision
  dance ported verbatim (`foo.jar.duplicate`, `…duplicate2`, … — Prism's
  `completeBaseName` keeps inner extensions), resolved inside the model dir.

**Evidence: `tests/ResourceFolderModel_test.cpp` ported against Prism's
`tests/testdata/Resources` (vendored)** — addFromWatch (fake 14-byte
supercoolmod.jar lists as a zipfile), removeResource (install×2 → uninstall×2
roundtrip), enable_disable (toggle + folders refuse), plus the chopped-name
uninstall and the collision dance. RES-01 → P (rename/open/drag&drop/view
are UI pieces on top).

## M21 — GUI v4: mods tab (2026-12-02)

- **Mods tab** per instance (INST-20's Mods page, first slice): lists the
  instance's `minecraft/mods` through M20's real `ResourceFolder` —
  classification (folder/file/zip/litemod), `.disabled` state as checkboxes
  wired to the enable/disable rename, parsed mod id/version from M18's zip
  scanner as columns, count in the title, refresh button, empty-state text.
- The launch now passes the GUI's resolved data dir explicitly (it was
  re-resolving inside the engine — same rules, but the two paths could
  drift).
- Evidence: a unit test drives the row construction against the real jars
  (Fabric API id/version extracted, QSL as zip, Cloth Config version, the
  loose fabric.mod.json classified plain file); headless render verified.
- Still NI/P: drag&drop install, open folder, view on platform (RES-01's
  remainder), the rest of the instance pages.

## M22 — GUI v5: resource packs; pack parsing core (2026-12-02)

- **`bora_resources::resourcepack`** — port of `DataPackUtils::process/
  processFolder/processZIP` (BasicInfoOnly) + the pack kinds:
  * resource pack — `pack.mcmeta` (M17's `process_mcmeta`, incl. JSON text
    component descriptions, pack_format/min/max);
  * texture pack (pre-1.6) — `pack.txt` as the description;
  * shader pack — a `shaders/` dir (folder) or entry prefix (zip) marks
    validity (the negative case from Prism's own test included);
  * folder vs zip classification through M20's `classify`.
  **Evidence: `ResourcePackParse_test`/`TexturePackParse_test`/
  `ShaderPackParse_test` ported against Prism's `testdata/Resources`,
  `testdata/TexturePackParse`, `testdata/ShaderPackParse` (vendored)** —
  all expectations from Prism (descriptions verbatim, formats 3/1/6,
  shaderpack3.zip the negative case).
  Found & fixed on the way: `process_mcmeta` rejected `pack.mcmeta` files
  with a UTF-8 BOM (Qt's parser skips it — now we do too).
- **GUI v5**: Resource Packs tab per instance (`minecraft/resourcepacks`)
  — name/description/format columns through the new parser, refresh,
  count in the title, empty state.

## M23 — `bora-nbt` + `servers.dat` (2026-12-02)

- **`crates/nbt`** — Java Edition NBT (big-endian) read/write, the subset
  Prism's servers.dat handling uses: all 12 tag types, modified-UTF8 names,
  `TAG_List` single-element typing, root compound ("") with
  no-trailing-bytes check, plus the gzipped variant (`level.dat`).
  Wire format pinned by byte-level tests (root layout, servers list shape,
  End markers) and roundtrips of every scalar/array type.
- **`bora_resources::servers`** — port of `ServersPage.cpp`'s `Server`
  struct + `ServersModel::load`/`saveInternal`: `servers.dat` in the
  instance root — `name`/`ip` (trimmed on save, like the C++), `icon`
  (base64 PNG, written only when non-empty), `acceptTextures`
  (ASK absent / ALWAYS 1 / NEVER 0).
  Byte-level test pins the wire shape; roundtrip covers every field
  branch; an `examples/gen_servers.rs` helper emits a file to feed the
  real game (RES-10's file format half → P).
- Not yet (RES-10's remainder): the GUI page (edit/add/remove/reorder),
  the server-list ping (SLP) and DNS SRV resolution (`McClient`/
  `McResolver`).

## M24 — Microsoft accounts (2026-12-03)

- **`crates/auth`** — port of `minecraft/auth`: device-code login, silent refresh,
  Xbox Live → XSTS → Minecraft Services → entitlements → profile → skin, `accounts.json`
  v3 codec, account list with the refresh token in the OS keychain (D-016).
- **Engine/CLI** — `bora-cli login`, `bora-cli accounts`, `bora-cli logout <name>`, `bora-cli launch <id>
  [--profile NAME]`; the default or per-instance account is used otherwise. When the auth
  servers are unreachable the game starts offline. Tokens are censored in the console.
- **Evidence**: against `mock-mcauth`, our refresh sends the same requests and yields the
  same account as the recorded Prism run (`dot-minecraft` scenario), and the session line
  of the launch script matches; Prism's `accounts.json` roundtrips byte for byte. The
  keychain test (`cargo test -p bora-auth -- --ignored`) passed with gnome-keyring in a
  container. E2E vanilla 1.21.4 (offline player) still reaches the menu.
- Not verified: a login against the real Microsoft services (needs D-007).
- Not yet: browser login (AUTH-01), importing Prism's offline
  accounts, demo mode, profile setup, skins; Prism's automatic request retries; a second
  launch refreshes an account that is already in a running game (Prism does not).

## M25 — GUI v6: accounts (2026-12-03)

- **Player selector** (accounts or an offline name, remembered between starts; the chosen
  account becomes the default one) and **accounts dialog** (device-code login with cancel,
  log out), over `bora_engine::account`.
- Launches now download missing files unless "Work offline" is checked (they never did),
  and launch errors are shown in the console and status bar (they were dropped).
- Fixed: the status bar sat in the middle of the window; the palette is always dark, as
  the colours assume.
- The HTTP client also trusts the system's certificates (D-011).
- Evidence: driven with xdotool in a container (Xvfb, software renderer, gnome-keyring,
  `mock-mcauth` with its CA installed): login, restart, lost session, launch of vanilla
  1.21.4 to the menu as the logged-in player and as an offline one, logout, cancel. This
  run is manual, not a script. With OpenGL (llvmpipe) in that container the window can
  stay on its first frame; M23's build does it too.

## Blockers / owner decisions

1. D-007: own MSA client ID (with Mojang API approval) and CurseForge key — owner will
   provide later. Auth is fully testable meanwhile through `mock-mcauth`.
2. ~~D-012: product name~~ — decided 2026-12-29: **Bora** (M57).

## M26 — Modrinth: search and install (2026-12-03)

- **`crates/modplatform`**: Modrinth v2 client (search, versions, projects), required
  dependencies (with Prism's Quilt/Fabric substitutions), verified downloads that replace
  the project's previous file, and packwiz metadata in `.index`.
- **GUI**: "Download…" in the Mods and Resource Packs tabs, over `bora_engine::resources`.
  Both tabs now follow `.minecraft` instances, and the mod list ignores hidden entries.
- Evidence: 8 tests over recorded API responses and Prism's packwiz test data. Manual run
  in a container against the real API: Mod Menu, Sodium Extra and their dependencies
  installed, replaced by other versions, and loaded by Fabric 1.21.4 up to the game's first
  screen. Prism reading our `.pw.toml` files has **not** been checked with the oracle.
- Missing: CurseForge, shader/texture/data packs, sort and category filters,
  `ModDownloadLoaders`, the `modrinth-download-meta` header, download
  progress, and Prism's review step (dependencies are installed without asking).

## M27 — Updates for mods and resource packs (2026-12-03)

- **"Check for updates"** in both tabs: old and new version, changelog, choice of what to
  update; disabled resources start unchecked, locked ones are skipped, and
  `ModUpdateReleaseTypes` applies. Files without metadata are identified by sha512.
- Evidence: tests over recorded API responses; manual run in a container against the real
  API (an unindexed Mod Menu and a disabled Sodium updated; a resource pack installed and checked).
- Missing: CurseForge (incl. murmur2), updating only selected mods, locking from the GUI,
  reinstalling files whose metadata remains, "Verify Dependencies" as its own action.

## M28 — Modrinth modpacks (2026-12-03)

- **New… → Modpacks…**: search Modrinth and create an instance from a pack: components,
  overrides, hash-checked files with fallback links, `ManagedPack*` settings, and locked
  mod metadata. Nothing is left behind when it fails.
- Multi-line launch errors no longer cover the window or overlap in the console.
- Evidence: tests with generated packs (including malicious ones); manual run in a container:
  Essentials++ (Fabric 1.21.11) installed from Modrinth and started to the game's first screen.
- Missing: choosing optional files, pack icons, cancelling. Not compared with Prism through the oracle.
  New instances always go to `<data>/instances`, whatever `InstanceDir` says.

## M29 — Modpack updates (2026-12-03)

- **Instance → Update modpack…**: switch an instance to another version of its Modrinth
  pack, downloading only what changed, with undo on failure (D-021).
- Refreshing the instance list keeps the selection and the running state.
- Evidence: tests, including a failure halfway that must leave the instance identical;
  manual run in a container: Essentials++ from 1.21.11 to 1.21.8 and back, then started.
- Missing: pack changelogs, updating from a file or URL (`ManagedPackURL`), offering an update
  when installing a pack that is already there (`SkipModpackUpdatePrompt`).

## M30 — Importing `.mrpack` files (2026-12-03)

- **New… → Import…**: create an instance from a Modrinth pack on disk, with a name and group.
- As in Prism (`promptForUntrustedMods`), bundled mods and files from outside
  `cdn.modrinth.com` are listed and must be agreed to; nothing is downloaded before.
- The file picker is `rfd` (desktop portal, else zenity).
- Evidence: tests; manual run in a container: a real pack and a copy with a bundled file
  imported, the former started. The picker was only tried with zenity, not with a portal.
- Missing: the other formats (CurseForge, Technic, Prism/MultiMC exports), URLs, drag and drop,
  `--import`, pack icons. Imported packs have no id, so they cannot be updated (as in Prism,
  which can update them from a file).

## M31 — Java management (2026-12-03)

- Launching picks a Java that fits the Minecraft version and downloads it from Mojang (or
  Adoptium/Azul, as listed in `net.minecraft.java`) if needed: pinned paths, then the managed
  Java, then installed ones. On by default when `JavaPath` is not set, as in Prism.
- **Instance → Java…**: choose an installed Java for one instance, or turn the automatic
  choice on or off for all. Updating a modpack forgets an automatic choice.
- Evidence: tests; manual run in a container without any Java: 1.21.4 (Java 21) and 1.16.5
  (Java 8) downloaded theirs and started. Offline, an installed Java was used.
- Missing: finding Java on Windows and macOS, choosing which Java to download or removing
  one, editing pinned paths, `*_JAVA_PATHS`. Archives (ARM) and macOS were only unit-tested.

## M32 — Instance settings (2026-12-03)

- **Instance → Settings…**: name, memory, Java arguments, window size, account, join on launch,
  commands, environment, performance, native libraries, online fixes, game time. Groups
  override the launcher's settings as in Prism; an invalid value saves nothing.
- The list is data (`crates/engine/src/settings.rs`) and only has settings the launch follows.
- An instance's account is used even if "Offline player" is selected.
- Evidence: tests; manual run in a container: memory, window size and account were used by the game.
- Missing: starting maximized (no screen size yet), MangoHud, GameMode, console and launcher
  window behaviour, SDL, PermGen, skipping the Java check, mod download loaders, latest version.

## M33 — Launcher settings (2026-12-03)

- **Settings…** above the instance list: the groups instances can override, plus Java, mod
  versions, downloads, proxy and services (including the Microsoft client ID). Same dialog and
  engine module as M32; refused while a game runs, since a launch writes the same file.
- Evidence: tests; manual run in a container: memory reached the game's Java arguments and
  downloads went through the configured proxy.
- Missing: folders, console, language, appearance, external tools, pinned Java versions,
  and everything M32 lists as missing.

## M34 — Version and loader picker (2026-12-03)

- **New…** lists the Minecraft versions (search, type filters) and the versions of NeoForge,
  Forge, Fabric, Quilt or LiteLoader that fit (`crates/engine/src/create.rs`). The folder is
  named after the instance, as in Prism. Offline, the lists of the last time are used.
- Evidence: tests; manual run in a container: Fabric and NeoForge instances created here reach
  the game's menu.
- Missing: icon, template folder, downloading the game files on creation.

## M35 — Copy, rename and delete instances (2026-12-03)

- Buttons below the instance list, over `crates/engine/src/manage.rs`. A copy can leave out
  worlds, mods and so on; renaming can include the folder; deleting moves to the trash and can
  be undone (Linux, Windows). Refused while the instance runs. Differences from Prism: D-023.
- Evidence: tests; manual run in a container: copied, renamed, deleted and restored with
  identical files; without a trash, a second confirmation deletes.
- Missing: copies made of links, icon choice, deleting an instance's shortcuts.

## M36 — Change an instance's version and loader (2026-12-03)

- **Instance → Version…** is the picker of M34 for an existing instance (`create::change`).
  Dependencies are resolved before anything is written; components the user added stay (D-024).
- Evidence: tests; manual run in a container: a Fabric 1.21.4 instance changed to Fabric 1.21.5,
  then to Forge 1.20.1, and both reached the game's menu.
- Missing: the rest of Prism's version page (jar mods, agents, order, customising, LWJGL version).

## M37 — Worlds (2026-12-03)

- **Worlds** tab (`engine::worlds`): list, copy, rename, back up, delete, import a zip, copy the seed.
- `bora-nbt`: Java's modified UTF-8, a depth limit, and replacing one string of a gzipped file.
- Evidence: tests; manual run in a container with a world made by Minecraft 1.21.4: renamed, copied,
  backed up, deleted, and the imported backup was played. The file picker of Import was not exercised.
- Missing: icons, data packs, world tools, joining a world from the list, world downloads.

## M38 — Servers (2026-12-03)

- **Servers** tab (`engine::servers`): list, add, edit, remove, reorder and join (`LaunchOptions::join_server`).
- Evidence: tests; manual run in a container: Minecraft 1.21.4 showed the edited list, and **Join**
  made it connect to the address (nothing listened there, so no server was entered).
- Missing: server status (players online, SRV records) and icons.

## M39 — Screenshots (2026-12-03)

- **Screenshots** tab (`engine::screenshots`): thumbnails, view, rename, delete. Thumbnails are made
  in the background, and only while the tab is open.
- Evidence: tests; manual run in a container with a screenshot taken in Minecraft 1.21.4.
- Missing: opening the folder, copying, several at once, upload (needs the owner's Imgur client ID, D-007).

## M40 — Shader packs and data packs (2026-12-03)

- **Packs** tab (`engine::packs`): resource packs, shader packs, the data packs of each world and the
  global ones; enable, delete, download and update from Modrinth.
- Evidence: tests; manual run in a container: a shader pack was installed, updated and deleted, and
  Minecraft 1.21.4 loaded a data pack installed into a world. Shaders were not tried in the game.
- Missing: adding local files, icons, several at once, changing the version of one pack.

## M41 — Mods page (2026-12-12)

- **Mods** tab (`engine::mods`): mods, core mods (Forge before Minecraft 1.6) and nil mods, shown
  when Prism shows their pages; names and versions from the mod or its metadata, the platform it
  came from; enable, add files, delete with its metadata, open the folder, download and update.
- `ResourceFolder::install` failed when only a disabled copy of the file was there; Prism adds the
  new file next to it.
- Evidence: tests (core mods follow the release date of Minecraft, real jars, metadata removed with
  the mod); manual run in a container: a mod disabled and moved to the trash, nil mods listed, the
  folder handed to `xdg-open`. The file picker was not exercised (no portal in the container).
- Missing: several at once, drag and drop, icons, details of the selected mod, opening its page.

## M42 — Console (2026-12-28)

- **Console** tab (`apps/gui/src/console.rs`): Prism's `LogModel` (`ConsoleMaxLines`,
  `ConsoleOverflowStop` with its message, a new log per launch), and from `LogPage` keep updating,
  wrap, colours, copy, clear, bottom, and find next/previous instead of a filter. Console font
  settings apply. `ShowConsole`, `ShowConsoleOnError` and `AutoCloseConsole` switch tabs (D-032);
  new Console groups in the launcher and instance settings.
- Evidence: tests; manual run in a container: a failed launch filled the log, wrapping on and off,
  find moved to the next match.
- Missing: uploading the log, find shortcuts, the other logs page (LOG-07).

## M43 — Server status (2026-12-28)

- New crate `bora-serverping`: Server List Ping and `_minecraft._tcp` SRV resolution, ported from
  `McClient.cpp`, `McResolver.cpp` and `ServerPingTask.cpp` (D-031). The servers tab pings in the
  background when shown, at most `NumberOfConcurrentTasks` at once, and shows players, version or
  the error, and the icon from `servers.dat`.
- Evidence: tests with local mock servers and a reply captured from a vanilla 1.21.4 server; manual
  run in a container: a local responder showed "3 / 20", a closed port "Offline".
- Missing: no Prism output to compare with; results are matched to rows by position.

## M44 — Exporting instances (2026-12-28)

- **Export…** (`engine::export`, `bora_instance::export`, `bora_modplatform::packexport`): the selected
  instance as a Prism zip or a Modrinth pack (name, version, summary, disabled files as optional).
  `.packignore` and Prism's default exclusions apply. In packs, mods with metadata from an allowed
  host and files Modrinth knows by their sha512 are downloaded by the pack, the rest go into
  `overrides/`; `modrinth.index.json` is written as Prism writes it (D-030).
- Evidence: tests (byte-exact index, lookup against a recorded response, export then import with our
  `.mrpack` reader, the zip discovered as an instance); manual run in a container: both formats
  written, logs left out of the zip.
- Missing: choosing files in a tree, CurseForge export, importing Prism zips (INST-11), an oracle.

## M45 — Instance list: icons, notes, sorting (2026-12-28)

- **Icons** (`bora_instance::icons`, `engine::icons`): the built-in icons of Prism's `multimc.qrc`
  (licenses in `crates/instance/icons/NOTICE`), custom icons in `IconsDir`, a picker with categories,
  search, add, remove and open folder; launching saves `icon.png` into an existing game folder, as
  `createLaunchTask` does (oracle `dot-minecraft`).
- **Notes** tab, written byte for byte like Prism (fixture `tricky-settings`).
- **Sorting** by `InstSortMode`, groups by name, a search box; double-click or Enter launches, or
  shows the Instance tab with `EditInstanceOnDoubleClick`; `SelectedInstance` is remembered; list
  shortcuts (Del, F2, F5, Enter, arrows, Ctrl+N/D/I/Z). D-033.
- Evidence: tests; manual run in a container: icons, search, notes saved, picker.
- Missing: collapsed groups are not saved to `instgroups.json`; no icon drag and drop; shortcuts only
  in the list.

## M46 — Importing instances and migration (2026-12-28)

- **Import** (`bora_instance::import`, `engine::import`): Prism and MultiMC instances from a zip, a
  folder or a URL, root found as in `InstanceImportTask`, extracted safely; Modrinth packs go to
  the `.mrpack` importer; CurseForge (D-007) and Technic packs are refused with a message.
- **Migration** (new crate `bora-migration`): finds Prism, PolyMC and MultiMC data, previews it
  without writing, copies it with `handleDataMigration`'s filter or opens it in place after a
  backup. D-034.
- Evidence: tests (export then import from a file, a folder and a mock URL; each launcher's layout
  in temp dirs); manual run in a container: a folder imported, a Prism install detected, previewed
  and opened in place with its backup, the Prism folder left untouched.
- Missing: Technic and CurseForge import, MIG-05 (Prism reading our output), opening in place only
  applies after a restart.

## M47 — Texture packs, components, other logs (2026-12-28)

- **Texture packs** in the Packs tab when the profile has the `texturepacks` trait; `pack.txt`
  parsed with Prism's `TexturePackParse` expectations. No download or `pack.png` yet.
- **Components…** dialog (`engine::components`, Prism's version page): list with problems, enable,
  move, remove, customise and revert, add to or replace Minecraft.jar, agents, empty components;
  patches written as Prism writes them. D-035.
- **Other logs** tab (`engine::logs`, `OtherLogsPage.cpp`): `logs/`, `crash-reports/`, gzipped logs,
  find, copy, delete; Prism's `TestLogs` and `GZip_test` data.
- Evidence: tests; manual run in a container: the dialog (add, remove with its question), the logs
  of an instance with a gzipped one. Texture packs were not seen in the GUI (no meta offline).
- Missing: texture pack downloads and icons; JSON edit, import components, install loader and online
  reload in the dialog; log upload.

## M48 — Technic modpacks (2026-12-29)

- **Import** (`bora_modplatform::technic::processor`, `TechnicPackProcessor.cpp`): Technic zips and
  folders are imported instead of refused: `bin/modpack.jar` (its `version.json`, or the jar as a
  jar mod with Forge from `forgeversion.properties`), `bin/version.json` (Forge, NeoForge, Fabric,
  Quilt), the pack in `minecraft/`, `iconKey` only when not `default`.
- **Platform** (`bora_modplatform::technic`, `engine::technic`): trending, search, `#slug` and API URLs
  with `build=multimc` and `cid` from `TechnicClientID` when set (empty by default); pack metadata;
  Solder builds (recommended selected); single-zip and Solder installs (md5 checked); the logo as
  the `technic_<slug>` icon. D-037.
- **GUI**: a "Technic…" window from the import dialog; the Technic client ID in the settings.
- Evidence: unit tests from Prism's code paths, mock-server tests (search, zip, Solder, bad md5),
  engine import and install tests; manual run in a container: a Technic zip with a Forge
  `bin/version.json` imported (`net.minecraft` 1.12.2 + Forge 14.23.5.2860), Prism's
  "inheritsFrom is missing" error for a vanilla one, the window's error offline.
- Missing: an oracle scenario (Prism importing the same zip), cancel and byte progress, the window
  as a page of the new-instance dialog.

## M49 — Texture pack downloads, the rest of the components dialog, log upload (2026-12-29)

- **Texture packs** are downloaded from Modrinth's resource packs for every Minecraft version up
  to 1.6 (`TexturePackModel.cpp`); resource, texture and data packs show their `pack.png`.
- **Components…**: import components (copied as patches), edit (the `JsonEditor` or the system's
  program), online reload, install loader (the version dialog, D-024) and download all
  (`createUpdateTask` without a launch, the same update step as a launch). D-038, D-038b.
- **Log upload** (`PasteUpload.cpp`, `AnonymizeLog.cpp`, `GuiUtil::uploadPaste`): 0x0.st, hastebin,
  paste.gg and mclo.gs (default), with the confirmation, mclo.gs truncation and the link in the
  clipboard; from the console and Other logs; the service in the launcher settings. The
  `PastebinType` default is now mclo.gs (3), as in Prism 12.0.0. D-038a.
- Evidence: unit tests and mock servers for each service and for Download all; manual run in a
  container: the dialog with every button inside it, Download all refused without an account with
  Prism's message, the upload question and its error offline.
- Missing: the loader conflict questions of `InstallLoaderDialog`; Prism evidence for paste;
  texture pack downloads not seen in the GUI (no network).

## M50 — Shortcuts, instance actions, Folders menu, collapsed groups (2026-12-29)

- **Shortcuts** (`engine::shortcuts`, `ShortcutUtils.cpp`, `CreateShortcutDialog.cpp`,
  `FS::createShortcut`): Linux `.desktop` files as Prism writes them, the 64 px `icon.png`, desktop /
  applications menu (XDG) / other targets, macOS `.app` bundles, the `shortcuts` setting as compact
  JSON; deleting or trashing the instance takes its shortcuts along, undo brings them back.
  `bora` takes Prism's `-l/--launch <id|uuid>`, `-s`, `-w`, `-a`, `-o`. D-036.
- **Instance actions and Folders menu** (`MainWindow.cpp`): change group, instance folder, kill;
  the Folders menu entries in Prism's order, created as `openPath(…, true)` creates them.
- **Collapsed groups** are saved as `hidden` / `ungrouped.hidden` in `instgroups.json`; an
  "Ungrouped" header as Prism's.
- Evidence: tests (expected `.desktop` bytes derived from `FileSystem.cpp`, shortcuts written to
  temp dirs only, `instgroups.json` layout, folder paths); manual run in a container: a desktop
  shortcut written with `--launch <uuid>` and tracked in `instance.cfg`, the Folders menu (a missing
  folder created), an instance moved to a new group and the group collapsed in `instgroups.json`.
- Missing: Windows `.lnk`, the Flatpak exec command, the shortcut icon picker, group
  rename/delete/icon, demo launch, a real menu bar.

## M51 — ATLauncher modpacks (2026-12-29)

- **Platform** (`bora_modplatform::atlauncher`, `ATLPackIndex/Manifest/ShareCode.cpp`,
  `AtlListModel/AtlFilterModel.cpp`): `packsnew.json` (public, non-system packs with a version),
  search (`#id`, name), the three sortings (`StringUtils::naturalCompare` for names), every
  `Configs.json` field Prism reads, share codes, logos in `cache/ATLauncherPacks/logos` (icon
  `atl_<name>`).
- **Install** (`atlauncher::install`, `ATLPackInstallTask.cpp`): Configs.zip (sha1), mods by
  download type and mod type (folders, jar mods, Forge as a component, extract/decomp/pack
  extracts; md5, safe paths), optional mods with `AtlOptionalModDialog`'s rules
  (`atlauncher::optional`), the libraries patch (LiteLoader by md5, detected names, exemptions),
  the loader (recommended/latest/chosen/fixed), the pack patch (main class, tweakers),
  `instance.cfg` with ManagedPack `atlauncher`; keeps/deletes for reinstall/update. Prism's
  questions are answered before the install. D-039.
- **GUI**: an "ATLauncher…" window from the import dialog: list, search, sorting, versions, the
  install message, the optional mods dialog (warnings, share code, recommended, clear all), the
  loader version chooser.
- Evidence: unit tests from Prism's code paths, mock-server tests
  (`crates/modplatform/tests/atlauncher.rs`: a full pack with exact patches and component order,
  loaders, failures), an engine install test; manual run in a container: the window and its error
  offline.
- Missing: the blocked-mods dialog (browser downloads fail), an oracle scenario, cancel and byte
  progress.

## M52 — FTB modpacks (2026-12-29)

- **FTB** (`bora_modplatform::ftb`, `engine::ftb`, `FTBPackManifest.cpp`, `FTBPackInstallTask.cpp`,
  `FtbListModel.cpp`, `FtbFilterModel.cpp`): the list from `modpack/all`, each pack one by one,
  versions newest first, sorting by plays/installs/name and the filter; install into `.minecraft`
  with sha1 checks, server-only files skipped; `net.minecraft` + the loader; `ManagedPack*=ftb`; the
  square art as the `ftb_<safeName>` icon. Files only on CurseForge are blocked files: found by hash
  in the downloads and central mods folders or a chosen folder, skipped only when the user agrees
  (D-040).
- **FTB App import** (`ftb::app`, `import_ftb/*`): instances from `FTBAppInstancesPath` and the FTB
  App's `instanceLocation`; `instance.json`, the legacy `version.json` loader; the folder copied
  into `minecraft/` (outside links refused); `OneSix`, `totalTimePlayed`, `JvmArgs`; `folder.jpg` or
  `.ftbapp/logo` as the icon.
- **Legacy FTB** (`ftb::legacy`, `legacy_ftb/*`): public, third-party and private
  (`private_packs.txt`) XML lists, the zip install (Forge from `pack.json`, jar mods from
  `instMods`). The CDN (`dist.creeper.host/FTB2`) was not contacted; whether it still serves is
  unknown.
- **GUI**: an "FTB…" window from the import dialog with FTB, FTB App and FTB Legacy tabs and the
  blocked-files dialog.
- Evidence: unit tests from Prism's code paths, mock-server tests (list, install, blocked files,
  bad sha1, path traversal, legacy), fixture folders for the FTB App, engine tests; manual run in a
  container: the window and its error offline.
- Missing: oracle scenarios, CurseForge resolution (D-007), a file watcher in the blocked-files
  dialog, cancel and byte progress.

## M53 — Themes, menu bar, drag and drop (2026-12-29)

- **Themes** (`bora_engine::themes`, `ui/themes/*`): System, Dark and Bright with Prism's palettes,
  custom `themes/<name>/theme.json` (colours, log colours), QSS-only themes listed. Every window
  paints from a `Theme` global; Slint's widget style follows the window colour; the System theme
  follows the system's light or dark setting. Icon themes are listed and saved. D-041.
- **Appearance page** (from the launcher settings): theme, icons, cat pack with folders and reload,
  enable cat, opacity, scaling, a preview.
- **Cat** (`CatPack.cpp`, `CatPainter.cpp`): Prism's built-in cats with their seasonal variants
  (licences in `apps/gui/cats/NOTICE`), `catpacks/` images and `catpack.json` variants, drawn behind
  the instance list with `CatOpacity` and `CatFit`.
- **Menu bar** (`MainWindow.ui`): with `MenuBarInsteadOfToolBar`, File, Edit, View, Folders,
  Accounts and Help replace the toolbar; Alt shows it otherwise. `StatusBarVisible` is applied. An
  About dialog: a GPL-3.0-only rewrite with a working name, not Prism.
- **Drag and drop** (`MainWindow::processURLs`): dropped files and folders open the import dialog
  with their path; mods are refused.
- Fixes: a network error is shown once; no stray scrollbar in the components dialog; the import
  dialog's buttons on two rows so the four platform buttons fit.
- Evidence: Prism's `CatPack_test` data (`tests/fixtures/prism-src/CatPacks`); unit tests for themes,
  colours, cat folders, sizes, settings and drops; manual runs in a container: the System, Nord,
  Bright and Dark themes, the cat, the Appearance page, the menus, About, a zip dropped with an XDND
  source then imported, the ATLauncher and FTB windows in the light theme.
- Missing: QSS and Qt widget styles; icon themes have no effect; animated cats show the first frame;
  Lock Toolbars, Clear Metadata Cache, news and update; URL drops, drops on Wayland.

## M54 — Blocked mods dialog, Windows shortcuts (2026-12-29)

- **Blocked mods dialog** (`bora_modplatform::blocked`, `bora_engine::blocked`, `apps/gui/src/blocked.rs`,
  `BlockedModsDialog.cpp`): one dialog for ATLauncher (md5, after the optional mods; cancelling fails
  with "Unknown download type: browser") and FTB (sha1; replaces its own dialog). Watched:
  `DownloadsDir` (subfolders per `DownloadsDirWatchRecursive`) and `CentralModsDir`, live through
  `notify` (polling if no watcher). Files are hashed only when their name matches exactly or
  loosely; dropped files are hashed whatever their name; Add Download Folder; Open Missing; it
  accepts by itself once all are found, OK reads "Skip" otherwise. D-042.
- **Windows shortcuts** (INST-17, `engine::shortcuts::lnk`, `FS::createShortcut`): `.lnk` files
  written from MS-SHLLINK with Prism's target, arguments, working dir and icon, and its MAX_PATH
  checks; Desktop and Start Menu via `SHGetKnownFolderPath`, else USERPROFILE/APPDATA.
- Evidence: unit tests from Prism's code paths, a watcher test with a real rename, the ATLauncher
  mock install through the dialog; `.lnk` byte layout against the spec, a Windows shortcut written
  and parsed on Linux.
- Missing: the dialog not seen in the GUI (it needs a pack install); a `.lnk` checked on real
  Windows; drops on Wayland.

## M55 — Translations, external tools (2026-12-29)

- New crate `bora-qm`: Qt `.qm` reader (port of `QTranslator::do_load/do_translate`: hashes, contexts,
  numerus rules) and Prism's `.po` reader (`POTranslator`). Checked against a `.qm` written by Qt's
  lrelease (ignored test, `BORA_QT_QM`).
- `engine::translations` (`TranslationsModel.cpp`): `index_v2.json` and local `mmc_*.qm` / `*.po`
  files, Prism's names and order, `Language` / `UseSystemLocale`, cached downloads from
  `i18n.prismlauncher.org` with the SHA-1 check. Fixture: Prism's index
  (`tests/fixtures/prism-translations/`).
- GUI: our translator in Slint's core (D-043); `@tr` with Prism's contexts and source texts for the
  menu bar, toolbars, tabs, Folders entries and dialog buttons; a Language page switches the
  language at once. The main toolbar is now a row across the window (Prism's labels are longer).
- `engine::tools` and the Tools page (`ExternalToolsPage`, `JProfiler`/`JVisualVM` checks): text
  editor, profiler paths, world tools with a menu on the worlds page. D-043a.
- Evidence: unit tests, mock server for the index and `.qm`; manual run in a container: the
  language list from Prism's index, a switch to German from a local `de.po` ("Instanz
  hinzufügen…", "Einstellungen…", "Starten") and back on Cancel, the Tools page and its JProfiler
  check.
- Missing: launch with a profiler, Qt's own `qt_*.qm`, texts set from Rust, the setup wizard's
  language page, native names checked against Qt.

## M56 — Oracle scenarios for imports and shortcuts (2026-12-29)

- GUI oracle harness (`tests/parity/run-gui.sh`, TESTING.md §3.2): real Prism 12.0.0 on Xvfb with
  `--network none`, driven by xdotool; goldens in `tests/fixtures/prism-12-gui/`, compared in
  `crates/engine/tests/oracle_gui.rs`.
- `technic-import`: six synthetic Technic zips through `--import` (version.json Forge, Fabric,
  NeoForge, vanilla; modpack.jar with version.json; modpack.jar without, with Prism's error). Green
  after a fix: imports write `uuid` and `InstanceType=OneSix` (MinecraftInstance's constructor);
  new vanilla instances had the same gap and were fixed too.
- `shortcut`: Create Shortcut on the desktop (default name, invalid characters) and in the
  applications menu (`--server`, `--profile`): `.desktop` files and the `shortcuts` setting
  identical (normalisations D-044).
- `ftb-app-import`: two FTB App instances (modLoader / `.ftbapp/version.json`, logo icon, JVM args,
  play time). Green after a fix: imported instances get a `uuid`.
- Missing: ATLauncher (its HTTPS hosts are hard-coded; it would need a TLS mock like
  mock-mcauth); the Technic jar-mod and Solder paths.

## M57 — Product name: Bora (2026-12-29)

- D-012 accepted: the launcher is **Bora**, for the players of the PlayMC network. Window title,
  "About Bora", the About text (not Prism Launcher; Mojang's "not an official Minecraft product"
  notice), the data dir (`Bora`), the default user agent and launcher brand (`Bora/<version>`),
  the macOS `Bora Instances` shortcut folder.
- Binaries `bora` (GUI) and `bora-cli`; every crate, file, env var and script uses `bora` (`bora-*` crates, `bora_*` paths, `BORA_*` variables).
- Nothing from the working name (data dir, account list, keychain entries) is migrated: no release used it.

## M58 — First-run setup wizard (2026-12-29)

- `bora_engine::setup_wizard`: port of `Application::createSetupWizard` — Language when `Language` is
  empty; Java when there is no usable Java and no automatic download (new host name → `LastHostname`,
  or `JavaPath` does not resolve; never with `IgnoreJavaWizard`), else the automatic Java question when
  never asked; Paste while the old `PastebinURL` exists; Appearance when the theme or icon theme is
  unknown (defaults written first); Login when no account owns Minecraft and an MSA client ID is
  configured; in that order. What each page saves is `validatePage` of its Prism page, Java with
  `JavaWizardWidget::validate`/`updateThresholds`. The translations index now picks the system
  language when none is set (`indexReceived`). D-045.
- GUI: `ui/setup-wizard.slint` + `src/setup_wizard.rs` cover the main window at start until Finish,
  Escape or closing the window (the last two skip, as `reject`); `--import` and `--launch` wait for it.
  The Language and Appearance pages are the launcher's own widgets (`LanguageSelection`,
  `ThemeFields`), the login is the accounts dialog. Checked in Docker: every page, dark and bright,
  the saved settings, skipping, closing, and no wizard on the second start.
- Tests: `crates/engine/src/setup_wizard.rs` (11, including `the_oracle_settings_show_no_wizard`: the
  settings Prism 12.0.0 runs every oracle scenario with give no pages), `translations.rs`
  (`the_index_chooses_the_system_language_when_none_is_set`). IU: no oracle capture of the wizard.
- Gaps: no "Download Java" button; the Java check ignores the memory boxes; a successful login and a
  real Java check were not exercised in Docker (no keychain / JavaCheck.jar).

## M59 — Launch lifecycle (2026-12-29)

- `engine::lifecycle`: running instances with one kill switch each (Application::launch/kill,
  canLaunch), the crashed mark (LaunchTask::emitFailed), the status bar (getStatusbarDescription,
  updateStatusCenter, Time::prettifyDuration), EnsureAvailableMemory and the memory notice
  (HardwareInfo, updateThresholds), the profilers of the launch menu (populateLaunchMenu).
- The launch pipeline: EnsureAvailableMemory asks before the launch (LowMemWarning); the game waits
  for `launch` so a profiler (Generic, JProfiler, VisualVM) can attach, with Prism's "Waiting." box
  and errors; CloseAfterLaunch hides the window on "Setting user" and shows it at exit;
  QuitAfterGameStop quits after a good exit. `EventSink` asks questions and reports these events;
  the CLI answers Yes (D-046a).
- `engine::applog`: the launcher's log `logs/Bora-0.log`…`-4.log`, rotated at start (D-046).
- GUI: several instances at once, Launch/Kill follow the selection, "Kill Minecraft?", one console
  log per instance (D-046b), the launch's message boxes, the status bar's description and total
  playtime, the ▾ menu with the profilers, settings LowMemWarning/CloseAfterLaunch/QuitAfterGameStop
  and the memory notice; closing the window with games running quits when the last one ends.
- fakejava: FAKEJAVA_STDOUT / FAKEJAVA_SLEEP_MS imitate a running game; `abort` exits 1.
- Evidence: `crates/engine/tests/lifecycle.rs` (whole pipeline offline), unit tests, GUI check in
  Docker (two running, kill, status bar, close/quit after launch, questions). No oracle yet.
- Also fixed: sorting by last launch read `lastLaunchTime` as a 32-bit int (`toInt`), so real
  millisecond timestamps sorted as 0; now `toLongLong` as `BaseInstance::lastLaunch`.
- Gaps: "detach" (Prism 12 has none); macOS memory pressure; Windows skips the memory check (no
  /proc); a real JProfiler/VisualVM process not run; "Close Window" in the menu quits at once even
  with games running.

## M60 — Updater and single instance (2026-12-29)

- `bora-update` + `bora-updater` (UPD-01/03/04): Prism's prismupdater without Qt dialogs — GitHub-format
  release list (paginated, via bora-net), asset selection per platform/portable/AppImage/arch, version
  comparison (Prism's `Version`, leading `v` dropped), `--check-only` protocol (exit 100 + Name/Version/
  TimeStamp/notes), update lock + success/fail markers + update log, backup → unpack → hand-over to the
  unpacked updater → install → relaunch, plus rollback from the backup and in-place AppImage replacement.
  No built-in release source (D-047); minisign Ed25519 signatures with a build-time key, refused without
  one (D-047a).
- GUI (UPD-02): Help > Update... and the toolbar button, UpdateAvailableDialog (skip/remind/install),
  automatic checks (`bora_update.cfg`: auto_check, update_interval, last_check, [skip]), Settings >
  Updater…, the lock/failed/succeeded messages at start.
- `bora-peer` (PLAT-04): one launcher per data dir; a second start forwards activate/import/launch
  (Prism's LocalPeer framing and ApplicationMessage JSON) and exits; `-I/--import` and positional URLs.
- Docker GUI check: update dialog, forwarded --import/--launch, a full real-binary signed update.
- Missing: macOS (Sparkle), real Windows checks (named pipe, installer), packaging (PLAT-01..03:
  manifest.txt and asset names for real releases).
- Evidence: `crates/update` (22 unit tests, minisign's own test vectors; `tests/flow.rs` against a mock
  releases API), `apps/updater/tests/cli.rs`, `crates/peer` (real socket), `apps/gui/src/forward.rs`.
  UPD-04 stays IU: Prism has no signature check to compare with.
- Owner decisions before a real release: where releases are published (`BORA_UPDATE_URL`) and the
  minisign public key (`BORA_UPDATE_PUBKEY`); without them the updater stays off / refuses installs.

##

## M62 —
- Status IU, not IT: the API fixtures are hand-written from Prism's parsing code; only the murmur2
  vectors are Prism output (`tests/fixtures/prism-src/Murmur2`).

## M63 — Accounts (2026-12-30)
- Evidence: oracle scenarios `demo-mode` and `instance-account` (real Prism 12.0.0), the Prism-written
  `accounts.json` import test, mock-mcauth `auth_flow`, GUI check in Docker. AUTH-09/10 stay IU (real
  services need our own client ID, D-007).

## Next steps (in order)

1. Grow the GUI and evidence: an ATLauncher oracle with a TLS mock, oracle scenarios for
   EnsureAvailableMemory and CloseAfterLaunch, more `@tr` texts, Lock Toolbars and the rest of the
   menus.
2. Release infrastructure: the owner's minisign key, where releases are published
   (`BORA_UPDATE_URL`), code-signing certificates; CI that runs `packaging/release.sh` and
   `packaging/test.sh`; the bora-engine tests that fail under Wine (CRLF, paths, rename).
3. `meta`: index client + OneSix/Mojang version parsing using Prism's
   `tests/testdata/MetaComponentParse`, `Libraries`, `MojangVersionFormat` fixtures.
4. Accounts: import of Prism's offline accounts, skins.
