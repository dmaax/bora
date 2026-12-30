# Decisions

Format: ID · date · status (Proposed / Accepted / Superseded) · decision · why ·
consequences. "Needs owner" marks decisions the project owner must confirm.

---

## D-001 · 2026-12-01 · Accepted — Reference version is Prism Launcher 12.0.0

Source pinned at tag `12.0.0` (`9e44e92`) in `reference/PrismLauncher`. The oracle binary
used by parity tests must be the same release. Upgrading the reference is an explicit
decision with its own parity-test rerun.
Evidence this matters: `PermGen` (global setting, instance override, `-XX:PermSize`)
exists in 12.0.0 but was already removed on Prism's `main` branch; the catalog
parity test caught it.

## D-002 · 2026-12-01 · Accepted — Reuse Prism/MultiMC formats; no new instance format

Compatibility outranks architectural taste (user instruction). All on-disk formats are
Prism's (`DATA_MODEL.md`). Extra state we need goes into separate files Prism ignores.

## D-003 · 2026-12-01 · Accepted — Feature parity is proven by automated oracle tests

A feature is "implemented and tested" only when a parity test compares us against real
Prism 12.0.0 behavior or Prism-derived fixtures (`TESTING.md`). UI presence is not
evidence (user instruction).

## D-004 · 2026-12-02 · Accepted (spike S-UI-1) — UI toolkit: Slint primary, egui fallback

Tauri is not assumed (user instruction). See `ARCHITECTURE.md` §4. Iced excluded on
accessibility; Tauri excluded on webview footprint and WebKitGTK risk on Linux.

**Spike S-UI-1 ran 2026-12-02** (`docs/S-UI-1.md`, thresholds pre-written):
both Slint 1.19.1 and egui 0.38 pass every gating metric (cold start 11 ms / 1 ms,
idle RSS 180 / 153 MB, 100k-line console stream sustained with p95 loop cadence
1.0 / 5.4 ms, search 8.3 / 4.6 ms; binaries 25.6 / 23 MB). Decision on the
qualitative columns: **Slint** — declarative `.slint` files keep engine/UI
separation by construction, `@tr()` + gettext fits the ~70-translation scope,
AccessKit a11y; egui stays the fallback (real markdown crate, lighter RSS, but
the 0.38 rewrite churn — `App::update`→`App::ui`, `SidePanel`→`Panel` — hit the
spike itself).

## D-005 · 2026-12-01 · Accepted (owner, 2026-12-01) — In-JVM launch helper stays Java

Prism starts `java … org.prismlauncher.EntryPoint` and sends a launch script on stdin;
the helper (≈2.9k lines of Java, GPL-3.0, `libraries/launcher`) handles standard
launch, the legacy applet frame (pre-1.6), online fixes and skin fix. Code running
*inside* the JVM cannot be Rust. Options:
1. Vendor Prism's helper sources (GPL-3.0) and build them with `javac` → exact parity,
   lets oracle tests compare argv/stdin byte-for-byte.
2. Write our own helper speaking the same protocol.
Decision: **option 1** (parity first), behind a clearly separated `java/`
directory; revisit only if licensing (D-006) changes.

## D-006 · 2026-12-01 · Accepted (owner, 2026-12-01) — Project license GPL-3.0-only

We port Prism's logic closely, reuse its test data and (D-005) its Java helper. Prism
is GPL-3.0; a faithful rewrite is very likely a derivative work. GPL-3.0 also keeps
Slint's GPL option available.

## D-007 · 2026-12-01 · Accepted — Never reuse Prism's API credentials

Prism's build config contains its MSA client ID, CurseForge API key and Imgur client
ID. They are registered to the Prism project; reusing them would impersonate Prism.
Our credentials come from build-time env vars or the existing user overrides
(`MSAClientIDOverride`, `FlameKeyOverride`, `ModrinthToken`, `TechnicClientID`). Without
them the feature reports "not configured" instead of failing silently.
**Owner action:** register an Azure app (and request Minecraft API access from Mojang,
which new client IDs need) and obtain a CurseForge API key.

## D-008 · 2026-12-01 · Accepted — Tokens are not stored in plaintext

Prism stores MSA/XBL/MC tokens in plaintext `accounts.json`. We read it for import
only; our copy stores tokens in the OS keychain and keeps the same JSON schema with
references. Consequence: Prism cannot use accounts created by us — acceptable and
documented in the migration preview.

## D-009 · 2026-12-01 · Accepted — QSettings INI is reimplemented, not approximated

`instance.cfg`/`prismlauncher.cfg` are written by Qt's QSettings. We implement its
escaping, quoting, string-list, `@ByteArray`, `[General]` and group rules plus Prism's
MultiMC legacy parser, and verify against the real Qt implementation (oracle). A
generic INI crate would silently corrupt values containing `;`, `,`, `=`, quotes,
backslashes, leading `@` or non-ASCII keys.

## D-010 · 2026-12-01 · Accepted — Prism's meta server is the version source

