# Feature Parity Inventory

Reference implementation: **Prism Launcher 12.0.0** (tag `12.0.0`, commit `9e44e92`),
checked out read-only at `reference/PrismLauncher` (git-ignored).
All `src:` paths below are relative to `reference/PrismLauncher/launcher/`.

This file is the authoritative list of what "done" means. A row may only move to
**IT** when the test listed in its *Parity test* column exists and passes. A screen
existing in the UI never counts as evidence.

## Status legend

| Code | Meaning |
|---|---|
| **NI** | Not implemented |
| **P**  | Partially implemented |
| **IU** | Implemented, insufficiently tested |
| **IT** | Implemented and tested (parity test green) |

## Parity test kinds

| Kind | What it proves |
|---|---|
| `oracle` | Same input fed to real Prism 12.0.0 (headless, `oracle/`) and to us; outputs compared (files written, launch argv/env/stdin, exported archives). See `docs/TESTING.md`. |
| `fixture` | Real Prism/MultiMC data (or Prism's own `tests/testdata`) parsed/round-tripped; expected values come from Prism, never from our own output. |
| `contract` | Recorded HTTP exchanges with the real service (Modrinth, CurseForge, meta, MSA) replayed against our client. |
| `unit` | Pure logic test (only acceptable where no external behavior exists to compare with). |
| `e2e` | Full flow on a real machine: create instance → download → launch real Minecraft offline → game reaches main menu. |

`C!` in the *Compat* column marks items where on-disk compatibility with
Prism/MultiMC is at stake: breaking them corrupts or orphans user data.

---

## 1. Data directory, configuration and settings

| ID | Feature | Prism source | Compat | Parity test | Status |
|---|---|---|---|---|---|
| CFG-01 | Data dir resolution: portable mode (`portable.txt` next to binary), `--dir`, XDG/AppData/Application Support defaults, legacy MultiMC dir | `Application.cpp` | C! | oracle + unit | IU |
| CFG-02 | `prismlauncher.cfg` read/write in QSettings INI format, `ConfigVersion=1.3` | `settings/INIFile.cpp` | C! | oracle (byte + semantic) | IT |
| CFG-03 | Legacy MultiMC INI (no `ConfigVersion`): `#` comments, `\n \t \# \\` escapes, migration 1.1/1.2 → 1.3 (unquote, ByteArray→base64, `linkedInstances`/`Env` → JSON) | `settings/INIFile.cpp` | C! | fixture (`tests/INIFile_test.cpp` cases) | IT |
| CFG-04 | Setting synonyms (e.g. `MinecraftWinWidth`/`MCWindowWidth`): read first present, write primary, delete synonyms | `settings/INISettingsObject.cpp` | C! | fixture | IU |
| CFG-05 | Override settings (instance value used only while gate `Override*` is true) and passthrough settings | `settings/OverrideSetting.cpp`, `PassthroughSetting.cpp` | C! | unit + oracle | IT |
| CFG-06 | Full global settings catalog (~120 keys, defaults per platform) | `Application.cpp:640-915` | C! | fixture (catalog diff vs source) | P |
| CFG-07 | Value conversion semantics identical to `QVariant(QString)` → bool/int/double | Qt | C! | unit | IU |
| CFG-08 | QSettings string-list and `@ByteArray`/`@Invalid` encodings, `%XX`/`%UXXXX` key escaping, `[General]` section, `/`-grouped keys | Qt `qsettings.cpp` | C! | oracle | IT |
| CFG-09 | Atomic save (temp + rename) — Prism uses `QSaveFile` semantics via QSettings | `FileSystem.cpp` | C! | unit | IU |
| CFG-10 | Setup wizard on first run (language, Java, auto-Java, paste service, theme, login) | `ui/setupwizard/*`, `Application.cpp` (`createSetupWizard`) | | e2e (UI) | IU |

## 2. Instance management

| ID | Feature | Prism source | Compat | Parity test | Status |
|---|---|---|---|---|---|
| INST-01 | Discover instances in `InstanceDir` (+ `AdditionalInstanceDirs` JSON list), one folder per instance with `instance.cfg` | `InstanceList.cpp` | C! | fixture | IU |
| INST-02 | `instance.cfg` per-instance settings (name, iconKey, notes, times played, uuid, linkedInstances, shortcuts, ManagedPack*, Profiler, overrides…) | `BaseInstance.cpp:70-140`, `minecraft/MinecraftInstance.cpp:185-280` | C! | oracle | IT |
| INST-03 | Instance types: `OneSix` (current), legacy `Legacy`/`Nostalgia` migration behavior | `InstanceList.cpp` | C! | fixture | IU |
| INST-04 | Groups: `instgroups.json` v1 (`groups{name:{hidden,instances[]}}`, `ungrouped.hidden`), legacy location in instance dir | `InstanceList.cpp:750-900` | C! | oracle | IU |
| INST-05 | Create vanilla instance (name, group, icon, MC version, optional loader) | `minecraft/VanillaInstanceCreationTask.cpp`, `ui/pages/modplatform/CustomPage.cpp` | C! | oracle (resulting dir tree) | P |
| INST-06 | Instance template dir (`TemplateDir`) copied into new instances | `InstanceCreationTask.cpp` | | oracle | NI |
| INST-07 | Copy/clone instance (options: keep playtime, copy saves, game options, resource/shader packs, servers, mods; link vs copy; symlink/hardlink/reflink (`filelink` helper)) | `InstanceCopyTask.cpp`, `ui/dialogs/CopyInstanceDialog.cpp`, `filelink/` | C! | oracle | P |
| INST-08 | Rename (display name vs folder renaming modes `InstRenamingMode`) | `BaseInstance.cpp`, `InstanceDirUpdate.cpp` | C! | oracle | P |
| INST-09 | Delete to trash with undo (`actionUndoTrashInstance`), permanent delete fallback | `InstanceList.cpp`, `FileSystem.cpp` | C! | unit | P |
| INST-10 | Export instance as Prism zip (file tree selection, `.packignore`) | `ui/dialogs/ExportInstanceDialog.cpp`, `MMCZip.cpp` | C! | oracle (archive listing) | P |
| INST-11 | Import instance (zip/folder/URL): Prism/MultiMC `instance.cfg`, Modrinth `modrinth.index.json`, CurseForge `manifest.json`, Technic `bin/modpack.jar`/`bin/version.json`; nested root detection | `InstanceImportTask.cpp` | C! | fixture + oracle | P |
| INST-12 | Icons: built-in, custom icons in `IconsDir`, per-instance key, icon picker, import/remove, `icon.png` copy into game dir at launch | `icons/IconList.cpp` | C! | fixture | P |
| INST-13 | Notes | `ui/pages/instance/NotesPage.cpp` | C! | fixture | IT |
| INST-14 | Play-time tracking (`lastLaunchTime`, `totalTimePlayed`, `lastTimePlayed`, per-instance override, global display options) | `BaseInstance.cpp` | C! | unit | P |
| INST-15 | Instance game root `.minecraft` vs `minecraft` folder selection | `minecraft/MinecraftInstance.cpp gameRoot()` | C! | fixture | IT |
| INST-16 | Linked instances (`linkedInstances`) — deletion/rename safety | `BaseInstance.cpp` | C! | unit | P |
| INST-17 | Desktop/app-menu shortcuts (Linux `.desktop`, Windows `.lnk`, macOS `.app`), tracked in `shortcuts` setting | `minecraft/ShortcutUtils.cpp`, `ui/dialogs/CreateShortcutDialog.cpp` | C! | oracle (file contents) | IU |
| INST-18 | Sort (by name / last launched), instance search filter, instance view grid with group headers & collapse | `ui/instanceview/*` | | e2e (UI) | P |
| INST-19 | Edit-on-double-click, selected instance persistence | `Application.cpp` settings | | e2e (UI) | P |
| INST-20 | Instance window (paged dialog) with pages: Log, Version, Managed pack, Mods, Core mods, Nil mods, Resource packs, Global data packs, Texture packs, Shader packs, Notes, Worlds, Servers, Screenshots, Settings, Other logs | `InstancePageProvider.h` | | e2e (UI) | NI |
| INST-21 | Per-instance settings page: Java path/args override, memory, window, console, custom commands, env, native workarounds, performance, game time, legacy fixes, account override, join-on-launch, mod download loaders | `ui/widgets/MinecraftSettingsWidget.*`, `ui/pages/instance/InstanceSettingsPage.h` | C! | oracle | P |
| INST-22 | Instance "broken"/crashed/running status, statusbar description | `minecraft/MinecraftInstance.cpp` | | unit | IU |

## 3. Components / version management (`mmc-pack.json`)

| ID | Feature | Prism source | Compat | Parity test | Status |
|---|---|---|---|---|---|
| VER-01 | `mmc-pack.json` formatVersion 1: ordered components (`uid`, `version`, `important`, `dependencyOnly`, `disabled`, `cachedName`, `cachedVersion`, `cachedRequires`, `cachedConflicts`, `cachedVolatile`) | `minecraft/PackProfile.cpp` | C! | oracle (round-trip) | IT |
| VER-02 | Custom patches `patches/<uid>.json` (OneSix format), custom jar mods, override of meta components | `minecraft/PackProfile.cpp`, `OneSixVersionFormat.cpp` | C! | fixture | IT |
| VER-03 | Meta index client: `meta.prismlauncher.org/v1/` `index.json` → `<uid>/index.json` → `<uid>/<ver>.json`, sha256 verification, offline cache, `MetaURLOverride` | `meta/*` | C! | contract + fixture (`tests/testdata/MetaComponentParse`) | IU |
| VER-04 | OneSix version file parsing (`+libraries`, `-libraries`, `+tweakers`, `+traits`, `+jvmArgs`, `+agents`, `mainJar`, `mavenFiles`, `jarMods`, `requires`, `conflicts`, `runtimes`, `compatibleJavaMajors`, `compatibleJavaName`, rules, natives, `MMC-hint`, `MMC-absoluteUrl`…) | `minecraft/OneSixVersionFormat.cpp`, `MojangVersionFormat.cpp` | C! | fixture (`MojangVersionFormat_test`, `Library_test`) | IT |
| VER-05 | Dependency resolution & update of components (`ComponentUpdateTask`): requires/equals/suggests, conflicts, volatile deps, removal of orphan dependency-only components | `minecraft/ComponentUpdateTask.cpp` | C! | oracle (resolved `mmc-pack.json`) | IT |
| VER-06 | LaunchProfile assembly: apply components in order → main class, applet class, MC args, tweakers, libraries, natives, maven files, jar mods, traits, JVM args, agents, assets index, problems/severity | `minecraft/LaunchProfile.cpp`, `Component.cpp` | C! | oracle (launch argv) | IT |
| VER-07 | Library resolution: Gradle specifiers (`GradleSpecifier`), rules (OS name/arch/version), natives classifiers incl. `${arch}`, local libraries in instance `libraries/`, `hint=local`, `hint=always-stale` | `minecraft/Library.cpp`, `Rule.cpp`, `GradleSpecifier.h` | C! | fixture (`GradleSpecifier_test`, `Library_test`) | IU |
| VER-08 | Version list UI: filter by type (release/snapshot/old_alpha/old_beta/experiments), "latest", recommended | `ui/pages/instance/VersionPage.cpp`, `ui/dialogs/VersionSelectDialog.cpp` | | e2e (UI) | P |
| VER-09 | Version page operations: change version, add component, install loader, add to Minecraft.jar, replace Minecraft.jar, add agents, add empty, customize/revert, edit patch, move up/down, remove, reload, download all | `ui/pages/instance/VersionPage.cpp` | C! | oracle | IU |
| VER-10 | "UseLatestMinecraftVersion" auto-update per type | `MinecraftInstance.cpp` | C! | unit | NI |
| VER-11 | Asset index & objects download, legacy `virtual`/`resources` reconstruction (pre-1.6, 1.7.2) | `minecraft/AssetsUtils.cpp`, `minecraft/launch/ReconstructAssets.cpp` | C! | e2e | P |
| VER-12 | Library download into shared `libraries/` cache, checksum (sha1) verification, `EnsureOfflineLibraries` offline check | `minecraft/update/LibrariesTask.cpp` | C! | e2e + unit | IT |
| VER-13 | Legacy FML libs (≤1.5.2) from `files.prismlauncher.org/fmllibs/` | `minecraft/update/LegacyFMLLibrariesTask.cpp` | C! | e2e | IT |
| VER-14 | Jar modding (`ModMinecraftJar`): build `minecraft.jar` from jar mods | `minecraft/launch/ModMinecraftJar.cpp` | C! | oracle (jar listing) | IT |
| VER-15 | Native extraction to `natives/` with exclude rules; LWJGL `${arch}` handling | `minecraft/launch/ExtractNatives.cpp` | C! | oracle | IU |

## 4. Mod loaders

Loaders are meta components; installation = adding the component (resolved through
meta) except where noted.

| ID | Feature | Meta uid | Parity test | Status |
|---|---|---|---|---|
| LDR-01 | Forge (modern, installer-processed in meta) | `net.minecraftforge` | e2e + oracle argv | IT |
| LDR-02 | Legacy Forge (≤1.5.2 jar mods + FML libs) | `net.minecraftforge` | e2e | IT |
| LDR-03 | NeoForge | `net.neoforged` | e2e + oracle argv | IT |
| LDR-04 | Fabric (+ intermediary `net.fabricmc.intermediary`) | `net.fabricmc.fabric-loader` | e2e + oracle argv | IT |
| LDR-05 | Quilt (+ hashed/intermediary) | `org.quiltmc.quilt-loader` | e2e + oracle argv | IT |
| LDR-06 | LiteLoader | `com.mumfrey.liteloader` | oracle argv | P |
| LDR-07 | "Install loader" dialog: list compatible loader versions for current MC, recommended marking | `ui/dialogs/InstallLoaderDialog.cpp` | e2e (UI) | P |
| LDR-08 | Loader detection for mod platform queries (`ModPlatform::ModLoaderType`), override per instance (`ModDownloadLoaders`) | `modplatform/ModIndex.cpp` | unit | P |

## 5. Local resources (mods, packs, worlds)

| ID | Feature | Prism source | Compat | Parity test | Status |
|---|---|---|---|---|---|
| RES-01 | Mod folder model: list, enable/disable via `.disabled` suffix, delete, rename, open folder, drag&drop install, view on platform | `minecraft/mod/ModFolderModel.cpp`, `ResourceFolderModel.cpp` | C! | fixture (`ResourceFolderModel_test`) | P |
| RES-02 | Mod metadata parsing: `fabric.mod.json`, `quilt.mod.json`, `mods.toml` / `neoforge.mods.toml`, `mcmod.info`, `META-INF/MANIFEST.MF`, litemod `litemod.json`, nil mods, jar-in-jar, folder mods | `minecraft/mod/tasks/LocalModParseTask.cpp` | | fixture (`tests/testdata`) | P |
| RES-03 | Packwiz-style metadata `mods/.index/<slug>.pw.toml` (Prism's mod index, `ModMetadataDisabled`) | `modplatform/packwiz/Packwiz.cpp` | C! | fixture (`Packwiz_test`) | P |
| RES-04 | Core mods (`coremods/`), nil mods (`nilmods/`), loader mods list | `MinecraftInstance.cpp` | C! | fixture | IT |
| RES-05 | Resource packs: `pack.mcmeta` (pack_format, description incl. JSON text components), `pack.png`, folder/zip | `minecraft/mod/ResourcePack.cpp` | | fixture (`ResourcePackParse_test`) | IT |
| RES-06 | Texture packs (pre-1.6): `pack.txt`, `pack.png` | `minecraft/mod/TexturePack.cpp` | | fixture (`TexturePackParse_test`) | IU |
| RES-07 | Shader packs (zip/folder with `shaders/`) | `minecraft/mod/ShaderPack.cpp` | | fixture (`ShaderPackParse_test`) | P |
| RES-08 | Data packs (per world and global `GlobalDataPacksPath`) | `minecraft/mod/DataPack.cpp`, `ui/pages/instance/DataPackPage.cpp` | C! | fixture (`DataPackParse_test`) | P |
| RES-09 | Worlds: list (`level.dat` NBT: name, seed, game type, last played, size, icon), copy/rename/delete/backup, copy seed, MCEdit/world tools (`WorldTools`), install/import world zip | `minecraft/World.cpp`, `WorldList.cpp`, `WorldTasks.cpp` | C! | fixture (`WorldSaveParse_test`) | P |
| RES-10 | Servers list `servers.dat` (NBT) edit/add/remove/reorder, server ping (SLP) & DNS SRV resolution | `ui/pages/instance/ServersPage.cpp`, `McClient.cpp`, `McResolver.cpp` | C! | fixture + unit | IU |
| RES-11 | Screenshots: thumbnail grid, rename, delete, open folder, upload (Imgur — needs client ID) | `ui/pages/instance/ScreenshotsPage.cpp` | | e2e (UI) | P |
| RES-12 | Resource updates: check updates for mods/packs with metadata (Modrinth/CurseForge), `ModUpdateReleaseTypes` filter, changelogs, select updates | `modplatform/*CheckUpdate.cpp`, `ui/dialogs/ResourceUpdateDialog.cpp` | C! | contract | P |
| RES-13 | Ensure metadata: compute hashes (sha1/sha512/murmur2-CF fingerprint) and look up existing files on platforms | `modplatform/EnsureMetadataTask.cpp`, `modplatform/helpers/HashUtils.cpp` | C! | contract + unit (murmur2 vectors) | P |
| RES-14 | Mod dependencies resolution on download (`ModDependenciesDisabled`) | `minecraft/mod/tasks/GetModDependenciesTask.cpp` | | contract | IU |
| RES-15 | Export mod list (HTML/Markdown/plaintext/JSON/CSV/custom template) | `modplatform/helpers/ExportToModList.cpp` | | oracle | NI |
| RES-16 | Downloads-folder watcher (`DownloadsDir`, recursive, move vs copy) for blocked mods | `ui/dialogs/BlockedModsDialog.cpp` | | unit | NI |
| RES-17 | Central mods folder (`CentralModsDir`) | `Application.cpp` | C! | fixture | NI |
| RES-18 | Show incompatible mods (`ShowModIncompat`), side/loader/version filtering | `modplatform/*` | | contract | NI |
| RES-19 | Clear metadata action | `ui/MainWindow.cpp actionClearMetadata` | C! | unit | NI |

## 6. Mod platforms (download dialogs)

| ID | Feature | Prism source | Parity test | Status |
|---|---|---|---|---|
| PLT-01 | Modrinth API v2: search (facets, sort, loaders, versions, categories), project/versions, hashes lookup, dependencies, rate-limit headers, optional token `ModrinthToken` | `modplatform/modrinth/ModrinthAPI.cpp` | contract | P |
| PLT-02 | CurseForge API v1: search, files, fingerprints, game versions/categories; API key **must be supplied by user/build config, never Prism's** (`FlameKeyOverride`) | `modplatform/flame/FlameAPI.cpp` | contract | IU |
| PLT-03 | CurseForge blocked-mod handling (third-party download disabled → manual download dialog, `FallbackMRBlockedMods` Modrinth fallback by hash) | `ui/dialogs/BlockedModsDialog.cpp` | contract | IU |
| PLT-04 | Resource download dialog for mods, resource packs, texture packs, shader packs, data packs (multi-select queue, version choice, dependency prompt) | `ui/dialogs/ResourceDownloadDialog.cpp`, `ui/pages/modplatform/*` | e2e (UI) | P |
| PLT-05 | Untrusted/unknown-host download warning | `ui/dialogs/UntrustedModsDialog.cpp` | unit | NI |
| PLT-06 | Provider choice dialog when a mod exists on both platforms | `ui/dialogs/ChooseProviderDialog.cpp` | e2e (UI) | NI |

## 7. Modpacks

| ID | Feature | Prism source | Compat | Parity test | Status |
|---|---|---|---|---|---|
| PACK-01 | Modrinth `.mrpack` install (`modrinth.index.json`, `files[]` with hashes/env, `dependencies` → components, `overrides`/`client-overrides`) | `modplatform/modrinth/ModrinthInstanceCreationTask.cpp` | C! | oracle (resulting instance) | P |
| PACK-02 | Modrinth modpack browser (search, versions, changelog) | `ui/pages/modplatform/modrinth/*` | | contract | P |
| PACK-03 | Modrinth modpack update (managed pack; keep user files; `SkipModpackUpdatePrompt`) | `ui/pages/instance/ManagedPackPage.cpp` | C! | oracle | P |
| PACK-04 | Modrinth export (`.mrpack`, optional files, summary/author/version, `ExportOptionalFiles`) | `modplatform/modrinth/ModrinthPackExportTask.cpp` | C! | oracle (archive + index JSON) | IU |
| PACK-05 | CurseForge zip install (`manifest.json`, file resolving via API, overrides, loader mapping, optional mods dialog) | `modplatform/flame/FlameInstanceCreationTask.cpp`, `FileResolvingTask.cpp` | C! | oracle | IU |
| PACK-06 | CurseForge browser & update | `ui/pages/modplatform/flame/*` | C! | contract | IU |
| PACK-07 | CurseForge export (`manifest.json`, `modlist.html`, `ExportRecommendedRAM`) | `modplatform/flame/FlamePackExportTask.cpp` | C! | oracle | IU |
| PACK-08 | Technic: platform API browse, Solder packs, single-zip packs, `bin/modpack.jar` → Forge processing | `modplatform/technic/*` | C! | contract + fixture | IU |
| PACK-09 | ATLauncher: pack index, manifest install (mods, loaders, configs, optional mods, share codes, `ATLShareCode`) | `modplatform/atlauncher/*` | C! | contract | IU |
| PACK-10 | FTB (modern API) packs | `modplatform/ftb/*` (+ `ui/pages/modplatform/ftb`) | | contract | P |
| PACK-11 | Legacy FTB (public & private pack codes) | `modplatform/legacy_ftb/*` | | contract | P |
| PACK-12 | Import from FTB App installs (`FTBAppInstancesPath`) | `modplatform/import_ftb/*` | C! | fixture | IT |
| PACK-13 | Import page: local file/folder/URL, drag&drop, `--import` CLI, `prismlauncher://` URL handler (`curseforge://` install links) | `ui/pages/modplatform/ImportPage.cpp`, `Application.cpp` | C! | oracle | P |
| PACK-14 | Managed pack metadata in `instance.cfg` (`ManagedPack*`) and the "Modpack" instance page | `BaseInstance.cpp`, `ManagedPackPage.cpp` | C! | oracle | P |
| PACK-15 | Safe archive extraction (zip-slip, symlinks, absolute paths, size bombs) | `MMCZip.cpp`, `archive/*` | | unit (malicious corpus) | P |

## 8. Accounts & authentication

| ID | Feature | Prism source | Compat | Parity test | Status |
|---|---|---|---|---|---|
| AUTH-01 | Microsoft OAuth (auth-code with local redirect / browser) | `minecraft/auth/steps/MSAStep.cpp` | | contract (mock IdP) | NI |
| AUTH-02 | Device-code flow | `minecraft/auth/steps/MSADeviceCodeStep.cpp` | | contract | IU |
| AUTH-03 | Xbox Live user token → XSTS (Minecraft relying party) | `XboxUserStep.cpp`, `XboxAuthorizationStep.cpp` | | contract | IT |
| AUTH-04 | Minecraft Services login (`login_with_xbox`), entitlements, profile, skins/capes | `LauncherLoginStep.cpp`, `EntitlementsStep.cpp`, `MinecraftProfileStep.cpp`, `GetSkinStep.cpp` | | contract | IU |
| AUTH-05 | Token refresh & expiry handling, account states (online/offline/expired/gone/errored) | `AuthFlow.cpp`, `MinecraftAccount.cpp` | | unit | IU |
| AUTH-06 | `accounts.json` formatVersion 3 read (MSA + Offline; `msa`, `utoken`, `xrp-mc`, `ygg`, `profile`, `entitlement`, `active`) — **import only**; secrets moved to OS keychain | `minecraft/auth/AccountData.cpp`, `AccountList.cpp` | C! | fixture | IT |
| AUTH-07 | Offline accounts (`ChooseOfflineNameDialog`, `LastOfflinePlayerName`, offline UUID = `OfflinePlayer:<name>` MD5 v3) | `minecraft/auth/AccountData.cpp` | C! | unit vs Prism value | IT |
| AUTH-08 | Multiple accounts, default account, per-instance account (`UseAccountForInstance`, `InstanceAccountId`), profile select dialog on launch | `ui/dialogs/ProfileSelectDialog.cpp` | C! | oracle | IT |
| AUTH-09 | Profile setup (create Minecraft name) | `ui/dialogs/ProfileSetupDialog.cpp` | | contract | IU |
| AUTH-10 | Skin manager (upload, cape select, local skins dir `SkinsDir`, preview) | `minecraft/skins/*`, `ui/dialogs/skins/*` | | contract | IU |
| AUTH-11 | Demo mode for accounts without ownership | `AuthSession`, `LaunchController.cpp` | | oracle argv (`--demo`) | IT |
| AUTH-12 | MSA client ID: **own registered ID via build config or `MSAClientIDOverride`**; Prism's ID is never reused | `CMakeLists.txt:274` | | unit | IU |
| AUTH-13 | Secret censoring in logs (tokens, UUID, name) | `launch/LaunchTask.cpp censorPrivateInfo` | | unit | IU |

## 9. Java management

| ID | Feature | Prism source | Compat | Parity test | Status |
|---|---|---|---|---|---|
| JAVA-01 | Discovery: Linux (`/usr/lib/jvm`, `/usr/lib64/jvm`, `/usr/java`, `/opt/*`, sdkman, flatpak, gradle jdks, Gentoo), Windows registry keys (JavaSoft, Adoptium, Semeru, Microsoft, Zulu, Liberica…), macOS JVM dirs, `PATH`, managed `JavaDir`, `PinnedJavaPaths` | `java/JavaUtils.cpp` | | unit per platform (mock FS/registry) | P |
| JAVA-02 | Java checker: version, arch, vendor, real arch (Prism uses `JavaCheck.jar`; we parse `-XshowSettings:properties -version`) with cache keyed by `JavaSignature` (path+mtime) | `java/JavaChecker.cpp`, `libraries/javacheck` | C! | oracle (same values) | IU |
| JAVA-03 | `JavaVersion` parsing/comparison (1.8.0_xx, 17.0.2+8, ea builds) | `java/JavaVersion.cpp` | | fixture (`JavaVersion_test`) | IU |
| JAVA-04 | Compatibility check vs component `compatibleJavaMajors`, `IgnoreJavaCompatibility`, VerifyJavaInstall/CheckJava steps | `launch/steps/CheckJava.cpp`, `minecraft/launch/VerifyJavaInstall.cpp` | | oracle | P |
| JAVA-05 | Managed Java download: meta `net.minecraft.java`, `net.adoptium.java`, `com.azul.java` (archive + Mojang manifest kinds), symlink tasks | `java/download/*`, `ui/java/InstallJavaDialog.cpp` | C! | contract + e2e | P |
| JAVA-06 | Automatic Java switch & auto-download (`AutomaticJavaSwitch`, `AutomaticJavaDownload`, per-instance `AutomaticJava`) | `minecraft/launch/AutoInstallJava.cpp` | | oracle | P |
| JAVA-07 | Memory settings, low-memory warning, `EnsureAvailableMemory` | `minecraft/launch/EnsureAvailableMemory.cpp`, `SysInfo` | | unit | IU |

## 10. Downloads & networking

| ID | Feature | Prism source | Parity test | Status |
|---|---|---|---|---|
| NET-01 | NetJob: concurrent downloads (`NumberOfConcurrentDownloads`), concurrent tasks (`NumberOfConcurrentTasks`) | `net/NetJob.cpp`, `tasks/ConcurrentTask.cpp` | unit (mock server) | IU |
| NET-02 | Retries (`NetworkRetryLimit`), timeout (`RequestTimeout`), cancellation, aggregated progress | `net/NetRequest.cpp` | unit | IU |
| NET-03 | Checksum validators (md5/sha1/sha256/sha512) | `net/ChecksumValidator.h` | unit | IT |
| NET-04 | HTTP meta cache (`metacache/` + `metacache` index JSON with etag/last-modified/md5, stale handling) — shared with Prism data dir | `net/HttpMetaCache.cpp` | fixture + oracle | IT |
| NET-05 | Proxy: None/Default(system)/SOCKS5/HTTP with auth | `ui/pages/global/ProxyPage.cpp`, `Application::updateProxySettings` | unit | P |
| NET-06 | User-Agent (`UserAgentOverride`), per-API headers | `net/ApiHeaderProxy.h` | unit | IU |
| NET-07 | Resource/meta URL overrides (`MetaURLOverride`, `ResourceURLOverride`, `LegacyFMLLibsURLOverride`) | `Application.cpp:870-890` | unit | IU |
| NET-08 | Network failure dialog with per-file errors | `ui/dialogs/NetworkJobFailedDialog.cpp` | e2e (UI) | NI |
| NET-09 | Resumable downloads (Range) where server supports it — **beyond Prism parity, required by GOAL** | — | unit | IU |
| NET-10 | Paste upload of logs: mclo.gs (default), 0x0, paste.gg, hastebin, custom base (`PastebinType`, `PastebinURL`) | `net/PasteUpload.cpp` | contract | IU |

## 11. Launch pipeline

Order reproduced from `MinecraftInstance::createLaunchTask` (`minecraft/MinecraftInstance.cpp:1145`).

| ID | Step / feature | Prism source | Parity test | Status |
|---|---|---|---|---|
| LAUNCH-01 | Print header, create game folders (`server-resource-packs`, MCL-3732) | `CreateGameFolders.cpp` | oracle (console log) | IU |
| LAUNCH-02 | Join-on-launch (server address / world), `MinecraftTarget::parse`, SRV lookup when port 25565 | `LookupServerAddress.cpp`, `MinecraftTarget.cpp` | oracle | P |
| LAUNCH-03 | Pre-load / pre-launch / post-exit commands with variable substitution (`$INST_NAME`, `$INST_ID`, `$INST_DIR`, `$INST_MC_DIR`, `$INST_JAVA`, `$INST_JAVA_ARGS`) | `launch/steps/LaunchCommand.cpp` | oracle (env dumps) + unit | IT |
| LAUNCH-04 | Load & check meta (online/offline mode) | `MinecraftLoadAndCheck.cpp` | oracle | NI |
| LAUNCH-05 | AutoInstallJava, CheckJava, VerifyJavaInstall | see JAVA-* | oracle | P |
| LAUNCH-06 | ClaimAccount, update tasks (folders, libraries, legacy FML, assets) / EnsureOfflineLibraries | `minecraft/update/*` | oracle | IU |
| LAUNCH-07 | ModMinecraftJar (IT, see VER-14), ScanModFolders, EnsureAvailableMemory, PrintInstanceInfo | `minecraft/launch/*` | oracle (log text) | P |
| LAUNCH-08 | ExtractNatives, ReconstructAssets | `minecraft/launch/*` | oracle (tree) | IU |
| LAUNCH-09 | JVM args: `-Duser.language=en`, custom args first, macOS dock/`-XstartOnFirstThread`, Windows heapdump hack, `-DLWJGL_DISABLE_XRANDR`, `-Xms/-Xmx` (swapped if min>max), `-XX:PermSize` when the Java version requires PermGen (12.0.0 only; removed on Prism main), `--add-opens` for online fixes, native lib overrides (`-Dorg.lwjgl.*.libname`), `-Djava.library.path`, classpath (+NewLaunch jars), entry point `org.prismlauncher.EntryPoint` | `MinecraftInstance::javaArguments`, `LauncherPartLaunch.cpp` | **oracle (exact argv)** | IT |
| LAUNCH-10 | Launch script on stdin (`mainClass`, `appletClass`, `serverAddress`, `worldName`, `param …`, `windowTitle`, `windowParams`, `launcherBrand`, `instanceName`, `userName`, `sessionId`, `traits`, `onlineFixes`, `launcher standard|legacy`) | `MinecraftInstance::createLaunchScript` | **oracle (exact stdin)** | IT |
| LAUNCH-11 | MC argument token substitution (`${auth_*}`, `${game_directory}`, `${assets_root}`, `${assets_index_name}`, `${game_assets}`, `${version_name}`, `${version_type}`, `${user_properties}`, `${user_type}`, `${library_directory}`, `${classpath_separator}`), `--tweakClass`, quick-play flags | `MinecraftInstance::processMinecraftArgs` | oracle | IT |
| LAUNCH-12 | Environment: clean env (strip `JAVA_ARGS`, `CLASSPATH`, `JAVA_HOME`…), instance vars, `Env` JSON, MangoHud `LD_PRELOAD`, discrete GPU (switcheroo/DRI_PRIME/NV), Zink, Steam DYLD on macOS | `MinecraftInstance::createLaunchEnvironment`, `java/JavaUtils.cpp CleanEnviroment` | **oracle (exact env)** | IT |
| LAUNCH-13 | Wrapper command (resolved via PATH), Feral GameMode request | `LauncherPartLaunch.cpp` | oracle | IU |
| LAUNCH-14 | In-JVM launcher part (standard / legacy applet frame / online fixes, skin fix) | `libraries/launcher` (Java) | e2e (legacy 1.2.5, alpha) | P |
| LAUNCH-15 | Multiple concurrent running instances, kill instance, detach | `launch/LaunchTask.cpp`, `LaunchController.cpp` | e2e | IU |
| LAUNCH-16 | CLI: `-d/--dir`, `-l/--launch`, `-s/--server`, `-w/--world`, `-a/--profile`, `-o/--offline`, `--alive`, `--show-window`, `-I/--import`, `--show`; single-instance IPC forwarding (LocalPeer) | `Application.cpp:300-380`, `libraries/LocalPeer` | oracle | P |
| LAUNCH-17 | Close launcher after launch / quit after game stop | `launch/steps/QuitAfterGameStop.cpp` | e2e | IU |
| LAUNCH-18 | Profilers (JProfiler, JVisualVM) external tools | `tools/*`, `ui/pages/global/ExternalToolsPage.cpp` | unit | IU |
| LAUNCH-19 | Launch offline / launch demo / launch with specific account menus | `LaunchController.cpp`, `ui/MainWindow.cpp` | oracle | IU |

## 12. Console & logs

| ID | Feature | Prism source | Parity test | Status |
|---|---|---|---|---|
| LOG-01 | Live console with level colouring (Launcher/Message/Debug/Info/Warning/Error/Fatal/StdOut/StdErr), log4j XML event parsing | `launch/LaunchTask.cpp`, `logs/LogParser.cpp` | fixture (`XmlLogs_test`, `tests/testdata/TestLogs`) | IT |
| LOG-02 | Level guessing from plain text lines | `MessageLevel.cpp`, `logs/LogParser.cpp::guessLevel` | fixture | IT |
| LOG-03 | Find next/previous, wrap, colours, keep updating/autoscroll, copy, clear, upload (paste) — Prism 12.0.0 has no "save" | `ui/pages/instance/LogPage.cpp` | e2e (UI) | IU |
| LOG-04 | Max lines + overflow stop (`ConsoleMaxLines`, `ConsoleOverflowStop`), font settings | `Application.cpp` | unit | IU |
| LOG-05 | Show console on launch / on error, auto-close | settings `ShowConsole*`, `AutoCloseConsole` | e2e | IU |
| LOG-06 | Crash detection (exit code, crash-report scan), instance marked crashed | `launch/LaunchTask.cpp` | e2e | P |
| LOG-07 | Other logs page: browse `logs/`, `crash-reports/`, gzipped logs, delete, upload | `ui/pages/instance/OtherLogsPage.cpp` | fixture (`GZip_test`) | IU |
| LOG-08 | Launcher's own logs (`logs/PrismLauncher-*.log` rotation) | `Application.cpp` | unit | IU |

## 13. Global settings UI pages

| ID | Page | Prism source | Status |
|---|---|---|---|
| UI-SET-01 | Launcher (update checks, folders, mods, downloads, console, game time, user interface, renaming) | `ui/pages/global/LauncherPage.*` | P |
| UI-SET-02 | Language (translations from `i18n.prismlauncher.org`, `UseSystemLocale`) | `ui/pages/global/LanguagePage.*`, `translations/*` | P |
| UI-SET-03 | Appearance (theme, icon theme, cat pack + opacity/fit, preview) | `ui/pages/global/AppearancePage.h`, `ui/themes/*` | P |
| UI-SET-04 | Minecraft (window size/maximized, game time, console, native workarounds, performance, legacy fixes, commands, env vars) | `ui/pages/global/MinecraftPage.h` | P |
| UI-SET-05 | Java (path, auto detect, test, memory, args, managed Javas, auto switch/download) | `ui/pages/global/JavaPage.*` | P |
| UI-SET-06 | Accounts | `ui/pages/global/AccountListPage.*` | P |
| UI-SET-07 | APIs (paste service, meta URL, resource URL, MSA client ID, CF key, Modrinth token, Technic client ID, user agent) | `ui/pages/global/APIPage.*` | P |
| UI-SET-08 | External tools (JProfiler, JVisualVM, MCEdit, JSON editor) | `ui/pages/global/ExternalToolsPage.*` | P |
| UI-SET-09 | Proxy | `ui/pages/global/ProxyPage.*` | P |

## 14. Main window & misc UX

| ID | Feature | Prism source | Status |
|---|---|---|---|
| UI-MAIN-01 | Toolbar/menu bar mode (`MenuBarInsteadOfToolBar`), lockable toolbars, status bar toggle | `ui/MainWindow.cpp` | P |
| UI-MAIN-02 | Instance toolbar actions: launch (+offline/demo/account), kill, edit, change group, folder, export (zip/mrpack/CF), copy, delete, shortcut, rename, change icon | `ui/MainWindow.cpp` | P |
| UI-MAIN-03 | Folders menu: instances, central mods, launcher root, icons, logs, java, skins, catpacks, icon/widget themes, template | `ui/MainWindow.cpp` | IU |
| UI-MAIN-04 | Help menu: report bug, Discord/Matrix/Reddit, wiki, about (credits, license), news (RSS), check for update | `ui/dialogs/AboutDialog.*`, `news/*` | P |
| UI-MAIN-05 | Account selector in toolbar, add/manage accounts, default account | `ui/MainWindow.cpp` | P |
| UI-MAIN-06 | Cat (background image) with packs `CatPacks`, seasonal | `ui/themes/CatPack.cpp` | IU |
| UI-MAIN-07 | Themes: system, Fusion light/dark, custom `themes/` (QSS + colors JSON), icon themes (`iconthemes/`) | `ui/themes/*` | P |
| UI-MAIN-08 | Drag & drop of zips/URLs onto main window → import | `ui/MainWindow.cpp` | P |
| UI-MAIN-09 | Translations (Qt `.qm` from i18n server) → equivalent catalog | `translations/TranslationsModel.cpp` | P |
| UI-MAIN-10 | Keyboard navigation/shortcuts (Ctrl+N new, F2 rename, Del delete, Enter launch, Ctrl+Q…) | `ui/MainWindow.ui` | P |
| UI-MAIN-11 | "Add to PATH" (macOS) | `actionAddToPATH` | NI |

## 15. Updates

| ID | Feature | Prism source | Status |
|---|---|---|---|
| UPD-01 | Update check via GitHub releases API (Windows/Linux portable/AppImage), Sparkle appcast on macOS | `updater/prismupdater/*`, `updater/MacSparkleUpdater.mm` | P |
| UPD-02 | Update available dialog (skip version, remind later), auto check setting | `ui/dialogs/UpdateAvailableDialog.*` | IU |
| UPD-03 | Separate updater executable: download, verify, swap files, backup & rollback | `updater/prismupdater/PrismUpdater.cpp` | IU |
| UPD-04 | Signature verification of update artifacts (GOAL §7, stronger than Prism) | — | IU |

## 16. Migration & compatibility

| ID | Feature | Compat | Parity test | Status |
|---|---|---|---|---|
| MIG-01 | Detect existing Prism (and MultiMC, PolyMC) data dirs on all platforms incl. portable & Flatpak (`~/.var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher`) | C! | unit | IU |
| MIG-02 | Open in place (shared data dir) **or** migrate to own dir; both read-only until confirmed | C! | fixture | IU |
| MIG-03 | Migration preview (instances, settings, accounts, javas, sizes) | C! | fixture | IU |
| MIG-04 | Backup before any write to a foreign data dir (timestamped zip/copy of cfg + json files) | C! | unit | IU |
| MIG-05 | Round-trip guarantee: every file we write must be loadable by Prism 12.0.0 with identical semantics | C! | **oracle (Prism reads our output)** | NI |
| MIG-06 | Unknown keys/files preserved untouched (forward compat) | C! | fixture | P |

## 17. Platform integration & packaging

| ID | Feature | Status |
|---|---|---|
| PLAT-01 | Linux: AppImage, portable tar, Flatpak manifest, `.desktop` + MIME (`application/x-modrinth-modpack+zip`) + URL scheme handlers | IU |
| PLAT-02 | Windows: installer + portable, `.lnk` shortcuts, URL protocol registration, file associations | IU |
| PLAT-03 | macOS: `.app` bundle, notarization-ready, `Info.plist` URL schemes, sandbox bookmarks (`*DirBookmark` settings) | P |
| PLAT-04 | Single-instance enforcement & argument forwarding | IU |

---

## Counts

Generated with `python3 scripts/parity_status.py --markdown` (do not edit by hand):

<!-- parity-status:start -->
| Area | Rows | IT | IU | P | NI |
|---|---|---|---|---|---|
| 1. Data directory, configuration and settings | 10 | 4 | 5 | 1 | 0 |
| 2. Instance management | 22 | 3 | 5 | 12 | 2 |
| 3. Components / version management (`mmc-pack.json`) | 15 | 8 | 4 | 2 | 1 |
| 4. Mod loaders | 8 | 5 | 0 | 3 | 0 |
| 5. Local resources (mods, packs, worlds) | 19 | 2 | 3 | 9 | 5 |
| 6. Mod platforms (download dialogs) | 6 | 0 | 2 | 2 | 2 |
| 7. Modpacks | 15 | 1 | 6 | 8 | 0 |
| 8. Accounts & authentication | 13 | 5 | 7 | 0 | 1 |
| 9. Java management | 7 | 0 | 3 | 4 | 0 |
| 10. Downloads & networking | 10 | 2 | 6 | 1 | 1 |
| 11. Launch pipeline | 19 | 5 | 8 | 5 | 1 |
| 12. Console & logs | 8 | 2 | 5 | 1 | 0 |
| 13. Global settings UI pages | 9 | 0 | 0 | 9 | 0 |
| 14. Main window & misc UX | 11 | 0 | 2 | 8 | 1 |
| 15. Updates | 4 | 0 | 3 | 1 | 0 |
| 16. Migration & compatibility | 6 | 0 | 4 | 1 | 1 |
| 17. Platform integration & packaging | 4 | 0 | 3 | 1 | 0 |
| **Total** | 186 | 37 | 66 | 68 | 15 |
<!-- parity-status:end -->

Gaps found while reading Prism source that are **not** in GOAL.md but are in Prism
(and therefore in scope): FTB/legacy FTB/FTB-App import, worlds & servers pages,
skins manager, cat packs, paste upload, news, profilers, MCEdit/world tools,
shortcuts, JSON editor, launch-with-world/server, quick play, global data packs,
nil mods, Zink/MangoHud/GameMode/discrete GPU, native lib overrides, `--alive`.
