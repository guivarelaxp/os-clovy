# Dictation

How one **dictation take** goes from the shortcut to pasted text, and what
keeps it quick. Names follow [CONTEXT.md](../CONTEXT.md); the decisions are
[ADR-0014](adr/0014-pinned-dictation-paste-target.md) (pinned paste target),
[ADR-0049](adr/0049-cancelled-dictation-takes-never-deliver.md) (cancelled
takes never deliver), and
[ADR-0065](adr/0065-dictation-calls-the-users-own-provider-directly.md)
(direct calls with the user's own key). The latency work is the openspec change
`ditado-rapido`.

## Path of a take

1. **Shortcut.** The dictation helper (`src-tauri/native/mac-dictation-helper/main.swift`
   on macOS) reports `shortcut_key_down`; `ShortcutActivationController` in
   `src-tauri/src/dictation.rs` answers `start_listening` with a take id. The
   same key-down also rewarms the network route when it has been idle for a
   minute (`warm_dictation_route_if_idle` in the Groq provider). On macOS,
   accepting that start fixes the take's paste target before microphone
   permission or recorder setup: the exact app plus its focused AX window
   and field when available. Capture uses a shared 50 ms AX query budget,
   with at most 20 ms per message, and otherwise keeps the app alone.
2. **Capture.** The helper starts recording at once: microphone permission is
   only requested when it is not already granted, and the recorder for the
   next take is prepared after each take and at launch. On macOS the start
   cue plays after capture starts, and all captured audio is kept.
   `listening_started` follows the key-down.
3. **Stop.** A normal macOS stop waits only as needed for the recorder to
   capture 500 ms of audio. It then closes capture and plays the stop cue.
   The helper prepares the complete finalized file and emits
   `recording_ready` with the file path, duration and peak meter level.
   Cancellation discards the take immediately, including during the wait
   or conversion. The start-time target remains pinned through finalization.
   Candidate app changes remain available for the next take. See [Recording
   cues and file preparation](#recording-cues-and-file-preparation).
4. **Transcription.** The admitted take keeps its provider and model from
   Settings > Models > Audio transcription. Groq sends the canonical audio
   part with `temperature=0`, `response_format=verbose_json`, the short
   dictionary prompt and the optional transcription language hint.
   Groq defaults to `whisper-large-v3` for fresh or missing selections.
   Saved `whisper-large-v3` and `whisper-large-v3-turbo` selections remain
   valid globally and in data partition overrides. OpenRouter uses its audio
   transcription endpoint with `response_format=json`, the dictionary hint
   and the language, and sends a single request. Each remote route uses its
   own configured credential and surfaces key and transport errors in the HUD.
   The selected Local model receives the audio and language hint in the offline helper.
   [Audio pipeline](audio-pipeline.md#audio-transcription-engines)
5. **No speech.** A take under 0.5 s of audio (`audioDurationSeconds` in
   `recording_ready`) is not uploaded. On the direct Groq route the request
   asks for `verbose_json`. A successful response must contain a text string
   or a segment list. Clovy drops a segment only if its valid
   `no_speech_prob` is above 0.6 and its finite `avg_logprob` is at or below
   -1.0. Missing or invalid scores leave the text eligible. With no nonblank
   segment dropped, Clovy uses Groq's complete text when present and trims
   only its outer whitespace. If the complete text is blank or a nonblank
   segment was dropped, Clovy joins the surviving segments. If all original
   segments exactly reproduce the complete text after outer trim, Clovy
   concatenates originally adjacent survivors as supplied. A discarded
   segment creates a new boundary where a separator may be needed.
   Otherwise, it adds separators at word boundaries as needed. Both paths preserve line breaks carried
   by segments made up of whitespace. If every nonblank segment was dropped,
   the result is empty. A transcript with no letters or digits left
   (empty or only punctuation) ends the take with `no_speech` and nothing is
   pasted. The meter level is only logged.
6. **Cleanup** (optional, off by default). Off, the pasted text is the
   model's transcript with its outer whitespace trimmed. Clovy makes no
   cleanup request and applies no output style. With **Clean up dictation text**
   on in Settings > Models or Settings > Dictation > Style, Clovy sends the
   transcript to the selected cleanup model in one or more OpenRouter chat
   completions (`dictate_cleanup`) using the user's key. A missing key returns
   `openrouter_api_key_missing` without a request. Transcripts above 800 bytes are split at word
   boundaries and up to four chunks are cleaned at once, then rejoined in
   order. At chunk edges, Clovy trims spaces and tabs and preserves line
   breaks when joining. After successful cleanup, the local filler filter
   runs only when Groq reports English (`en`, `english`, or a simple region
   tag such as `en-US`, `en-GB`, or `en-001`). Local transcription returns
   the language hint supplied with the request. When the filter does not run,
   Clovy preserves the model's words and whitespace inside each chunk and
   trims the outside of the result.
   A failure, timeout, missing key, or a complete cleanup result without letters or
   digits uses the whole original transcript with its outer whitespace
   trimmed. Clovy also falls back when it rejects a cleanup response,
   including when the existing instruction-response check finds a preamble
   in a normalized copy. If any chunk fails, fallback uses the whole original.
   The raw transcript still goes through the existing validity and
   low-speech quarantine checks. The HUD says
   "Pasting into {app} without cleanup" and identifies a missing key when
   applicable. The output style (standard, casual, formal) applies to cleanup.
7. **Paste.** The helper writes the text to the clipboard and posts Cmd+V into
   the pinned target. On macOS the helper appends one trailing space for
   automatic paste. It activates the target app, raises the captured
   window and makes it main, then tries to focus the captured field. App
   activation still polls every 20 ms for up to 1 s with the existing 180 ms
   settle delay. Window restoration and verification use that same deadline,
   without a new activation budget. After preparing the key events, the
   helper checks the original AX window, frontmost app and deadline again.
   If the helper lacks macOS Accessibility, it leaves the transcript on the
   clipboard and shows `accessibility_permission_missing`. Paste it manually
   and use **Grant access** in Clovy or **Manage** in Settings > General. The
   explicit action asks the helper to register with macOS and opens Privacy &
   Security > Accessibility. Enable **Clovy Dictation Helper** there. The
   activity capture permission belongs to the Clovy app.
   A closed or unrestorable window shows `paste_target_unavailable`. Select
   a field and paste the text from the clipboard. Field focus is best effort:
   if the original window is valid but its field refuses focus, paste stays
   in that window and `dictation_focus_restore` records the failure. Without
   a captured AX window, delivery keeps the start-time app-only fallback.

The macOS destination is owned by the take id and passed explicitly through
the recorder's start reset. Cancel, rejected start, no-speech discard and
delivery clear it. An asynchronous paste retains its own snapshot, so a reset
cannot redirect it to the next take. No part of this changes Control+V, which
continues to use the current focus. Clipboard restoration still runs 700 ms
after the automatic shortcut. The final check and WindowServer delivery are
not atomic; event submission does not prove which field consumed the text.

The dictation history stores the target bundle identifier captured at
`recording_ready`, when available, with both ordinary and low-speech recovery
entries. Older entries and platforms without a target identifier keep it null.
History displays the installed app icon when available and the microphone
otherwise.

## History retention by profile

Settings > Dictation shows the earliest searchable time for this profile.
An existing or new profile starts at seven days. Users may choose 30 or
90 days. Schema version 59 stores the choice, revision and lower time
bound in `dictation_retention`. A missing row has the seven-day default.

`db::repositories::dictation_window` takes the later of the rolling cutoff
and the saved lower bound. A change preserves the stricter of the old and
new cutoffs, so extending the period cannot restore expired rows. The
`dictation_retention` command returns the affected count and a token for
review. Cancelling leaves both settings and history intact. Confirmation
rechecks the profile, revision and impact under the writer lock. Older
rows become inaccessible immediately. Cleanup deletes expired rows in
batches and recomputes the cutoff independently for each partition.

History, search, counts, deletion, day panels, MCP list and ID reads
(including text continuations) use that window before returning data.
The visible history clears on invalidation and rejects late responses.
The current period and `availableFrom` accompany history reads. Day
intelligence composes private counts at read time, keeping dictation text
out of shared output. Retention changes leave the separate volatile
reinsertion slot, automatic paste and clipboard restoration unchanged.

## System output volume during dictation on macOS

**Settings > Dictation > Microphone > Reduce system volume during dictation**
starts off. When enabled, Clovy requests 20% of the current media output
volume during capture. For example, with a supported output, 50% becomes 10%.
Clovy uses the output's master control or scales its writable channels
together to preserve balance. The microphone test leaves output volume alone.

Clovy begins restoring at capture stop or cancellation, before transcription.
Switching the preference off restores the current take's output. Switching it
on takes effect on the next take. When the default media output changes
during capture, Clovy restores the previous device if it still owns the change
and takes a fresh snapshot of the new device.

Restoration checks the device UID, volume readback and mute state. Manual
volume or mute changes take precedence. Clovy confirms the change only when
the volume readback matches the requested value within float precision.
CoreAudio can apply a write later or round it to a different value. A
divergent readback during an unconfirmed write leaves the device at its
observed volume and records that restoration could not be confirmed.

Some devices, such as fixed-volume HDMI outputs, have no writable volume
control. A disconnected device or a driver error can leave restoration
pending. Clovy limits the wait before transcription and during normal shutdown.
If the host is forcibly killed, it cannot run restoration.

## Reinsert the last dictation on macOS

**Control+V** reinserts the last eligible dictation into the currently focused
field using Unicode keyboard events. It never reads or writes the clipboard,
activates the old paste target, starts a take, runs transcription or cleanup,
adds history, or invokes a voice command. A remembered voice command is
inserted as literal text. **Command+V** and automatic paste, including its
700 ms clipboard restoration, keep their existing behavior.

Rust retains one result in memory, qualified by the data partition that owned
processing. A valid final result replaces it only after winning the delivery
claim, before helper I/O, so an automatic paste failure does not lose it.
Empty, rejected, quarantined, cancelled and stale results do not replace it.
Another data partition receives no text; a new eligible result replaces the
single slot. Restarting the app clears the memory. Nothing is loaded from
history. A helper restart alone does not clear the app's in-memory slot.

The macOS helper registers Control+V through the existing Carbon monitor,
suspends it during shortcut capture, and suppresses held-key repeats and use
during recording/finalization. Configured recording shortcuts take priority
over Control+V; a conflict or failed Carbon registration reports
`shortcut_register_failed`. Reinsertion uses the existing Accessibility grant
and never requests Input Monitoring. Missing Accessibility reports
`accessibility_permission_missing` without copying text.

A keyboard press creates a one-second request bound to the current app and
focused Accessibility element. Only its matching internal Rust reply can
start insertion. Duplicate replies, expired requests, app activation changes,
and a changed focused element are refused. Modifiers must be released within
that same deadline. Text is emitted without modifier flags in blocks of at
most 20 UTF-16 units, keeping surrogate pairs intact. Streaming long text has
no time-based truncation; focus, permission, capture, new recording and
modifier changes can interrupt delivery between blocks. An interrupted stream
may already have inserted a prefix. There is no clipboard fallback.

Focus queries through Accessibility are synchronous and can block. Each block
is prepared before the final query; after that query returns, the helper checks
Accessibility, modifiers, target/element identity, the frontmost process and
request authority/deadline again before posting. The initial deadline still
does not expire a stream already started. The final check and event submission
are not atomic with WindowServer focus changes, so a residual check-to-post
race remains; submission does not guarantee which field consumed the events.

Some apps do not expose a focused Accessibility element or accept Unicode
keyboard events. In that case reinsertion cannot guarantee delivery. Event
submission is not evidence that a native or web field consumed the text;
both require native QA on macOS. This shortcut is macOS-only.

## Settings

`dictation-settings.json` holds `cleanupEnabled` (default `false`),
`cleanupModel` (an OpenRouter catalog id, default
`nvidia/nemotron-3-nano-30b-a3b`), and `cleanupMigrated`. A file saved before
optional cleanup has no `cleanupMigrated`; on the first launch it is migrated
once to cleanup off, whatever engine cleanup used before. The obsolete
`dictationCleanup` engine slot is removed from provider settings; cleanup
always uses OpenRouter.

The switch below **Audio transcription** in **Settings > Models** and the
switch in **Settings > Dictation > Style** show the same saved preference.
Style also shows the selected cleanup model and output style when cleanup is
on. Turning cleanup off retains both choices, and changing the model alone
never turns cleanup on. The cleanup model is independent of the Text and
Notes models.

The controls show loading or read failure until the setting is known.
During a save they keep the last confirmed values. Preference updates are
written to disk before they take effect in the app. A write error leaves the
previous settings in memory and in the settings cache.

The same file stores `hudPlacement`: `bottom` by default, including files
without the field, or `top`. Settings > Dictation > Style exposes **Indicator
position**, independently of cleanup. The frame is horizontally centered in
the cursor monitor's work area with a 12 logical-pixel margin above the Dock
or below the menu bar. Resizing preserves the nearest vertical edge so a
bottom pill grows upward; error details and the native Esc hint use the
available side (`above` at the bottom, `below` at the top).

Only the destination of an explicit user drag is remembered for the current
process. AppKit returns from starting a drag immediately and may consume
`mouseUp`; the existing 33 ms native poll samples the frame and left button
on the main thread, committing the destination after release. Programmatic
show, resize, shake and exit cancel any active capture and never overwrite
the manual anchor. Restoration clamps the current size to the work area
without changing that anchor.

Preference changes apply on the next dictation show, not immediately to
shared-window content. Meeting-detection prompts keep their top anchor;
the separate recording HUD is unchanged.

Both settings and helper-ownership records use `app_paths::app_config_dir`,
the same dev/release isolation as provider settings. Debug builds never
import release settings or scan release helper records.

## Warm-up

At launch and on a key-down after a minute idle, Clovy reads the user's Groq
and OpenRouter keys, each on its own, into the Keychain store's per-account
cache (the same cache a key save or removal updates; there is no second one),
and opens the transcription connection without sending audio: `GET /models`
on Groq with the user's key. Without a Groq key no warm-up request is made. The helper preloads the cues
and prepares the next recorder after every take. No audio is recorded outside
a take.

## Recording cues and file preparation

The start cue plays asynchronously after capture starts, so the microphone
can pick up the cue along with speech. The helper preserves the audio from
the first recorded sample. The normal stop uses `AVAudioRecorder.currentTime`
for Auto-detect and the duration of appended audio buffers for a pinned
microphone. A stalled input that cannot reach 500 ms within two seconds
of the stop request ends the take with a recording error.

Once the recorder closes the AAC file, the helper uses AVFoundation to
decode and resample the complete file to mono 16 kHz PCM16 WAV. The conversion
applies no gain normalization, silence removal or voice activity detection.
If preparation fails, the helper logs the error and hands over the original
M4A. The duration in `recording_ready` comes from the file being handed over.
Mic tests keep their native recordings for playback. Conversion preserves
decoded audio. It cannot recover samples lost during capture or AAC encoding.

## Latency targets

From the `dictation-events.log` of the app being measured:

| Interval | Target |
| --- | --- |
| `shortcut_key_down` to `listening_started` | 150 ms (300 ms on the first press after launch) |
| `shortcut_key_up` to `paste_completed`, take up to 10 s, cleanup off, own Groq key | 1.5 s |
| `paste_target` to `paste_completed`, target already frontmost | 50 ms |

## Tests

- `cargo test --lib dictation::tests::last_dictation` - volatile memory,
  replacement, paste failure recovery, cancellation, stale preclaimed results,
  data partition isolation, Unicode payloads and private response authority.
- Compile the real macOS helper with the frameworks and targets in
  `src-tauri/build.rs`, then run it with `--self-test-last-dictation` for
  28 policy and UTF-16 checks without posting input events. These checks do
  not qualify Carbon registration, Accessibility or actual field insertion.

- `cargo test dictation` - settings migration, the pipeline with a fake
  transcriber and cleaner (cleanup off, on, failed, timed out, parallel
  chunks), and `no_speech` on an empty transcript.
- `cargo test dictation_route_tests` - fake Groq and OpenRouter hosts plus an
  isolated retired-origin listener: direct requests, provider-key separation,
  warm-up and zero requests to the retired origin.
- `cargo test llm::registry` - persisted provider migrations preserve CLI and
  endpoint note selections and remove obsolete cleanup selection.
- `cargo test dictation_hud_` - top/bottom origin, Dock/no Dock, 1x/2x,
  offset monitors, resize bounds, and settings save/reload compatibility.
- `src/test/dictation-cleanup-settings.test.tsx` - the cleanup switch,
  shared tab state, OpenRouter-only model picker, and persistence errors.
