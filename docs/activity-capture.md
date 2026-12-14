# Activity capture

On by default with a persistent opt-out (OpenSpec change
`default-capture-and-session-mcp`). Supported on macOS and Windows 10 (1903+) /
Windows 11 (x64) via dedicated platform adapters (`MacActivityPlatform` and
`WinActivityPlatform`); Linux remains an unsupported state where the capture
runtime is disabled and the Activity settings tab is hidden. Text-only recording
of what the user sees and does, kept in an encrypted database (`activity.sqlite3`)
using SQLCipher on both supported platforms. Windows builds require Visual Studio
C++ Build Tools, Strawberry Perl, and NASM on `PATH` for the vendored
OpenSSL/SQLCipher compilation. This doc is the contract for the slices that build
on it (timeline, coding-agent ingestion, day summaries). Terms are in
[CONTEXT.md](../CONTEXT.md#activity-capture); the encryption decision is
[ADR-0057](adr/0057-activity-database-uses-sqlcipher-linked-app-wide.md).

## Where the code lives

| Path | Role |
|---|---|
| `src-tauri/src/activity/mod.rs` | Tauri commands, managed state, `setup` (starts capture and timeline on macOS and Windows), `publish` (frontend event + menu bar) |
| `src-tauri/src/activity/engine.rs` | `CaptureEngine::tick` (every 2 s), `ActivityShared` (state shared with commands and the tray) |
| `src-tauri/src/activity/platform.rs` | `ActivityPlatform` trait: the OS seam (window descriptors, AX/UIA/OCR text, input events, system idle duration, clipboard, disk) |
| `src-tauri/src/activity/macos/` | `MacActivityPlatform`: Accessibility (AX), ScreenCaptureKit + Vision OCR, event tap, system idle duration, pasteboard, TCC permissions |
| `src-tauri/src/activity/windows/` | `WinActivityPlatform`: UI Automation (UIA) tree inspection and text, Windows Graphics Capture (WGC) + `Windows.Media.Ocr`, content-free RawInput, fail-closed clipboard concealment, monitor enumeration, `GetDiskFreeSpaceExW` |
| `src-tauri/src/activity/store.rs` | `ActivityStore`: the only code that opens `activity.sqlite3`; schema, migrations, read/write API, retention, debug export |
| `src-tauri/src/activity/key.rs` | Database key (`ActivityKeyStore` via `keyring`: macOS Keychain or Windows Credential Manager) |
| `src-tauri/src/activity/{filter,schedule,input,redact,settings}.rs` | Exclusions and work hours, tick plan and state machine, input normalizer, clipboard redactor, `activity-settings.json` |
| `src/components/settings/ActivitySettingsSection.tsx`, `src/lib/activity-capture.ts` | Settings → Activity tab and its typed bindings |
| `src-tauri/src/menu_bar.rs` | Menu bar status line and "Pause capture" / "Resume capture" |
| `scripts/build-windows.ps1` | Windows build script verifying Strawberry Perl and NASM on `PATH` for SQLCipher compilation |

Tests: `cargo test --manifest-path src-tauri/Cargo.toml activity` (every Rust
test of the module is under `activity::`), and
`pnpm exec vitest run --configLoader=runner src/test/activity-settings`.

## Lifecycle

On macOS and Windows, `activity::setup` starts the timeline, a capture
thread and an independent progress observer. Other platforms hide Activity
settings and report capture as unsupported. Commands can wake the capture
thread. The two-second poll reconciles permissions, input, focus and health.
Every fifth poll can sample secondary displays, every thirtieth checks free
space, and the first poll and every 1,800th poll run retention. A low disk
state is checked again each poll. An opted-out installation opens no new
store for capture. A separately enabled coding-agent source can still need it.

On macOS, workspace activation, sleep, session and screen lock notifications
feed the same queue as foreground WinEvents and session notifications on
Windows. Callbacks enqueue only event type, process/window identity where
available, wall time, monotonic time, sequence and settings generation.
The queue holds 128 entries. It sorts by monotonic time and sequence.
An older unlock cannot override a newer lock. Late, lost or unverifiable
transitions discard buffered input and flag reduced quality. The next poll
reconciles current focus. Duplicate focus events coalesce. A verified
change records a boundary frame immediately without extracting text or
running OCR. A boundary frame carries no evidence of content coverage.

### Levels and consent

The default is `intelligent` with `allowContinuity` false. On macOS, either
missing Accessibility or missing Screen Recording blocks all levels unless
the person explicitly allows a lower level. Input Monitoring is optional.
Windows reports granted desktop capabilities without showing macOS prompts.
The effective level never exceeds the saved choice.

- `basic` records app identity, time and system idle duration. A browser
  without a verifiable current document and privacy state is excluded.
- `contextual` also permits the title, an explicitly exposed local document
  reference, and an HTTP(S) link stripped of credentials, query and fragment.
  It requires Accessibility on macOS. No filesystem scan guesses a project.
- `intelligent` also permits accessibility text, local OCR, optional input,
  clipboard and secondary windows. Losing Screen Recording caps capture at
  contextual with consent. Losing Accessibility caps it at basic.

The capture switch, manual or scheduled pause, lock, low space, protected
video, unavailable database and exclusions all prevent prohibited writes.
A 15-minute pause is in memory. Expiry releases only that timed pause and
runs the gates again. It cannot shorten an existing indefinite pause.
The Activity menu opens the Activity settings pane for recovery.

### Diagnostics and recovery

`health.rs` records adjacent observations with matching source, reason,
effective level, content and quality as one interval. Migration 7 adds
`capture_intervals` with UTC millisecond endpoints and observed clock, plus
`frame_documents` linked to its frame by cascading deletion. Both use the
existing SQLCipher store. Health rows never contain app or window names.
Migration history and schema changes commit together. No preferences
upgrade is required. Retention clips old diagnostics to the existing horizon.

`lastTickAt` is the completed poll time, even for a poll that stored no frame.
`lastStoredAt` advances on a committed foreground frame. `lastFrameAt` is
its compatibility alias. `processedThrough` is the persisted timeline cursor.
A frame, permitted events, optional secondary frames and health update share
a transaction. The observer uses monotonic time independently of SQL. It
reports a stall after 60 seconds without expected progress while awake.
The app sends status to Today, Activity settings and the tray. The existing
notification queue handles opt-out and quiet hours, with one notice per
incident and rearming after recovery.

Transient store failures retry after 2, 5, 15, then 60 seconds per attempt.
Manual retry rechecks access to the same database. Neither retry replaces
a key or database. Failed samples are discarded. On restart any unobserved
stretch since the previous confirmation is unknown. Today's local coverage
uses confirmed durations since local midnight over elapsed eligible time.
Known opt-out, scheduled/manual pauses, protected windows, exclusions and
locks are removed. Unknown time and failures remain eligible. Content
requires extracted text. Zero eligible time has no percentage.

## Privacy rules (enforced before anything is read or written)

- **Window identity:**
  - On macOS, `bundle_id` or `NSRunningApplication.localizedName`.
  - On Windows, `resolve_identity` (`src-tauri/src/activity/windows/window.rs`)
    resolves `(app_name, bundle_id)` from the executable path, `FileDescription`
    version info (fallback to file stem without extension for `app_name`), and
    optional AppUserModelID (AUMID). The `bundle_id` is the AUMID for packaged
    apps (UWP/MSIX), or the lowercase normalized executable name (e.g. `chrome.exe`)
    otherwise. Executable paths are cached in a bounded in-process cache (up to
    256 entries) with fallbacks to `App Paths` registry keys (HKLM/HKCU) and
    `SearchPathW`, without ever executing files.
- **Text only.** Accessibility text first:
  - On macOS, `AXManualAccessibility`/`AXEnhancedUserInterface` is set once per
    process for Chromium/Electron apps. Window chrome (toolbars, menus, buttons,
    images, scroll bars) is not counted as text.
  - On Windows, UI Automation (UIA) tree extraction runs in a dedicated
    multithreaded COM apartment (`COINIT_MULTITHREADED` / MTA) using lazy
    `IUIAutomationTreeWalker` navigation. Window chrome (toolbars, menus,
    buttons, scroll bars) is skipped. Password elements (`is_password()`) and
    their entire subtrees are skipped unconditionally during traversal.
    Offscreen nodes and nodes whose visibility cannot be determined are also
    pruned before reading text or visiting children, including hidden browser
    documents, so an allowed document cannot carry text from another tab.
  - When the content has fewer than 20 non-whitespace characters, Clovy falls
    back to local in-memory OCR on exactly that window:
    - On macOS, Apple Vision OCR on an in-memory ScreenCaptureKit image
      (`ocr.rs` calls ScreenCaptureKit and Vision through objc2).
    - On Windows, Windows Graphics Capture (WGC) item (`IGraphicsCaptureItemInterop`
      from HWND) and local on-device `Windows.Media.Ocr` (`OcrEngine`). Captures
      at native size; if dimensions exceed `OcrEngine::MaxImageDimension`
      (typically 2600 px), proportionally downscales the BGRA `SoftwareBitmap`
      in CPU RAM (`compute_scaled_dimensions` / `resize_software_bitmap` in
      `src-tauri/src/activity/windows/ocr.rs`) before recognition, preserving
      the entire aspect ratio without intermediate image encoding or disk I/O.
  - No image is encoded or written anywhere on either platform.
  - On Windows, native in-flight operations (`PendingCapture::Copy` surface
    copy lease or `PendingCapture::Recognition` OCR) are bounded to at most one
    per platform adapter until cancellation completes. A timed-out native
    operation is canceled and retained until terminal state (`Completed`,
    `Canceled`, or `Error`), reaped by subsequent ticks so uncompleted GPU
    surface copies are never dropped unsafely.
- **Bounded ticks.**
  - On macOS, every AX element gets a 0.25 s messaging timeout (the system
    default is 6 s); the private-badge walk is capped at 150 ms, the URL walk
    at 250 ms, the text walk at 300 ms / 3,000 nodes / 20k characters, and each
    ScreenCaptureKit completion at 2 s. A window that is still building its
    tree cannot stall capture.
  - On Windows, the UIA description walk (URL and private detection) checks a
    250 ms deadline, 200-node budget, and depth 40. A URL must be an explicit
    HTTP(S) URI from one visible Document's LegacyIAccessible metadata with
    document role. Editable address bars are not identity; missing, ambiguous,
    or incompletely inspected document metadata leaves the URL unknown.
    Document names, text, and descendants are skipped during description to
    prevent in-page URL/private spoofing. UIA text
    extraction checks a 250 ms deadline, 3,000 nodes, depth 40, and 20,000
    characters. Password subtrees are skipped unconditionally. UIA provider
    calls have configured 250 ms timeouts. WGC frame capture and OCR share a
    2 s work deadline; an unfinished native operation is canceled and retained
    until terminal state. These budgets are not a hard latency guarantee for
    synchronous native API calls.
- **Exclusions** (`filter::skip_reason`): Clovy's own windows (own pid or a
  `dev.guilhermexp.clovy*` bundle id), ignored apps
  (exact, case-insensitive name or bundle
  id/executable), private/incognito windows (no OCR fallback either), URLs
  whose host is an ignored domain or one of its subdomains, and browser
  windows whose current document URL cannot be verified (Chromium builds its
  accessibility tree a moment after Clovy first asks). An excluded window has its
  title and URL read to decide, but no window text is extracted, no frame is
  stored, and the tick's input and clipboard are discarded.