We consume `https://meta.prismlauncher.org/v1/` (overridable), exactly like Prism, so
library lists, traits, Java requirements and loader patches are identical. Talking to
Mojang/Fabric/Forge directly would diverge from Prism. Consequence: dependency on a
Prism-run service; respect caching and be a good citizen (ETag, no aggressive polling).

## D-011 · 2026-12-01 · Accepted — TLS via rustls, no OpenSSL

The build host has no OpenSSL headers and rustls simplifies cross-platform builds.
`reqwest` with `rustls-tls`, trusting the bundled Mozilla roots and the system's store.

## D-012 · 2026-12-01, accepted 2026-12-29 · Accepted — Product name: **Bora**

The application must not present itself as "Prism Launcher" (trademark/impersonation).
The owner chose **Bora** (pt-BR "let's go", as in "bora jogar?") on 2026-12-29: the
launcher is mainly for the players of the owner's server network **PlayMC**, which
may appear as a tagline ("Bora · PlayMC") but is not part of the name. The name has
no "Minecraft"/"MC" in it, as the Microsoft Store and Mojang's brand rules require.

Checked on 2026-12-29: no Minecraft launcher and no Microsoft Store app named Bora;
the only software found under that name is an unrelated asset manager on Steam.
A formal trademark search (INPI/USPTO) is still to be done before a Store submission.

