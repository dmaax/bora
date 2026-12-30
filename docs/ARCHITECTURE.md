# Architecture

Status: **Phase 2 draft** — workspace skeleton exists; UI toolkit decision pending the
spike described in §4.

## 1. Guiding constraints

1. **Prism's on-disk formats are the data model.** We do not invent an instance format.
   `instance.cfg`, `mmc-pack.json`, `patches/*.json`, `instgroups.json`,
   `prismlauncher.cfg`, `accounts.json`, `metacache`, `libraries/`, `assets/`,
   `mods/.index/*.pw.toml` are read and written exactly as Prism 12.0.0 does
   (see `DATA_MODEL.md`). Anything we need beyond that lives in *additional* files that
   Prism ignores (prefix `.bora-` or our own config file), never in changed semantics.
2. **Prism is the oracle.** Behavior questions are answered by reading
   `reference/PrismLauncher` (pinned to tag 12.0.0) and, where possible, by running the
   real Prism 12.0.0 headless and diffing outputs (`TESTING.md`).
3. **The engine never depends on the UI.** Every feature is reachable from the
   library crates and the CLI; the UI is a client of a typed API.
4. **Nothing blocks the UI thread.** All I/O is async on a Tokio runtime owned by the
   engine; the UI only receives events.

## 2. Workspace layout

```text
Cargo.toml                    workspace
crates/
  qsettings/      QSettings-compatible INI codec (+ MultiMC legacy INI). No launcher knowledge.
  config/         Setting registry: defaults, synonyms, overrides, passthroughs, typed access,
                  global catalog (prismlauncher.cfg) + instance catalog (instance.cfg).
  paths/          Data-dir resolution (portable, --dir, XDG/AppData/macOS, Flatpak, MultiMC/PolyMC).
  instance/       Instance discovery, instgroups.json, create/copy/rename/delete/trash,
                  icons, notes, play time, shortcuts.
  api/            Pure data types of the typed API (serde): commands, queries, events.
                  Depended on by engine, GUI and CLI.
  meta/           Prism meta index client + cache, OneSix/Mojang version formats,
                  component resolution (mmc-pack.json, patches), LaunchProfile assembly,
                  library/rule/native resolution.
  net/            Download engine (reqwest + rustls): NetJob, retries, timeouts, checksums,
                  HttpMetaCache (Prism-compatible metacache), proxy, resumable downloads.
  java/           Discovery per OS, checker (+ signature cache), version parsing,
                  managed runtime download (meta java components).
  auth/           MSA (auth code + device code) → XBL → XSTS → MC services, entitlements,
                  profile, refresh; accounts.json import; secret storage via OS keychain.
  launch/         Launch pipeline steps (mirrors Prism's LaunchTask step list), argv/env/
                  launch-script construction, process supervision, log parsing.
  resources/      Local mods/resource/texture/shader/data packs, worlds (NBT), servers.dat,
                  screenshots, packwiz index.
  modplatform/    Modrinth, CurseForge, Technic, ATLauncher, FTB, legacy FTB API clients.
  serverping/     Server List Ping and SRV resolution for the servers page (hickory-resolver,
                  no TLS).
  qm/             Qt .qm and Prism .po translation catalogs (behind Slint's @tr, D-043).
  modpack/        Pack install/update/export (mrpack, CF zip, Technic, ATL, FTB, Prism zip),
                  safe extraction.
  migration/      Detection of Prism/MultiMC/PolyMC installs, preview, backup, import.
  update/         Updater logic (D-047): GitHub-format releases, asset selection, minisign
                  signatures (D-047a), update lock/markers, install with backup + rollback,
                  the launcher-side check (runs `bora-updater --check-only`, like
                  PrismExternalUpdater).
  peer/           Single instance (LocalPeer/ApplicationMessage, D-047b): the GUI claims it
                  before creating its window and forwards to a running instance.
  engine/         Composition root: owns runtime, services, task registry; exposes the
                  typed API (commands, queries, event stream).
  api/            Pure data types of the typed API (serde). Depended on by UI and CLI.
apps/
  cli/            Headless binary: --launch/--offline/--import/--dir parity with Prism CLI,
                  plus maintenance commands used by tests (dump-launch, list-instances…).
  gui/            Desktop app (toolkit per §4), binary `bora`.
  updater/        `bora-updater`: the separate executable that downloads, verifies and
                  replaces files (Prism's prismupdater, headless).
java/
  launcher-part/  In-JVM entry point (`org.prismlauncher.EntryPoint`-compatible protocol);
                  see DECISIONS D-005.
packaging/        Release builds in Docker (AppImage, portable tar/zip, NSIS installer, Flatpak
                  manifest, macOS bundle), minisign signing; templates from Prism's program_info.
tools/            Test doubles: fakejava, mock-mcauth, mock-curseforge.
tests/
  parity/         Oracle harness (runs Prism 12.0.0 headless vs us), fixtures.
docs/
```