- **Private windows** are recognized by title markers (Chrome "Incognito" /
  pt-BR "Modo anônimo", Firefox "Private Browsing" / pt-BR "Navegação
  privativa", Safari "Private Browsing", Edge "InPrivate", and es/fr/de
  variants) or by an incognito/private badge in the first levels of the
  window's accessibility / UIA tree. The check runs for every app the one
  browser predicate (`filter::is_browser`: known bundle ids or a browser name
  as a whole word) accepts. False positives only drop frames.
- **Revalidation.** Every eligible window is checked again before commit.
  Permissions, settings generation, pause and focus are rechecked and the sample is dropped unless the same window still shows
  the same URL and is still capturable (a navigation to an ignored domain, a
  tab turning private, or an unknown re-read all discard it). Secondary frames
  follow the same rule.
- **Secondary displays** (setting `secondaryMonitors`, off by default):
  when enabled, captured every 5th tick (~10 s).
  - On macOS, `CGDirectDisplayCopyWindowList`.
  - On Windows, `secondary_windows` (`src-tauri/src/activity/windows/window.rs`)
    enumerates physical non-primary display monitors via `EnumDisplayMonitors`
    (filtering out `is_primary`) and topmost top-level visible non-iconic
    windows in Z-order (`EnumWindows`). Windows must not be tool windows
    (`WS_EX_TOOLWINDOW`), must have valid non-empty geometry, must belong to
    non-Clovy pids, and the currently focused window (`focused_hwnd` from
    `GetForegroundWindow`) is explicitly excluded so it is never captured twice.