Applied:
- `NAME` = `Bora` (data dir: `~/.local/share/Bora`, `%APPDATA%\Bora`, the default
  user agent `Bora/<version>`, the game's launcher brand); `DISPLAY_NAME` = `Bora`
  (window title, "About Bora", the `Bora Instances` shortcut folder on macOS).
- Binaries: `bora` (GUI) and `bora-cli`.
- The About dialog states that this is not Prism Launcher and carries Mojang's
  "NOT AN OFFICIAL MINECRAFT PRODUCT…" notice.
- Everything else carries the name too: crates `bora-*`, our files (`bora-accounts.json`,
  `.bora-part`, `.bora-tmp`), the keychain service `bora`, environment variables
  `BORA_*`, Docker images and container paths (`/opt/bora`).
- Nothing from the working name is migrated (data dir, account list, keychain
  entries): there was no release under it.

Candidates proposed earlier (2026-12-01, not chosen): Caustic, Parallax, Dichroic, Facet.

## D-013 · 2026-12-01 · Accepted — Oracle runs in a container with mocked Microsoft auth

Prism refuses to launch in Normal mode without an MSA account that is *Online*, and
in Offline mode it downloads nothing. To observe its full pipeline (meta, library and
asset downloads, `ClaimAccount`, real token substitution) the oracle runs Prism
12.0.0 in Docker (`tests/parity/oracle.Dockerfile`) with `--add-host` routing only
`login.microsoftonline.com`, `login.live.com`, `user.auth.xboxlive.com`,
`xsts.auth.xboxlive.com` and `api.minecraftservices.com` to `tools/mock-mcauth`,
whose throwaway CA is installed in the container trust store. Every other host is
real. The mock account carries Prism's MSA client ID string because Prism compares
it locally before a silent refresh; no request ever reaches Microsoft (D-007 holds).
The same mock serves our own auth contract tests.

## D-014 · 2026-12-01 · Accepted — Do not reproduce Prism's offline resolution failure

Oracle scenario `offline-mode` (`--offline <name>`) shows Prism 12.0.0 failing
component resolution ("Some component metadata load tasks failed") although the meta
files are cached: in offline mode `loadComponent` starts an asynchronous local load
and immediately treats "not loaded yet" as failure. Prism then launches anyway with
an unresolved profile — for 1.21.4 without LWJGL, which crashes the real game. We
resolve offline from the local cache (same result as an online run, no network). The
on-disk difference is only that our `mmc-pack.json` contains the resolved
dependencies, which Prism reads normally. Tests compare this scenario against the
online resolution of the same input.

## D-015 · 2026-12-01 · Accepted — Verify legacy FML library checksums

Prism's `VersionFilterData` lists a SHA-1 for every legacy FML library but
`LegacyFMLLibrariesTask` downloads them without a validator. We verify them. Same
files and locations, so this cannot break compatibility; a corrupted or tampered
download is rejected instead of being copied into the instance.

## D-016 · 2026-12-03 · Accepted — Our accounts live in `bora-accounts.json`

Refines D-008. A data dir can be shared with Prism, so writing keychain references to
`accounts.json` would log Prism out. We never write that file; ours is
`bora-accounts.json` (same v3 schema). Only the Microsoft refresh token is kept, in the OS
keychain: every launch refreshes first, so the other tokens are never stored. Without a
keychain (e.g. Linux without a Secret Service) login is refused; there is no plaintext
fallback. Prism's device-code step also keeps the whole token response, secrets
included, as `msa.extra`; we drop the secrets.
Accounts logged in through Prism need a new login here: their refresh tokens belong to
Prism's client ID (D-007).

## D-017 · 2026-12-03 · Accepted — A rejected refresh token means "expired"

When Microsoft answers a refresh with `invalid_grant` we report the session as expired,
forget the token and ask for a new login. Prism leaves this classification to Qt's OAuth
classes; its behaviour for this case has not been captured by the oracle.

## D-018 · 2026-12-03 · Accepted — Stricter checks on files from mod platforms

Prism's `RemoveInvalidPathChars` keeps path separators, and a file without a known hash is
downloaded unchecked. We refuse names that contain separators or start with a dot, and
skip versions whose file has neither a sha512 nor a sha1. Tests: `crates/modplatform/src/modrinth.rs`.

## D-019 · 2026-12-03 · Accepted — Updates never switch a mod to another loader

When an update check finds nothing for the instance's loader, Prism goes on to ask for
other loaders, and may then offer e.g. a Forge build in a Fabric instance. We do that only
for mods that support none of the instance's loaders (run through a compatibility layer).
Updating also installs dependencies the new version requires; Prism leaves that to its
separate "Verify Dependencies" action. Test: `crates/modplatform/tests/modrinth.rs`.

## D-020 · 2026-12-03 · Accepted — Only the pack's own files are taken from an `.mrpack`

Prism extracts the whole archive into the new instance, so a pack could bring its own
`instance.cfg` (with commands to run) and leaves `server-overrides` behind. We take the
index, `overrides` and `client-overrides`, and refuse links and paths that leave the game
directory. Optional files are installed disabled, which is what Prism's dialog does unless
they are ticked. Tests: `crates/modplatform/tests/modrinth.rs`, `src/mrpack.rs`.

## D-021 · 2026-12-03 · Accepted — Modpack updates are undoable and never touch worlds

Prism deletes the old version's files, then copies the new instance over the old one,
`instance.cfg` and `mmc-pack.json` included; a failure in between leaves a mix. We move
files aside, undo everything on an error, and keep what was replaced (except what can be
downloaded again) in `mrpack/previous` until the next update. Existing worlds are neither
removed nor overwritten (Prism asks about removal). Only the `ManagedPack*` settings and the
name change in `instance.cfg`, and components the user added stay. A mod the user replaced by
hand is recognised by its metadata, so it is not there twice. Without the old
`modrinth.index.json` the update is refused; Prism warns about duplicates and goes on.
Test: `modpack_updates_keep_the_users_files` in `crates/modplatform/tests/modrinth.rs`.

## D-022 · 2026-12-03 · Accepted — A failed Java download falls back to an installed one

With `AutomaticJavaDownload` on, Prism only uses Java it downloaded, and the launch fails if
that is impossible (offline, for example). We then look for a compatible installed Java, as
Prism does with downloads off. Runtimes are put together in a hidden folder and moved into
place when complete, and downloads without a checksum are not used.
Tests: `crates/java/tests/java.rs`; the fallback was checked by hand (M31).

## D-023 · 2026-12-03 · Accepted — Deleting and renaming instances never surprises

When the trash fails, Prism deletes the instance for good; we ask again first. Restoring does
not pick another folder name if the old one is taken. Renaming a folder is refused if its name
is taken or other instances link to it; Prism picks a numbered name, or asks. Running instances
cannot be copied, as their worlds may be half written. Copies contain what links point to, and
leave out exactly the listed files, where Prism also drops names that start the same way.
Tests: `crates/engine/src/manage.rs`; the trash was checked by hand (M35).

## D-024 · 2026-12-03 · Accepted — Changing a version is all or nothing

Prism stores a new version first and resolves it afterwards, which can leave an instance that
does not start, and deletes customised components. We resolve first, write only what fits, and
keep customised files as `patches/<uid>.json.old1`. Version and loader change together, so
dependencies such as LWJGL are chosen anew when Minecraft changes.
Tests: `crates/engine/src/create.rs`.

## D-025 · 2026-12-03 · Accepted — Worlds change only while the game is closed

Prism asks and goes on; we refuse. Renaming replaces only the name in `level.dat`, where Prism
writes the whole file anew. Copies and imports appear in `saves` when complete, without
`session.lock`. Backups, which Prism does not make, are zip files in `backups` like Minecraft's.
Tests: `crates/engine/src/worlds.rs`, `crates/nbt/src/lib.rs`.

## D-026 · 2026-12-03 · Accepted — Editing servers keeps what Minecraft stores

Prism drops unknown fields of `servers.dat`, such as `hidden`, so direct connections appear in the
game's list. We keep them and do not show hidden servers. A list that is damaged, or was changed
since it was shown, is not overwritten.
Tests: `crates/engine/src/servers.rs`, `crates/resources/src/servers.rs`.

## D-027 · 2026-12-03 · Accepted — Screenshots open inside the launcher

Prism opens them in the system's image viewer. We show them over the window, which works the same
on every system. Renaming never replaces another screenshot.
Tests: `crates/engine/src/screenshots.rs`.

## D-028 · 2026-12-03 · Accepted — One page for all packs

Prism has a page per kind, and data packs behind each world. We have one page with a list of places.
Data packs are changed only while the game is closed (D-025), and are offered for the instance's
Minecraft version, as zip files only: some of their versions on Modrinth are mods.
Tests: `crates/engine/src/packs.rs`.

## D-029 · 2026-12-12 · Accepted — One page for all mods

Prism has a page for mods, core mods and nil mods. We have one page with a list of folders, shown
under the same conditions. Mods are downloaded and updated only into `mods`. Deleting always asks,
and asks again before deleting for good when the trash fails, where Prism asks only for folders or
several mods and then deletes for good.
Tests: `crates/engine/src/mods.rs`.

## D-030 · 2026-12-28 · Accepted — Exports cannot loop or swallow themselves

Prism follows links to folders without limit, so a link to a parent folder never ends; we skip a
folder already being searched. An archive written into the folder being exported is not added to
itself. There is no file tree: what to leave out is read from `.packignore`, which is saved as Prism
saves it, and the Modrinth fields are remembered when exporting (Prism also saves them on cancel).
Tests: `crates/instance/src/export.rs`.

## D-031 · 2026-12-28 · Accepted — Server pings are encoded correctly and time out

Prism's `writeVarInt` (`McClient.cpp`) encodes every value from 128 up wrongly: the protocol version
763 goes out as 640, and strings or packets of 128 bytes or more are corrupt. We encode as the
protocol requires, and count string lengths in UTF-8 bytes rather than UTF-16 units. Prism sets no
timeouts, so a silent server stays at "..." forever; we stop after 10 s, and after 10 s for each
lookup. IP addresses skip the SRV query, which can only fail for them. The list shows players
online and the maximum, the version, and "Offline" with the error, where Prism shows the online
count or -1.
Tests: `crates/serverping/src/tests.rs` (`prism_varint_bug_is_not_reproduced`, `silent_server_times_out`).

## D-032 · 2026-12-28 · Accepted — The console is a tab

Prism shows the log in an instance window; we have one Console tab with the log of the last launch.
`ShowConsole` and `ShowConsoleOnError` switch to it. `AutoCloseConsole` cannot close a tab: after a
successful run it goes back to the tab that was shown at launch, if the Console tab is still shown.
A `ConsoleMaxLines` below 1 uses the default, where Prism divides by zero. Lines dropped from the
front leave the view too; Prism keeps showing them. Find highlights the whole line and has a
Previous button. Without wrapping, long lines end in "…". Font sizes are converted from points.
Tests: `apps/gui/src/console.rs`, `crates/engine/src/settings.rs` (`console_settings`).

## D-033 · 2026-12-28 · Accepted — The instance list without Qt

Prism sorts names with `QCollator` (ICU, system locale); we do not ship ICU, so `bora_instance::sort`
uses the root order for ASCII, Latin-1 accents as a secondary and case as a tertiary difference: the
same order for English, code points for other scripts. Prism 12.0.0 has no search box; ours only
filters what is shown. With `EditInstanceOnDoubleClick`, Prism opens the instance window; we show the
Instance tab. Notes are saved with a button or when another instance is selected, always as plain
text (Prism's `QTextEdit::setText` can take HTML-looking text as rich text). One file is kept per
built-in icon.
Tests: `crates/instance/src/sort.rs`, `crates/instance/src/icons.rs`, `crates/engine/src/instances.rs`.

## D-034 · 2026-12-28 · Accepted — Importing and opening other launchers' data

Folders can be imported as well as archives. A nested root is matched as a whole folder, where
Prism's `startsWith` also extracts `Foobar/` for `Foo`. Link entries in zips and paths leaving the
instance fail the import; in folders, links are followed only inside them. The `icon.png` fallback
is not installed for the key `default`, which in Prism replaces the default icon of every instance.
URL downloads go to a staging folder, not the metacache. Opening another launcher's folder in place
is recorded in `data-location.txt` in our persistent data dir (followed only for that location,
never for `--dir`, the environment or portable installs), after a backup of its cfg and json files
into our `backups/`; the only write to that folder is the copy of `polymc.cfg`/`multimc.cfg` to
`prismlauncher.cfg`, which Prism also makes. Migration copies config files last, so it can be run
again after a failure.
Tests: `crates/instance/src/import.rs`, `crates/migration` (`opening_in_place_backs_up_first`),
`crates/paths` (`location_file_only_redirects_the_persistent_dir`).

## D-035 · 2026-12-28 · Accepted — Components are customised by copying, and need valid uids

Prism's `Component::customize` re-serialises the version file and drops fields its model does not
keep (`order`, `runtimes`, …); we copy the meta document into `patches/<uid>.json`, re-indented like
`QJsonDocument::toJson`. Empty components need a uid matching the pattern Prism's version files
require, so a uid like `../x` cannot leave `patches/`. A second "Replace Minecraft.jar" is refused
until the first is removed, where Prism overwrites the jar and silently skips the component.
Tests: `crates/engine/src/components.rs` (`customize_and_revert`, `added_components_are_files_like_prism_writes`).

## D-036 · 2026-12-29 · Accepted — `--launch` shows the main window

Prism's `-l/--launch` launches without a main window unless `--show-window` is given. We have no
separate instance or console window, so `--launch` opens the main window, selects the instance and
launches it there; `--show-window` is not parsed, and a shortcut opens the whole launcher. Launching
with `--profile` makes that account the default, as choosing it in the window does; Prism leaves
the default alone. In an AppImage without `$APPIMAGE` no shortcut is written, where Prism writes one
with an empty path. Windows `.lnk` files are not written yet.
Tests: `crates/engine/src/shortcuts.rs`, `apps/gui/src/startup.rs`.

## D-037 · 2026-12-29 · Accepted — Technic details

The search term is percent-encoded into the URL; Prism passes it as typed, so `&` or `#` broke the
query. The `#slug` lookup uses the configured API base (the same URL in production). A single-zip
pack is downloaded to a staging folder and deleted afterwards; Prism keeps it in the metacache. A
failed search reports the error instead of an empty list. Extraction refuses links and paths
leaving the game folder (as D-034). `build=multimc` is kept: it is the build Prism reports, not a
credential (D-007); `TechnicClientID` defaults to empty and no `cid` is sent then, as in Prism.
Tests: `crates/modplatform/src/technic`, `crates/modplatform/tests/technic.rs`.

## D-038 · 2026-12-29 · Accepted — Imported components need valid uids

`PackProfile::installComponents` names the copy after the file's uid, which may be anything
(`../x`). As for empty components (D-035), a uid that does not match Prism's version-file pattern is
refused, and the other files are still imported.
Tests: `crates/engine/src/components.rs` (`imported_components_are_copied_as_they_are`).

## D-038a · 2026-12-29 · Accepted — mclo.gs uploads are fully form-encoded

Prism builds the body with `QUrlQuery::toString()`, which leaves `+` unencoded, so mclo.gs reads a
`+` as a space. We percent-encode every byte that is not unreserved; the log arrives unchanged.
Tests: `crates/engine/src/paste.rs` (`mclogs`).

## D-038b · 2026-12-29 · Accepted — Install loader is the version dialog

"Install loader…" in the components dialog opens the instance's version dialog, which resolves
before writing and replaces a conflicting loader (D-024). Prism's `InstallLoaderDialog` instead asks
whether to keep, disable or uninstall the other loader.
Tests: `crates/engine/src/create.rs`.

## D-039 · 2026-12-29 · Accepted — ATLauncher details

Prism's questions (install message, optional mods, loader version, blocked mods) are answered
before the install rather than during it; the result is the same. Downloads go to a staging folder
deleted afterwards (Prism keeps them in the `ATLauncherPacks` metacache). Configs.zip and mod
archives are extracted with the safe extractor (as D-034/D-037): unsafe entries or links fail the
install, where Prism ignores a failed Configs.zip extraction; an `extractFolder` prefix matches
whole folders; keeps/deletes do not follow links. Version names and share codes are
percent-encoded into URLs. A dependency naming a mod that is not optional is ignored (Prism's
`m_index[name]` gives 0 and toggles the first optional mod). A "choose" loader with no version
chosen fails with a message; Prism stops without finishing. Prism's other selection quirks and the
tweaker parsing are kept.
Tests: `crates/modplatform/src/atlauncher`, `crates/modplatform/tests/atlauncher.rs`.

## D-040 · 2026-12-29 · Accepted — FTB details

Files of an FTB pack without a URL are on CurseForge only; Prism resolves them with its CurseForge
key (D-007 forbids reusing it), and without a key its install fails. They are treated as Prism's
blocked files instead: listed with `https://www.curseforge.com/projects/<id>`, found by FTB's sha1
in the downloads folder (recursive per `DownloadsDirWatchRecursive`), the central mods folder or a
chosen folder, copied, and the rest skipped only when the user agrees. The pack's name is kept
where `FTB::loadModpack` strips it while computing `safeName`. A version without a Minecraft target
is refused (Prism creates an instance that cannot start). Pack paths with `..` are refused. Path
separators in an FTB App pack name become `-` in its icon file name. The legacy zip is downloaded
to staging and deleted (as D-037); a private pack code with `/`, `?`, `#` or `..` is refused.
Tests: `crates/modplatform/src/ftb`, `crates/modplatform/tests/ftb.rs`, `crates/engine/src/ftb.rs`.

## D-041 · 2026-12-29 · Accepted — Themes without Qt, dropped files through winit

A theme is applied as its QPalette: the GUI paints its surfaces from Window, Base, AlternateBase,
Text, Highlight, HighlightedText and Link, with fainter shades mixed from them; Slint's std widgets
take a light or dark style, chosen by comparing Window and WindowText luma. Qt widget styles and
QSS stylesheets cannot be applied; the Appearance page says so. An empty or unknown
`ApplicationTheme` means the System theme, which uses Qt's light Fusion palette, or Qt 6's dark one
when the system is dark. Default log colours on a dark base are mixed half-way with the text colour
(Prism uses `Rainbow::tint`). Appearance settings are saved when they change (opacity when the
slider is released); Prism saves some on Apply. Animated cats show their first frame; the icon
theme is only stored. Drops come from winit's `DroppedFile`: only local files and folders, not web
links, and nothing on Wayland; dropped files are not identified as resources (mods are refused,
everything else goes to the import dialog). `unstable-winit-030` ties `bora-gui` to Slint 1.16.x.
Tests: `crates/engine/src/themes.rs`, `apps/gui/src/appearance.rs`, `apps/gui/src/drop.rs`.

## D-042 · 2026-12-29 · Accepted — Blocked mods dialog and .lnk details

The blocked mods dialog is shown only after its first scan, and only if files are still missing,
so it does not flash when everything is already downloaded (Prism shows it and then accepts at
once). Folder watching uses `notify` without subfolders, as QFileSystemWatcher does; events are
gathered for 250 ms; without a watcher the folders are rescanned every 3 s. Hashing runs on the
dialog's own thread in path order (Prism uses a concurrent task). Windows `.lnk` files are written
by our own MS-SHLLINK writer instead of IShellLink: the target goes in a LinkInfo (fixed drive,
serial 0, ANSI path with `?` for non-ASCII characters plus the Unicode path), with no
LinkTargetIDList; size and times come from the target. Not yet checked on real Windows. D-036's
"Windows .lnk files are not written yet" no longer holds.
Tests: `crates/modplatform/src/blocked.rs`, `crates/engine/src/blocked.rs`, `crates/engine/src/shortcuts/lnk.rs`.

## D-043 · 2026-12-29 · Accepted — Translations through Prism's catalogs behind Slint `@tr`

Options: (a) read Prism's Qt `.qm` files (downloaded as Prism does) and look up our texts by
Prism's context and source text; (b) ship our own `.po` catalogs. Chosen: (a): no catalogs of our
own, Prism's language list, percentages and translators' work, but it only works where our English
equals Prism's. `.slint` files therefore write Prism's source text under Prism's context, e.g.
`@tr("MainWindow" => "&Launch")`, with `{}` for `%1`; mnemonics are removed from what is shown.
Slint's public API has no runtime translator, so we use the external-translator hook of
`i-slint-core` (feature `tr`, pinned `=1.16.1`), to be revisited at each Slint upgrade. Nothing of
Prism's translations is vendored. Divergences: the saved language is applied at start from the
cached file (Prism waits for the index and file download, so offline it shows English); Cancel on
the Language page goes back to the saved language; native language names come from CLDR, not
`QLocale`.
Tests: `crates/qm`, `crates/engine/src/translations.rs`, `apps/gui/src/i18n.rs`.

## D-043a · 2026-12-29 · Accepted — External tools

World tools refuse to start while the instance runs, where Prism warns and lets you go on. A
Browse result that fails its check is shown as an error and the path stays as it was; Prism opens
the file dialog again. Launching with a profiler: M59 (D-046b).
Prism 12 has no MCEdit setting; its `WorldTools` replacement is implemented.
Tests: `crates/engine/src/tools.rs`.

## D-044 · 2026-12-29 · Accepted — GUI oracle normalisations

Shortcut comparisons replace the launcher executable path by `<APP>` (ours by design, D-036),
compare file modes only by their executable bits (the rest follows the umask), and do not compare
the rendered icon's pixels (Qt vs our renderer; it is checked as a 64 px PNG). Generated `uuid`
values are masked. A golden `mmc-pack.json` that Prism re-saved with `cached*` fields after
resolving the instance is compared by its (uid, version, important) list.
Tests: `crates/engine/tests/oracle_gui.rs`.

## D-045 · 2026-12-29 · Accepted — The setup wizard inside the main window

Prism shows the wizard as a separate QWizard before the main window exists. We draw it over the main
window, which is created first but unusable while the wizard is shown (menu bar hidden, input
blocked, status bar hidden, window titled "Bora Quick Setup"); this lets the pages reuse the
launcher's own Language, Appearance and accounts code. Escape and closing the window skip it as
QDialog::reject does, and the launcher goes on to the main window. Bora behaves like a Prism build with
`Launcher_ENABLE_JAVA_DOWNLOADER` (it downloads Java, D-022): `JAVA_DOWNLOADER_ENABLED` is true on
every platform, so a new data directory gets no Java page. The Java page has no "Download Java"
button (no install dialog; downloads happen at launch), lists Java without a search box, checks a Java
without the heap sizes (no re-check when they change), and shows the memory tool tip as text.
Prism's Java subtitle names "Prism Launcher"; we show "Bora". Under Qt's Breeze style Prism picks
Breeze icons; we always pick `flat`/`flat_white` (no Qt style). The plan is decided before the
translations index can set `Language`, as Prism's wizard is created before the index reply is
processed; the system colour scheme for the default icon theme is read once the window exists.
Tests: `crates/engine/src/setup_wizard.rs`, `crates/engine/src/translations.rs`.

## D-046 · 2026-12-29 · Accepted — The launcher's log is named after the product

Prism writes `logs/<LAUNCHER_NAME>-<0..4>.log` (`PrismLauncher-0.log`); ours are
`logs/Bora-0.log` … `Bora-4.log`, with the same rotation (old files in the data folder moved into
`logs/`, -3 → -4 … -0 → -1, -0 truncated) and `g_defaultLogFormat`'s `<seconds> <Level>: <message>`
without Qt's debug-build function and line. Only the launcher's own events are written (start,
paths, launches and their end, quit), not every Qt message Prism logs. A data folder that cannot
hold the log stops the launcher, as in Prism. Tests: `crates/engine/src/applog.rs`.

## D-046a · 2026-12-29 · Accepted — Launch questions without a window

The launch's message boxes go through `EventSink::ask`. The CLI has no window: it answers Yes with
the check box unchecked, so a low-memory warning launches anyway (with the Warning line, as with
LowMemWarning off) and a profiler's "Waiting." continues at once. Prism always has a window.
Tests: `crates/engine/tests/lifecycle.rs`.

## D-046b · 2026-12-29 · Accepted — Launch lifecycle details in the GUI

- One console tab shows the log of the selected instance; every launched instance keeps its own
  (Prism: one instance window each).
- The status bar's "last played on" date is `YYYY-MM-DD HH:MM` in every language, not
  `QLocale::ShortFormat`.
- A profiler program that cannot be started fails the launch with "Couldn't start the profiler:
  <error>"; Prism has no errorOccurred handler and waits forever. A profiler that crashes after
  its "Waiting." box is not watched.
- After the game exits, its output is only waited for 2 s (a child it left may keep the pipes);
  Prism's QProcess reports the exit without waiting.
- QuitAfterGameStop quits the launcher's event loop; other running games are left running, not
  killed.
- The message boxes are in-window overlays, one at a time; a box shows a hidden window again.
Tests: `crates/engine/tests/lifecycle.rs`, `crates/engine/src/lifecycle.rs`, GUI check M59.

## D-047 · 2026-12-29 · Accepted — Updater: release source, files and flow

Releases use GitHub's release format, but Bora never asks Prism's repository: the source is
`BORA_UPDATE_URL` at build time, `update_url` in `bora_update.cfg`, or `--update-url` — `owner/repo`,
a github.com URL (→ api.github.com), or any URL taken as a GitHub-format releases endpoint (self-hosted
forge, mirror). There is no default; without a source the updater is disabled. Plain http only for
loopback. Bora's own names, so a data dir shared with Prism never mixes the two: `bora_update.cfg`,
`.bora_update.{lock,fail,success,changelog}`, `.bora_update_backup_path.txt`,
`.bora_updater_unpack.marker`, `bora_update_release/`, `bora_update_download/`, `logs/bora_update.log`,
`logs/BoraUpdater-N.log`. Divergences: the updater is headless (Prism's lock question becomes
`--ignore-lock`, no release/asset picker: the first valid asset is used; no `--select-ui`,
`--allow-downgrade`); the root is the updater's folder (as the GUI's portable detection) and the
running version is the updater's own (no `bora --version` probe); a leading `v` in tags is dropped
before comparison; the unpacked release's own files are installed when it has no manifest (Prism
lists the target); a failed copy, unpack or hand-over restores the backup; archives may not escape
the extraction folder (no hard links, no symlinks out); AppImages are replaced in place after the
signature check instead of running AppImageUpdate; the asset size must match the release; the best
guess of installed files is Bora's (`bora`, `bora-cli`, `bora-updater`, `jars`, `lib`, `share`,
`manifest.txt`); updates are not installed while an instance runs. macOS is refused as in Prism.
Tests: `crates/update`, `apps/updater/tests`.

