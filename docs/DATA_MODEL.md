# Data Model (on-disk, Prism 12.0.0 compatible)

Everything here is Prism's format, verified against `reference/PrismLauncher` @ 12.0.0.
Source references are relative to `launcher/`. Our own additions are marked **(bora)**.

## 1. Data directory

Resolved in `Application.cpp` (≈ line 400–600): `--dir` > `portable.txt` next to the
binary > platform default (`~/.local/share/PrismLauncher`, `%APPDATA%/PrismLauncher`,
`~/Library/Application Support/PrismLauncher`; Flatpak:
`~/.var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher`). Legacy config names
`polymc.cfg`, `multimc.cfg` are accepted as synonyms of the main config file.

```text
<data>/
  prismlauncher.cfg        global settings (QSettings INI, §2)
  accounts.json            accounts (§6)
  instgroups.json          instance groups (§4) — legacy location: <InstanceDir>/instgroups.json
  instances/               InstanceDir (setting), one folder per instance (§3)
  icons/                   IconsDir
  mods/                    CentralModsDir; mods/minecraftforge/libs = legacy FML libs
  libraries/               shared Maven-layout library cache
  assets/                  indexes/, objects/, virtual/ (legacy), log_configs/
  meta/                    cached meta index (§5)
  metacache                HTTP cache index (JSON) for all cached bases
  cache/                   general cache: ATLauncherPacks, FTBPacks, TechnicPacks, FlamePacks,
                           FlameMods, ModrinthPacks, ModrinthModpacks, java, feed
  java/                    JavaDir — managed runtimes
  skins/                   SkinsDir
  translations/            downloaded .qm files
  themes/ iconthemes/ catpacks/
  instance-template/       TemplateDir
  logs/                    launcher logs
```

## 2. QSettings INI (`prismlauncher.cfg`, `instance.cfg`)

Writer: `QSettings(IniFormat)`; Prism always ensures `ConfigVersion=1.3`.

- Keys without `/` live in `[General]`. A key `A/B/C` is written as section `[A]`,
  key `B\C`. A real group named `General` is written as `[%General]`.
- Key escaping: `[A-Za-z0-9_.-]` literal, `/`→`\`, other chars ≤ 0xFF → `%XX`,
  others → `%UXXXX` (uppercase hex).
- Value escaping: `\0 \a \b \f \n \r \t \v \" \\`; other control chars → `\xNN`
  (and a following hex digit is also `\x`-escaped); non-ASCII written as UTF-8.
  The value is wrapped in `"…"` if it contains `;` `,` `=` or starts/ends with a space.
- Special prefixes: a string starting with `@` is written with an extra `@`;
  `@ByteArray(…)`, `@Invalid()`, `@Variant(…)`, `@Rect(…)`, `@Size(…)`, `@Point(…)`.
- Lists (`QStringList`, `QVariantList` with ≠ 1 element) → `a, b, c`; empty list →
  `@Invalid()`.
- Reader: `;` starts a comment outside quotes; unquoted commas make a string list;
  whitespace around unquoted items is trimmed; line continuation with trailing `\`.
- Typed reads are `QVariant(QString)` conversions: bool false iff `""`, `"0"`,
  `"false"` (case-insensitive); ints via `QString::toInt` (invalid → 0).
- **Legacy (MultiMC) format** = file without `ConfigVersion`: `key=value` lines, `#`
  comments (unless `\#`), escapes `\n \t \# \\`, surrounding `"…"` stripped only if the
  value contains `; = ,`. Migration on load (in memory; written on next save):
  `UI/*_Page/Columns` → base64, geometry keys → raw string, `linkedInstances` → JSON
  array, `Env` → JSON object. Versions `1.1`/`1.2` get the same migration (1.1 also
  unquotes). (`settings/INIFile.cpp`)
- Settings layer: each setting has an id, synonyms (first present wins on read; write
  goes to the primary key and deletes synonyms), a default; instance settings may be
  *overrides* of a global setting gated by an `Override*` boolean, or *passthroughs*.
  Resetting removes all synonyms. (`settings/*.cpp`)

## 3. Instance folder