- **Protected video** (setting, on by default): a known DRM streaming app or
  site focused pauses capture with reason `protected_video`; such windows on
  secondary displays are skipped.
- **Work hours** (setting): outside the configured local days/times capture
  pauses with reason `work_hours`. An end at or before the start spans midnight
  and belongs to the start day.
- **Low disk**: below 1 GiB free capture pauses (`low_disk`) and resumes above
  2 GiB.
  - On macOS, checked via `statvfs`.
  - On Windows, checked via `GetDiskFreeSpaceExW` in
    `src-tauri/src/activity/windows/disk.rs` on the volume holding the database
    path (falling back to parent directory).
- **Input** carries no content:
  - On macOS, the event tap reads only event types (click, key-down); the
    normalizer drops any characters reported.
  - On Windows, Raw Input (`RegisterRawInputDevices` with `RIDEV_INPUTSINK` in
    `src-tauri/src/activity/windows/input.rs`) monitors keyboard and mouse events
    passively via a dedicated message-only window (`HWND_MESSAGE`). Checks flags
    only: keyboard events check only `(flags & RI_KEY_BREAK) == 0` for key-down,
    never inspecting virtual keys, scancodes, or characters (`characters: None`);
    mouse events check only `RI_MOUSE_*_BUTTON_DOWN` button flags, never
    inspecting cursor coordinates or motion deltas. Events are buffered in a
    bounded queue (up to 10,000 events) and drained on tick. Normalizer drops
    any characters reported.
  - Clicks, keys, and clipboard changes are buffered between ticks without their
    source window, so they are stored only when the same capturable window and
    URL were focused at both ends of the 2 s interval; any switch in between
    discards that interval's input (the app switch itself is still recorded).
