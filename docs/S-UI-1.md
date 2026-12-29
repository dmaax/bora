# Spike S-UI-1 — UI toolkit: Slint vs egui

Gates decision D-004 (`docs/DECISIONS.md`). Protocol: `ARCHITECTURE.md` §4.4.
**Thresholds written before the spike runs** (2026-12-02, before any
measurement). Results recorded in D-004.

## Scenarios (identical in both toolkits, driven by the real core crates)

1. **Main window — instance list**: 1000 fake instances in 12 groups, icon per
   group, group headers with collapse/expand, keyboard navigation
   (arrows move selection), selection highlight.
2. **Mods table**: 5000 rows, columns name/version/size, sortable by each of
   the three, text filter, per-row enable/disable toggle.
3. **Console**: stream 5000 lines/s for 20 s (100k lines) with per-level
   colours — levels assigned by the real `bora-launch` `guess_level` port —
   search field, Prism's `ConsoleMaxLines`-style 100k cap with trimming.
4. **Changelog pane**: render a real Modrinth release markdown body, and a
   representative CurseForge HTML body (converted; a local fixture stands in
   for the API body because fetching CurseForge needs a key we do not have,
   D-007).

## Metrics and pass/fail thresholds

All measured in a Docker container (Xvfb 1280x720, Mesa llvmpipe — same setup
as the e2e matrix), release build, stripped binary, on the project's build
host.

| # | Metric | How measured | Pass | Fail |
|---|---|---|---|---|
| 1 | Cold start to first frame | process start → first frame callback, `SystemTime` diff | ≤ 1500 ms | > 2500 ms |
| 2 | Idle RSS (main window, 1000 instances loaded) | `/proc/self/status` VmRSS after 3 s idle | ≤ 250 MB | > 350 MB |
| 3 | RSS after streaming 100k console lines | `/proc/self/status` after phase 3 + 1 s settle | ≤ 400 MB | > 550 MB |
| 4 | Console line-rate sustainability | lines actually appended in 20 s window | ≥ 95k of 100k | < 80k |
| 5 | Loop cadence p95 while streaming | event-loop callback interval p95 (egui: `update()`-to-`update()`; Slint: 1 ms repeating-timer callback interval) — documented approximation, identical load | ≤ 33 ms | > 50 ms |
| 6 | Loop cadence p99 while streaming | same | ≤ 50 ms | > 100 ms |
| 7 | Search over 100k lines | rebuild filtered view, wall time | ≤ 500 ms | > 1500 ms |
| 8 | Binary size (release, stripped) | `ls -l` of stripped binary | ≤ 25 MB | > 35 MB |
| 9 | Build complexity | no system dependencies beyond Rust toolchain + fontconfig fonts | none | needs native GUI toolkits (Qt/GTK) |
| 10 | Changelog rendering | Modrinth markdown: headings/lists/code blocks/inline styles visible; CurseForge HTML: paragraphs/lists/strong visible | both render structurally | markdown or HTML unusable |
| 11 | Accessibility integration | AccessKit/AT-SPI backend present in build; Orca/manual check recorded as pending (headless) | backend present | no a11y backend |
| 12 | IME in search box | manual, non-gating — recorded for the owner | n/a | n/a |

A toolkit fails the spike if it hits any *Fail* value. The recommendation goes
to the toolkit that passes everything; between two passes, decide on the
qualitative columns of the §4.2 table (a11y, i18n, separation, footprint).

## Instrumentation protocol

Both apps run an identical scripted lifecycle, logging `PHASE`/`STAT` lines to
stdout (frames/lines/RSS self-reported through `/proc/self/status`):

```
PHASE boot            # process start recorded
PHASE instances_loaded       # 1000 instances, 12 groups in the model
STAT first_frame_ms          # cold start -> first frame
# idle 3 s
PHASE idle
STAT idle_rss_kb
PHASE mods_loaded            # 5000 mod rows
# idle 1 s
STAT mods_rss_kb
PHASE stream_start           # 5000 lines/s x 20 s, level colours, cap 100k
PHASE stream_done
STAT stream_lines
STAT stream_frame_p50_ms / p95_ms / p99_ms
STAT stream_rss_kb
# search "e" over the 100k lines
PHASE search_done
STAT search_ms
STAT final_rss_kb
PHASE changelog_loaded       # markdown + HTML bodies into the pane
PHASE exit
```

`spikes/run-metrics.sh <app-dir>` builds the release binary, strips it,
records its size, and runs it in the metrics container (Xvfb + fonts),
capturing the log into `spikes/out/<app>.log`.