Dependency direction (acyclic): `qsettings → config → {paths, instance, meta, java, net}
→ {auth, resources, modplatform} → {launch, modpack, migration, update} → engine →
{cli, gui}`. `api` has no internal dependencies.

## 3. Runtime model

- **One Tokio multi-thread runtime** owned by `engine`. The GUI toolkit runs its own
  event loop on the main thread and talks to the engine only through `api` types.
- **Tasks** mirror Prism's `Task` tree: every long operation is a `TaskHandle` with
  id, title, status, progress (`current/total`, sub-steps), cancellation token
  (`tokio_util::sync::CancellationToken`) and a result. Events are published on a
  `tokio::sync::broadcast` bus; the UI subscribes and coalesces.
- **Concurrency limits** come from settings (`NumberOfConcurrentDownloads`,
  `NumberOfConcurrentTasks`) via semaphores, not ad-hoc spawning.
- **Filesystem writes** go through a small `fsx` module: atomic write (temp + fsync +
  rename), path-join with traversal rejection, backup-before-overwrite for foreign
  data dirs.
- **Errors**: `thiserror` enums per crate at library boundaries, `anyhow` only in
  binaries and tests. Errors that threaten instance integrity are never swallowed.
- **Logging**: `tracing` with a file appender in `<data>/logs/`, secret censoring layer
  (tokens, refresh tokens, UUIDs where Prism censors them).

## 4. UI toolkit evaluation

Tauri is **not** assumed. Candidates: Slint, egui (eframe), Iced, Tauri.

### 4.1 Requirements that actually discriminate