- **Clipboard** text is redacted (`redact.rs`: private keys, `password=` /
  `password = value` / `"token": value` assignments, bearer values, provider
  token prefixes, JWTs, card numbers, high-entropy strings) and truncated to
  1000 characters.
  - Concealment markers are checked before plaintext read (fail-closed):
    - On macOS, pasteboards marked concealed (`org.nspasteboard.ConcealedType`),
      transient (`org.nspasteboard.TransientType`), or auto-generated are skipped.
    - On Windows, checks registered clipboard formats
      `ExcludeClipboardContentFromMonitorProcessing` and
      `CanIncludeInClipboardHistory` *before* requesting `CF_UNICODETEXT`
      (`read_clipboard_content_with` in `src-tauri/src/activity/windows/clipboard.rs`).
      If exclusion format is present or history format is present with value 0,
      clipboard text reading is skipped entirely (fail-closed, text reader is
      never called), preventing passwords and tokens from ever entering memory.
      Sequence numbers (`GetClipboardSequenceNumber`) track changes across ticks.
      A single worker, attached to the capture caller's desktop, owns
      `OpenClipboard`, native reads and `CloseClipboard`. The capture thread
      waits at most 50 ms per call; an unfinished read remains single-flight
      and quarantined until it terminates. Expired reads never deliver text
      later. A replacement noticed before any read remains eligible for a
      fresh epoch; a snapshot already read by an expired request is suppressed.
      Dropping the adapter does not join a blocked native read. A busy
      clipboard is retried only on a later tick.
      Native delayed-render regressions run in child processes with private
      window stations/desktops and never use the console clipboard.
- **Tempo desde a última entrada do sistema.** Cada quadro da janela em foco
  registra `input_idle_ms`, uma duração em milissegundos amostrada no tick,
  junto da janela. No macOS, `ActivityPlatform::system_idle_ms()` consulta
  `CGEventSourceSecondsSinceLastEventType(kCGEventSourceStateHIDSystemState,
  kCGAnyInputEventType)`. No Windows, consulta `GetLastInputInfo` e
  `GetTickCount`, subtraindo os contadores de 32 bits com `wrapping_sub` antes
  de converter para `u64`, inclusive quando o relógio circula após 49,7 dias.
  A consulta não instala um tap, não pede permissão e independe do switch
  `inputEvents`, do tap de cliques/teclas ou do Raw Input. Não registra tipo,
  posição nem conteúdo da entrada. Se a plataforma não informar o dado, o
  quadro guarda `NULL`. Quadros de monitores secundários continuam sendo
  apenas contexto e não recebem esse sinal.
