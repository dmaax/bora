Hand-written CurseForge API v1 responses for `tools/mock-curseforge`, in the
shapes Prism 12.0.0 parses (`FlamePackIndex.cpp`, `FlameModIndex.cpp`,
`FlameAPI.cpp`, `FileResolvingTask.cpp`, `FlamePackExportTask.cpp`) and the
CurseForge REST API documents (`Mod`, `File`, `FingerprintsMatchesResult`).
Nothing here was fetched from the real API.

* `mods.json` — `Mod` objects (`GET /mods/{id}`, `POST /mods`, search).
* `files.json` — `File` objects. The mock fills in what depends on the
  served bytes: `hashes` (sha1, algo 1; md5, algo 2), `fileLength`,
  `fileFingerprint`; `{base}` in `downloadUrl` is its own address.
* `packs/<fileId>/` — a modpack file, zipped by the mock when downloaded.
* `contents/<fileName>` — the bytes of a file; otherwise a line of text.
* `categories.json` — `Category` objects.