| Requirement (from Prism's UI) | Why it is hard |
|---|---|
| Instance grid with group headers, icons, collapse, drag between groups; 500+ instances | Virtualized custom layout |
| Mod/resource tables with 1000s of rows, sorting, filtering, checkboxes, context menus | Virtualized tables |
| Console with 100k lines, coloured per level, search, streaming 1000s of lines/s | Fast virtualized text |
| Rich descriptions/changelogs (Modrinth = Markdown, CurseForge = HTML) | Rich text rendering |
| Multiple windows (main, instance editor, consoles, dialogs) | Multi-window support |
| ~70 translations (Prism uses Weblate) | i18n workflow |
| Screen reader + full keyboard navigation (GOAL §6) | AccessKit / native a11y |
| Custom themes, dark/light, icon themes, "cat" background | Styling |
| OS file drag & drop, native file dialogs, clipboard | Platform glue |
| Linux first-class (Prism's core audience: X11 + Wayland, NVIDIA) | Rendering stack robustness |

### 4.2 Assessment (desk research; to be validated by the spike)

| | Slint | egui | Iced | Tauri |
|---|---|---|---|---|
| Rendering | Own renderer (femtovg/skia/software), winit | wgpu/glow, immediate mode | wgpu / tiny-skia, Elm arch | System webview (WebKitGTK / WebView2 / WKWebView) |
| Virtualized lists/tables | `ListView`/`StandardTableView` with lazy models | `ScrollArea::show_rows`, `egui_extras::TableBuilder` | `lazy`/custom; table widget immature | Any JS virtual list |
| Rich text (MD/HTML) | Limited (styled text); HTML needs conversion | `egui_commonmark`; HTML needs conversion | built-in `markdown` widget; HTML needs conversion | Native |
| Accessibility | AccessKit backend | AccessKit backend | Weakest of the four (historically no AccessKit) | Browser a11y |
| i18n | Built-in `@tr()` + gettext tooling | Manual (fluent/gettext) | Manual | Any JS i18n |
| Multi-window | Yes | Viewports | `daemon` multi-window | Yes |
| Footprint | Small (tens of MB RSS) | Small | Small | WebKitGTK typically 150 MB+ RSS |
| Business-logic separation | Declarative `.slint` files + Rust callbacks — natural boundary | UI code is Rust code; discipline needed | Elm `update` in Rust; good boundary | Second language (TS); typed IPC needed |
| Licensing | GPLv3 / royalty-free / commercial (compatible with GPL-3.0 project) | MIT/Apache | MIT | MIT/Apache |
| Linux risk | Low | Low | Low | WebKitGTK rendering/perf issues (NVIDIA, Wayland) are a known pain point for Linux users |

### 4.3 Recommendation

- **Primary candidate: Slint.** Best combination of a11y, i18n tooling, declarative
  separation (no business logic in the UI layer by construction), virtualized models,
  and footprint. Main risk: rich text for mod descriptions/changelogs.
- **Fallback: egui.** Fastest to build, proven for dense tool UIs, AccessKit; risk is
  polish of the instance grid and that "UI = Rust code" makes logic leakage easier.
- **Not chosen: Tauri** — embedded webview cost and WebKitGTK issues on Linux buy only
  rich text. **Iced** — accessibility gap is a hard GOAL §6 requirement.

### 4.4 Spike S-UI-1 (gates the decision; records result in `DECISIONS.md`)

Same scenario implemented in Slint and egui, both driven by the real `engine` crate:
1. Main window: 1000 fake instances in 12 groups with icons, collapse, keyboard nav.
2. Mods table: 5000 rows, sort by 3 columns, text filter, enable/disable toggle.
3. Console: append 5000 lines/s for 20 s with level colours; search; 100k cap.
4. Changelog pane rendering a real Modrinth Markdown body and a CurseForge HTML body
   (converted).

Measured: cold start, idle RSS, RSS after 100k console lines, frame time p95 while
streaming, binary size (release, stripped), screen-reader tree sanity (Orca/AccessKit
inspector), IME input in the search box. Pass/fail thresholds are written before the
spike runs.

## 5. Typed UI interface (`api` crate)

```rust
// Shape only; final names in crates/api.
pub enum Command { CreateInstance(CreateInstance), LaunchInstance { id: InstanceId, mode: LaunchMode }, ... }
pub enum Query   { ListInstances, InstanceDetails(InstanceId), ... }
pub enum Event   { TaskProgress(TaskProgress), InstanceChanged(InstanceId), LogLines { id, lines }, ... }
```

- Commands return a `TaskId` immediately; results and progress arrive as `Event`s.
- All types are `serde` so the same API can be exposed over IPC (e.g. single-instance
  forwarding, a future web/remote UI) without new business logic.
- Validation lives in the engine. The UI may pre-validate for UX but the engine is the
  authority (GOAL §6 "never duplicate business logic in the frontend").

## 6. Compatibility surfaces

| Surface | Approach |
|---|---|
| Data dir | Same layout as Prism; can open a Prism dir in place (after backup + explicit confirmation) or copy it. |
| INI files | `qsettings` crate reproduces QSettings read *and* write rules (key escaping, quoting, string lists, `@ByteArray`, `[General]`, groups) plus Prism's MultiMC legacy parser and 1.1/1.2 → 1.3 migration. |
| Meta | Same server and JSON formats as Prism (meta.prismlauncher.org v1) → identical libraries/args/traits → identical launch. |
| Launch | Same JVM argv, same launch script protocol, same in-JVM entry point class name, so oracle diffs are exact. |
| Accounts | Read Prism `accounts.json` v3; we never write it. Our own list is `bora-accounts.json` (same schema, the refresh token replaced by a keychain reference, D-016). |
| Mod metadata | Same `.index/*.pw.toml` files so Prism and we see the same update metadata. |

## 7. Security architecture (GOAL §7)

- `rustls` only; certificate validation can't be disabled by configuration.
- Archive extraction through one audited function: rejects absolute paths, `..`,
  symlinks escaping the root, device files; enforces size/entry limits.
- Downloaded metadata never yields executed commands. Pre/post commands come only
  from local user settings (as in Prism) and are shown in the console before running.
- Secrets in OS keychain (`keyring` crate: Secret Service / Windows Credential Manager /
  macOS Keychain); encrypted-file fallback with explicit user consent on systems
  without a keychain.
- Updates: artifacts verified with a pinned public key (minisign/ed25519) before swap.
- Process spawning with argument vectors only (no shell), wrapper command resolved on
  `PATH` exactly like Prism.

## 8. Cross-platform

Platform-specific code lives behind small traits/modules in `paths`, `java`
(discovery), `instance` (shortcuts, trash), `launch` (env tweaks, natives) and `updater`.
CI matrix: Linux (x86_64, aarch64), Windows x86_64, macOS (aarch64, x86_64).