- **Pause control.** "Pause capture" / "Resume capture" (settings and menu
  bar) act on the manual pause only; an automatic pause (work hours, low disk,
  protected video) shows "Pause capture" and resumes on its own.

### Optional simultaneous observations

`windowVisibility` and `audioActivity` default to false. On an eligible
foreground cycle the collector can poll window state once per 10 seconds
and the input and output activity of processes on each regular tick. Focus
notifications do not start extra audio polls. These observations have no
effect on recording, session length, interaction, or meeting detection.

| Signal | macOS | Windows |
| --- | --- | --- |
| Visibility | Layer-zero Core Graphics windows and their on-screen flag, with Screen Recording permission | Top-level windows and minimized state |
| Output and microphone | Read-only Core Audio process properties for running output and input | Active WASAPI sessions across available render and capture endpoints |

These are operating system states. An active output session can be silent,
and a visible window can be covered. Device absence, an unsupported property,
or an unresolved process yields `unavailable`. An available device with no
active session yields `inactive`. The sampler never opens audio streams,
requests microphone access, or calls the recorder. A microphone in use for
dictation conveys no information about a meeting.

The adapter resolves process identifiers in memory. It drops browsers when
tab privacy cannot be established, excluded apps, private windows, the
collector itself, and lock windows. Multiple windows of one identity collapse
to one observation per signal, with a visible window taking precedence.
A disallowed window blocks attribution to its process. Changes to consent
invalidate pending observations. The foreground transaction rechecks policy
and permissions before committing. Reads also apply the current switches and
app exclusions.

Migration 8 adds `parallel_intervals` with an ID, UTC start and end in
milliseconds, app name and bundle ID, signal and state. Anonymous states
carry empty identity fields. A single sample is a point. Successive samples
can extend the same state within one uninterrupted observation period.
Pruning applies the activity retention cutoff. No title, URL, PID, audio
samples or transcription enter this table.

## Database

`activity.sqlite3` in the app data dir. Debug builds use the compiled app
identifier with a `-dev` suffix (normally `dev.guilhermexp.clovy-dev`; proof
builds use a run-owned identifier). SQLCipher uses a random 32-byte raw key
in the system credential vault:
- On macOS, Keychain service `dev.guilhermexp.clovy.activity-db`
  (`dev.guilhermexp.clovy-dev.activity-db` in debug builds), account `sqlcipher-key`.
- On Windows, Windows Credential Manager via `keyring` with identical service
  names (`dev.guilhermexp.clovy.activity-db` canonical,
  `dev.guilhermexp.clovy-dev.activity-db` dev) and user `sqlcipher-key`.

WAL mode, `auto_vacuum = INCREMENTAL`. A file without its key is unreadable
("file is not a database"). Windows builds require Strawberry Perl and NASM on
`PATH` for compiling vendored OpenSSL and SQLCipher (`libsqlite3-sys` feature
`bundled-sqlcipher-vendored-openssl`).

Lost key: if the file exists but the key is missing or wrong, the store
returns `KeyMissing`/`KeyRejected`, capture shows `keyMissing`, and nothing is
deleted or rekeyed until the user confirms "Recreate database"
(`activity_recreate_database`), which deletes the file and its WAL and starts
empty with a new key.

Timestamps are RFC 3339 UTC with microseconds and `Z`
(`2026-10-04T17:43:10.123456Z`), so SQL string comparison is chronological.

### Schema (migration 1, `activity_capture`)

Migrations are an append-only catalog in `store.rs` (`MIGRATIONS`), recorded in
`schema_migrations(version, name, applied_at)`; a database from a newer build
refuses to open (`NewerSchema`). Add a version; never edit one.

