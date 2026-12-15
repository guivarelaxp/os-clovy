# Activity import

Start with [activity-exchange](../../../../openspec/specs/activity-exchange/spec.md).
In `trace.rs`, read only the selected UTF-8 CSV and discard context fields before
computing intervals. Never open paths from records. Keep preview read-only.
In `mod.rs`, validate the selected range, profile, settings and preview token
before saving. In `batches.rs`, project imported coverage at query time so undo
can remove a batch without affecting local captures.

From the repository root, run
`cargo test --manifest-path src-tauri/Cargo.toml --locked activity::exchange`.