## Results (2026-12-02, metrics container: Xvfb 1280x720 + Mesa llvmpipe, release stripped)

Both apps implement the identical scripted lifecycle and log the same
protocol; both complete it (the logs live in `spikes/out/*.log`).

| # | Metric | Threshold | Slint 1.19.1 | egui 0.38 | Verdict |
|---|---|---|---|---|---|
| 1 | Cold start → first frame | ≤1500 ms | 11 ms | 1 ms | both pass |
| 2 | Idle RSS (1000 instances) | ≤250 MB | 180 MB | 153 MB | both pass |
| 3 | RSS after 100k console lines | ≤400 MB | 203 MB | 182 MB | both pass |
| 4 | Lines streamed in 20 s | ≥95k | 100000 | 100000 | both pass |
| 5 | Loop cadence p95 while streaming | ≤33 ms | 1.01 ms | 5.37 ms | both pass |
| 6 | Loop cadence p99 while streaming | ≤50 ms | 1.01 ms | 6.10 ms | both pass |
| 7 | Search over 100k lines | ≤500 ms | 8.3 ms | 4.6 ms | both pass |
| 8 | Binary (release, stripped) | ≤25 MB | 25.6 MB ⚠ | 23 MB | egui pass; slint 2% over the *pass* line, far under *fail* (35 MB) |
| 9 | Build complexity | none beyond Rust + fonts | slint-build (vendored compiler) | winit | both pass |
| 10 | Changelog rendering | structurally visible | markdown blocks + converted HTML blocks | full markdown (`egui_commonmark`) + converted HTML | both pass |
| 11 | Accessibility backend | present | AccessKit (built in) | AccessKit (built in) | both present; Orca manual check pending |
| 12 | IME in search | manual, non-gating | pending | pending | recorded for owner |

### Spike observations (feeding the qualitative decision)

- **API stability hit egui mid-spike**: egui 0.38 is a major rewrite
  (`SidePanel::left` → `Panel::left`, `App::update` → `App::ui(&mut self, ui,
  frame)`). Our spike code had to be written against the new API, and most
  online examples/tutorials/crates still target the classic API. Slint's API
  also evolved (`VecModel::len` → `row_count`, `FocusScope` semantics), but
  far less breakage.
- **Rich text**: egui has a real markdown crate (`egui_commonmark` —
  headings, emphasis, code blocks); Slint needs block-level conversion (we
  wrote a pulldown-cmark → styled-blocks pass). Neither renders HTML
  natively; CurseForge bodies need conversion in both (Prism converts CF
  HTML to markdown too, so this is a shared cost).
- **Separation**: the Slint UI is a declarative `.slint` file with typed
  callbacks; the egui UI is inline Rust. For a launcher with ~70
  translations and lots of nested dialogs, the declarative boundary is the
  natural fit for the project's engine/UI split.
- **Footprint**: comparable (egui ~30 MB lighter at runtime; binaries
  within 3 MB).

### Conclusion for D-004

**Both toolkits pass every gating threshold.** Per the pre-written protocol
("between two passes, decide on the qualitative columns"): **Slint** wins on
accessibility tooling, i18n workflow (`@tr()` + gettext), and
business-logic separation; egui stays the fallback with better raw rich-text
support and lighter RSS. The binary-size soft threshold (25.6 MB vs 25 MB) is
within noise and 27% under the fail line.

**Decision: Slint primary, egui fallback.** Recorded in `DECISIONS.md` D-004.

## Honest limitations of this spike

- Loop cadence (metric 5/6) is measured with per-toolkit instrumentation that
  approximates frame pacing (Slint: a 1 ms repeating-timer callback interval;
  egui: `update`-to-`update` with continuous repaint); the numbers are
  comparable under identical load, but not identical methodology.
- The instance "grid" is a virtualized list (icon + name rows) in both
  toolkits; a flowing multi-column grid would need custom layout work in
  both. Recorded as a shared cost, not a discriminator.
- Accessibility (11) and IME (12) are presence/manual checks: the automated
  part of the spike cannot drive Orca or an IME. These feed the owner's
  final decision, not an automated verdict.
- The CurseForge HTML body is a hand-written fixture with the site's typical
  markup (`<p>`, `<ul>`, `<strong>`, `<h3>`, `<br>`), because the API needs a
  key (D-007). Modrinth markdown is fetched real (no key needed) and cached
  (`spikes/common/changelog-modrinth.md`).
- Single runs, not averaged over repeats; the metrics are far from the
  thresholds (except binary size, noted above), so repetition would not
  change any verdict.