| Table | Columns | Notes |
|---|---|---|
| `frame_texts` | `id`, `hash` (sha256 hex, unique), `text` | Deduplicated text bodies; consecutive ticks of an unchanged window share a row |
| `frames` | `id` (AUTOINCREMENT, never reused), `captured_at`, `app_name`, `bundle_id`, `window_title`, `browser_url`, `text_source` (`accessibility`/`ocr`/`none`), `text_id` → `frame_texts`, `input_idle_ms` (migration 6, nullable) | One row per eligible poll or verified foreground change; the timeline's input |
| `secondary_frames` | `id`, `captured_at`, `display_id`, `app_name`, `bundle_id`, `window_title`, `browser_url`, `text_source`, `text_id` | ~10 s context samples of other displays; never part of a session |
| `input_events` | `id`, `occurred_at`, `kind` (`click`/`key`/`app_switch`/`window_focus`/`clipboard`), `app_name`, `count`, `clipboard_text` | Clicks/keys coalesced per tick (`count`); `CHECK (kind = 'clipboard' OR clipboard_text IS NULL)` |
| `pauses` | `id`, `started_at`, `ended_at` (NULL while open), `reason` (`manual`/`work_hours`/`low_disk`/`protected_video`) | Pauses left open by a crash are closed at the next start |
| `processing_cursor` | `consumer` (PK), `last_frame_id`, `last_frame_at`, `updated_at` | Per-consumer high-water mark; `timeline` is the one retention honors |