## D-047a · 2026-12-29 · Accepted — Update signatures (minisign)

Every installed asset needs `<asset>.minisig` in the same release: minisign's format (Ed25519;
prehashed `ED` with BLAKE2b-512, or legacy `Ed`), key id checked, global signature over the trusted
comment checked. The trusted comment must contain `file:<asset name>` (minisign's default), so a
signature cannot be moved to another asset. The public key (base64 line of a minisign `.pub`) is
embedded at build time as `BORA_UPDATE_PUBKEY`; without it, or with an invalid one, checks still work
but installs are refused. Release signing: `minisign -S -s key -m <asset>`. Tests generate their
own keys.
Tests: `crates/update/src/signature.rs`, `crates/update/tests/flow.rs`.

## D-047b · 2026-12-29 · Accepted — Single-instance transport

Prism's LocalPeer as is: id = SHA-1(`<data path>-<version>`)[..12], exclusive lock on
`<temp>/<id>-lockfile`, local socket `<temp>/<id>` (named pipe `\\.\pipe\<id>` on Windows),
`quint32` big-endian length + bytes, reply `ack`, ApplicationMessage JSON. Differences: ids start
with `bora` (Prism: `pl`); the Unix socket is chmod 0600 and the Windows pipe rejects remote clients;
messages over 1 MiB are dropped. A forwarded local import is sent as a `file://` URL of the absolute
path (normalizeImportUrl) and opens the import dialog; several imports in one start open the dialog
with the first only. The first window can be shown/un-minimised but not raised (Slint).
Tests: `crates/peer`, `apps/gui/src/forward.rs`.


## D-048 · 2026-12-30 · Accepted (owner may change) — Packaging identity

App ID `io.github.dmaax.Bora` (developer id `io.github.dmaax`), display name "Bora", binaries `bora`,
`bora-cli`, `bora-updater`, an own placeholder icon generated by script; no Prism app ID, artwork or
infrastructure (D-007, D-012). Everything lives in `packaging/bora.conf`. The NSIS installer is
per-user (`%LOCALAPPDATA%\Programs\Bora`, HKCU), as Prism's.

## D-048a · 2026-12-30 · Accepted — URL schemes

Bora registers `bora://`, plus `modrinth://` and `curseforge://` as Prism does (a conflict when both
are installed: the last installed wins). It accepts `prismlauncher://import` but does not register it.
`bora://import` takes only http(s) URLs and asks first, as Prism; `modrinth://modpack/<id>` opens the
Modrinth modpack search for "#id"; `curseforge://install` opens the import dialog, which resolves the file through the CurseForge API (M62). Other `bora://`
links (Prism's OAuth browser reply) are ignored: Bora logs in with a device code.

## D-048b · 2026-12-30 · Accepted — Release assets and builds

`Bora-Linux-x86_64-<v>.AppImage`, `Bora-Linux-x86_64-portable-<v>.tar.gz`,
`Bora-Windows-x86_64-Setup-<v>.exe`, `Bora-Windows-x86_64-portable-<v>.zip`, `Bora-<v>.tar.gz`,
`io.github.dmaax.Bora.yml`, each with `.minisig`; files at the archive root, `manifest.txt`,
`portable.txt`; built in Docker by `packaging/release.sh`. Windows uses MinGW
(`x86_64-pc-windows-gnu`), not MSVC (no VC redistributable). `bora_paths::canonical` strips `\\?\`
only for drive paths under 260 characters. Linux baseline glibc 2.39 (Ubuntu 24.04); the AppImage
bundles no system libraries (needs the host's libxkbcommon-x11, GL/EGL, fontconfig), where Prism
bundles Qt.

## D-049 · 2026-12-30 · Accepted — CurseForge API key

Prism's built-in key is never used (D-007). The key comes from `FlameKeyOverride` (also read as
`CFKeyOverride`), else from `BORA_CURSEFORGE_KEY` at build time. With no key, CurseForge features
show "CurseForge is not available: no CurseForge API key is set…" and no request is made. The client
still builds without a key and only API calls fail, so CF zips with only overrides import without a
key, as in Prism. The key is sent only to the API, not to the CDN.
Tests: `tools/mock-curseforge/tests/contract.rs`.

## D-049a · 2026-12-30 · Accepted — `BORA_CURSEFORGE_API`

An environment variable overrides the CurseForge API base URL, for tests and the mock
(`tools/mock-curseforge`). Prism has no equivalent.

## D-049b · 2026-12-30 · Accepted — CurseForge divergences

- Texture packs map to class 12 (Prism: 0).
- From a pack zip only `manifest.json` and the overrides are extracted (like D-020); world zips are
  left in saves, not extracted.
- Optional files are installed as `.disabled`; there is no selection dialog yet.
- No untrusted-mods prompt for `curseforge://` links or for packs from the API (as Prism for the API).
- The update check makes one request per resource.
- A pack update keeps blocked files of the old version in `flame/previous`, because they cannot be
  downloaded again.

## D-050 · 2026-12-30 · Accepted — Prism account import without tokens

If `bora-accounts.json` is missing, Prism's `accounts.json` (formatVersion 3 only) is read with
loadV3's rules: accounts that fail to load and duplicate profile ids are skipped, and `active` becomes
our default. Its MSA, user, XSTS and Minecraft tokens are not copied. A Microsoft account keeps its
`msa-client-id` (Prism's), so our refresh refuses it with Prism's own "client identification has
changed" error and the user signs in again; we never send Prism's client ID (D-007). Prism's file is
never written. Tests: `crates/auth/tests/accounts.rs`.

## D-050a · 2026-12-30 · Proposed (Needs owner) — Offline play is never turned into a demo

Playing offline (an offline account, or a player name with "offline") never becomes a demo just
because no account owns the game. Prism decides demo mode from ownership even then. A launch with no
account while some account owns the game fails with "no default account: …" (replaces Prism's "No
Accounts" box).

## D-050b · 2026-12-30 · Accepted — Accounts: small differences

- "Play demo?" uses Yes/No buttons, mapped to Play Demo / Cancel; Cancel stays the default.
- Text questions (player name, profile setup) are in-window dialogs; the CLI keeps the prefilled text.
- The cape PUT sends Content-Type `application/json`.
- The account's own skin file is written as downloaded.
- The skin list sorts case-insensitively instead of localeAware.
- Profile setup at launch asks again and shows the server's error.
- Every online action refreshes the tokens first (tokens are not stored on disk).
- Launch Demo does not check supportsDemo.
- Not done: skin import by user name, skin rename, elytra and 3D preview; the preview is 2D without
  slim arms.
Tests: `crates/engine/tests/accounts.rs`, `tools/mock-mcauth` `auth_flow`.