```text
<InstanceDir>/<instance id = folder name>/
  instance.cfg             INI (§2). Keys: InstanceType=OneSix, name, iconKey, notes,
                           lastLaunchTime, totalTimePlayed, lastTimePlayed, linkedInstances (JSON),
                           shortcuts, uuid, OverrideGameTime, CountGameTime, OverrideCommands,
                           PreLaunchCommand…, OverrideConsole…, ManagedPack*, Profiler,
                           OverrideJavaLocation, OverrideJavaArgs, AutomaticJava,
                           UseLatestMinecraftVersion(+Type), OverrideWindow, OverrideMemory,
                           OverrideNativeWorkarounds, OverridePerformance, OverrideMiscellaneous,
                           OverrideLegacySettings, OverrideEnv, JoinServerOnLaunch(+Address),
                           JoinWorldOnLaunch, UseAccountForInstance, InstanceAccountId,
                           Export*, GlobalDataPacksEnabled/Path, OverrideModDownloadLoaders,
                           ModDownloadLoaders, + any overridden global key.
  mmc-pack.json            components (§3.1)
  patches/<uid>.json       custom/overridden components (OneSix format)
  jarmods/                 jar mods referenced by components
  libraries/               instance-local libraries (hint "local")
  natives/                 extracted natives (created at launch)
  .minecraft/ or minecraft/   game root; `.minecraft` preferred if present
     mods/ (+ .index/*.pw.toml), coremods/, nilmods/, resourcepacks/, texturepacks/,
     shaderpacks/, saves/, screenshots/, logs/, crash-reports/, servers.dat, options.txt,
     icon.png (written at launch)
  .packignore              export exclusions
```

### 3.1 `mmc-pack.json`

```json
{ "formatVersion": 1,
  "components": [
    { "uid": "net.minecraft", "version": "1.21.5", "important": true,
      "cachedName": "Minecraft", "cachedVersion": "1.21.5",
      "cachedRequires": [ { "uid": "org.lwjgl3", "suggests": "3.3.3" } ],
      "cachedVolatile": true, "dependencyOnly": true, "disabled": true } ] }
```
Optional booleans are only written when true. Note the asymmetry in Prism:
it writes `cachedVolatile` but reads `volatile` (`PackProfile.cpp:133/154`) — we must
reproduce both sides exactly.

## 4. `instgroups.json`

```json
{ "formatVersion": "1",
  "groups": { "<group name>": { "hidden": false, "instances": ["<id>", …] } },
  "ungrouped": { "hidden": true } }
```
`formatVersion` is written as a string and compared as int on read.

## 5. Meta (`meta/`, server `https://meta.prismlauncher.org/v1/`)

`index.json` → `{formatVersion, packages:[{uid,name,sha256}]}`;
`<uid>/index.json` → `{formatVersion, uid, name, versions:[{version, type, releaseTime,
requires, conflicts, recommended, volatile, sha256}]}`; `<uid>/<version>.json` →
OneSix version file (`OneSixVersionFormat.cpp`, `MojangVersionFormat.cpp`). Cached
copies in `<data>/meta/` mirror the URL path.

## 6. `accounts.json` (formatVersion 3)

```json
{ "formatVersion": 3,
  "accounts": [
    { "type": "MSA" | "Offline", "active": true, "msa-client-id": "…",
      "msa":    { "iat": 0, "exp": 0, "token": "…", "refresh_token": "…", "extra": {} },
      "utoken": { … }, "xrp-mc": { … }, "ygg": { … },
      "profile": { "id": "…", "name": "…", "skin": {…}, "capes": [ … ], "cape": "…" },
      "entitlement": { "ownsMinecraft": true, "canPlayMinecraft": true } } ] }
```
**(bora)** Our own list, `bora-accounts.json`, keeps this schema; `msa.refresh_token` is a
`{"keyring": "<entry id>"}` reference and the other tokens are not stored (D-016).

## 7. `metacache`

JSON index of cached HTTP entries per base (`net/HttpMetaCache.cpp`): base, path,
md5, etag, last-modified, stale flag, current age/max age. Shared format so a shared
data dir does not re-download everything.

## 8. Mod metadata (`mods/.index/<slug>.pw.toml`)

Packwiz-compatible TOML with Prism extensions (`modplatform/packwiz/Packwiz.cpp`):
`name, filename, side, x-prismlauncher-loaders, x-prismlauncher-mc-versions,
x-prismlauncher-release-type, x-prismlauncher-version-number,
x-prismlauncher-dependencies, x-prismlauncher-lock-update,
[download] mode/url/hash-format/hash,
[update.modrinth] mod-id/version | [update.curseforge] file-id/project-id`.