Migration 2 (`activity_timeline`) adds the timeline's tables; see
[activity-timeline.md](activity-timeline.md#schema-migration-2-activity_timeline).
Migration 3 (`coding_agent_blocks`) belongs to coding-agent ingestion; see
[coding-agent-sessions.md](coding-agent-sessions.md#database-migration-3-coding_agent_blocks).
Migration 4 (`day_intelligence`) adds hour reports, workstreams, and day
summaries; see [day-intelligence.md](day-intelligence.md#schema-migration-4-day_intelligence).

A migração 6 (`frame_input_idle`) acrescenta `frames.input_idle_ms INTEGER
NULL`, sem backfill. Quadros antigos permanecem sem o sinal, preservando a
classificação anterior ao reconstruir a linha do tempo. `frames_after` e o
export de depuração incluem o valor como `inputIdleMs`.

### Rust API (`crate::activity::store::ActivityStore`)

Get the open store from the managed `ActivityState` runtime
(`ActivityShared::store()`); it is `None` while capture was never enabled or the
key is missing. All methods are async and safe to call concurrently with
capture (a four-connection WAL pool).

Closing uses `db::close_sqlite_pool` to drain until the live connection count
is zero, including asynchronous returns and native worker shutdown. SQLx 0.8's
semaphore close can finish before those resources have gone away. This matters
on Windows, where an open SQLite handle prevents a confirmed database reset;
the barrier waits for resources rather than retrying file deletion.

| Method | Use |
|---|---|
| `frames_after(after_id, limit)` | Timeline ETL read path, oldest first, text joined |
| `processing_cursor(consumer)` / `advance_processing_cursor(consumer, last_frame_id, last_frame_at)` | Read and move the cursor; never moves backwards. Use `TIMELINE_CONSUMER` for the timeline |
| `secondary_frames_between(from, to)`, `input_events_between(from, to)`, `pauses_between(from, to)` | Context, signals, and pause records for a time range (`pauses_between` includes a still-open pause) |
| `latest_frame_at()` | Newest frame time |
| `sweep(now, settings)` | Retention (the engine calls it hourly) |
| `debug_export(dir, now, limit, settings, valid)` | Readable JSON for verification (debug builds only, via the command) |

Writes (`insert_frame`, `insert_secondary_frame`, `insert_input_events`,
`open_pause`, `close_pause`) belong to the engine.

### Retention

The raw period is `retentionDays`, from 1 to 365 days, initially 30.
Before the first independent choice, structured activity, daily summaries,
monthly summaries and project memory each inherit the installation’s existing
period. Changing the raw period freezes the other inherited values. Both
new and upgraded installations must opt in to longer periods.

| Stored choice | Meaning |
| --- | --- |
| `structuredRetention` | Days or `months12` |
| `dailyRetention` | Days, `months12` or `months24` |
| `monthlyRetention` and `projectRetention` | The same finite options, plus explicit `untilDeleted` |

Months use calendar subtraction in UTC with end-of-month clamping. Every
read also enforces the saved floor for its layer. Extending a period keeps
the prior cutoff, even if cleanup is behind. A session that began before
either the raw or structured cutoff can contribute time only. It cannot
supply an app, title, URL, search hit, excerpt, rule sample or evidence
detail. A retained total carries `originExpired`. The encrypted version 11
schema keeps only interval bounds and a policy digest in `retained_spans`.
Daily and monthly reads apply their own cutoffs to those intervals.

Settings previews count affected records under the current and proposed
policies. Cancel discards the preview. A reduction requires its matching
token and a fresh impact check. The native writer serializes the change
with other settings updates and preserves unknown fields. The renderer
clears open results on invalidation. The activity management tool cannot
shorten a period without this review.

Cleanup commits bounded batches, then yields. A later pass or restart can
continue from the remaining rows. Only frames at or below the timeline
processing cursor may be removed. While older frames are pending, the
cursor time also protects corresponding secondary samples and input.
The read cutoff applies throughout that delay. The sweep removes unused
text, FTS entries, window details, expired edits and generated text, and
runs incremental vacuum after changes. No sweep advances the cursor.

An explicit interval erasure uses the revision-checked activity edit
transaction. It records the excluded interval, removes overlapping evidence
and dependent facts, discards the affected days’ derived text and rejects
old previews. A partial overlap preserves only the time outside the cut.
Earlier rule revisions cannot restore deleted content. See
[Project history](day-intelligence.md#project-history) for the memory index.

## Settings (`activity-settings.json`, app config dir)

`captureLevel` defaults to `intelligent` and `allowContinuity` defaults to
false. `captureFields` independently controls `title`, `url`, `document`,
`text`, `ocr` and `clipboard`. Document reference is opt-in. OCR also
requires text. Saving merges changed leaves into the complete settings
document before atomic replacement, preserving unrelated and unknown fields.
The MCP switch and `defaultsVersion` retain their existing owners.
See [optional simultaneous observations](#optional-simultaneous-observations)
for the two state-only switches. `inactivityMinutes` defaults to 5, with
a range of 1 to 60 for the [presence estimate](activity-timeline.md#period-report).

`enabled` (true), `secondaryMonitors` (false), `inputEvents` (true),
`pauseOnProtectedVideo` (true), `ignoredApps`, `ignoredDomains` (bare hosts,
normalized on save), `workHours` `{enabled: false, days: [1..5] (ISO), start:
"09:00", end: "18:00"}`, `retentionDays` (30), `codingAgents` (every source
off; see [coding-agent-sessions.md](coding-agent-sessions.md)), for day
intelligence `daySummary` `{time: "18:00"}` and `notifications` `{enabled:
true, quietHours: {enabled: false, start: "22:00", end: "08:00"}}`, and
`mcpServer` (true; the Clovy MCP server switch, changed only by
`mcp_server_set_enabled` from Settings → MCP; `activity_save_settings` keeps
the stored value, see [mcp-server.md](mcp-server.md)), and `defaultsVersion`
(internal; `activity_save_settings` keeps the stored value). Fields missing
from the file load their defaults, so a new profile starts with capture and
the MCP server on; malformed files load defaults. Manual pause is in memory
only: a restart resumes capture.

Defaults upgrade: a file without `defaultsVersion` was saved before capture
and the MCP server became default-on, when `false` could not be told apart
from an explicit opt-out. `settings::load_at_startup` turns both on once for
such a file (owner decision, 2026-10-07), keeps every other choice, sets
`defaultsVersion` to 1, and saves. From then on `false` is the user's choice
and no start changes it. If that save fails (reported on the process's
stderr), the app runs with the upgraded settings in memory while the file
keeps the old content, so the upgrade is repeated at the next start until a
save succeeds. The first successful save from either switch (Settings,
Activity or Settings → MCP) writes the marker together with the user's
choice, so a saved opt-out is never undone by the upgrade. A save that fails
returns `activity_settings_save_failed` and changes nothing, in memory or on
disk. By default, missing macOS permissions block capture (`needsPermissions`), whereas
on Windows standard desktop user permissions report `granted`. On Linux and
unsupported systems capture is disabled.

## Compare a Trace 0.2.1 export

In Settings > Activity, choose a CSV file, enter the device that produced it
and check the IANA time zone and local start and end times. Clovy only reads
the selected bytes. It never starts Trace, searches for a database, follows
paths in the file or watches for changes. Comparison needs an open activity
store and enabled, unpaused capture. The export carries no proof of device
ownership or user interaction.

Use UTF-8 (optional BOM), at most 8 MiB and 100,000 records after this exact
header. A synthetic record illustrates the quoting.

```csv
start,end,seconds,app,bundle_id,title,path,url,tags
2026-12-13T23:55:00Z,2026-12-14T00:10:00Z,900,"Código, IDE",dev.code,"A ""β""
B",/tmp/synthetic,,"A,B"
```

Quoted fields can contain commas, doubled quotes and line breaks. A malformed
header, NUL, field overflow or broken quotation rejects the file. Each row
needs nine columns, RFC 3339 instants with a known offset (Z is valid), an
increasing interval and a finite positive duration within one second of the
elapsed time. The endpoints determine the duration. Bad rows count as errors.
A missing or repeated local time at a daylight saving transition makes the
selected bounds invalid. Comparisons use UTC milliseconds in the half-open
period, clipped at the live retention floor and the current instant.

The preview counts skipped rows without echoing their fields. It withholds
ambiguous identities, missing or unavailable titles, private markers,
browsers, URLs, protected video and excluded apps. The format has no reliable
public-tab indicator. For each normalized bundle ID, Clovy compares seconds
with the same or a different local app only where both have evidence.
Identical interval and bundle pairs count as duplicates. Overlapping records
count once for the overlap duration. Conflicting apps and withheld intervals
cannot supply missing time. The preview uses a read transaction and keeps the
draft in memory. Cancel or Escape discards it without saving a batch.

On confirmation, `activity_trace` recomputes the plan in a single write
transaction and checks profile, settings and eligibility again. Recheck a
stale selection before adding time. Only unknown time can be added. Local
evidence, corrections, pauses, disabled capture, protected gaps, the saved
work schedule, exclusions, expiration, permanent removals and prior imports
take precedence. Repeating an import adds zero for the same intervals.

Encrypted schema version 12 stores the batch ID, source, selected period,
installation-specific digests of device and app identities, and accepted
intervals. It discards the CSV and contextual fields. Like screen activity,
coverage belongs to the installation. Today and reports distinguish
`importedOnlyMs` from local coverage and show their union as combined
coverage. Ten local minutes and five eligible external minutes give fifteen
combined minutes. These intervals create no sessions, interaction evidence,
search documents or project labels. Current local evidence and policy apply
again at read time. Undo removes just the selected batch and its intervals.
Coverage is derived on read, and outstanding report cursors must restart
after batch changes. Retention sweeps and permanent deletion also remove
imported time.

## Commands and event (frontend contract)

| Command | Request | Returns |
|---|---|---|
| `activity_status` | none | status DTO |
| `activity_retention_preview` | `{ request: { settings } }` | `{ affected, reduced, token }` |
| `activity_save_settings` | `{ request: { settings, token? } }` | status DTO |
| `activity_set_paused` | `{ request: { paused, minutes?: 15 } }` | status DTO |
| `activity_retry_capture` | none | status DTO |
| `activity_request_permission` | `{ request: { permission: "accessibility" \| "screenRecording" \| "inputMonitoring" } }` | status DTO; prompts TCC on macOS, no-op returning `granted` on Windows |
| `activity_recreate_database` | none | status DTO |
| `activity_debug_export` | none | `{ path, frames, secondaryFrames, inputEvents, pauses, codingAgentBlocks }`; errors in release builds |
| `open_privacy_settings` | pane `"inputMonitoring"` added (`Privacy_ListenEvent`) | void; opens macOS Privacy & Security, no-op on Windows |

Status DTO: `{ supported, settings, state: { kind: "off" | "active" |
"locked" | "paused" (reason) | "needsPermissions" (missing) | "keyMissing" | "error"
(message) }, permissions: { accessibility, screenRecording, inputMonitoring:
"granted" | "denied" | "notDetermined" | "unsupported" }, manualPause,
lastFrameAt, pauseUntil, lastTickAt, lastStoredAt, processedThrough,
effectiveLevel, reason, reducedQuality, coverage, debugExportAvailable }`. Types live in `src/lib/activity-capture.ts`.

## Debug export

`activity_debug_export` (development builds only; the Activity tab shows the
button only when `debugExportAvailable`) writes
`<data dir>/activity-debug-exports/activity-debug-export-<UTC>.json` (mode 0600)
with up to 500 recent authorized frames, eligible secondary samples,
input events, pauses, enabled coding-agent blocks, filtered timeline sessions
and gaps, the cursor and schema version. It excludes keys, transcripts,
resumable ETL state, model inputs and stored narratives. Tests check the
export before and after source expiry while expired rows are still on disk.
