# Activity source references

Read [activity-attribution](../../../../openspec/specs/activity-attribution/spec.md)
before changing `mod.rs`. Keep references opaque and scoped to the active profile.
Check whether each source is enabled when creating and reconciling events.
A window title alone cannot establish a link to an external project or grant
access to a transcript.

Run the cases in `tests.rs` from the repository root with
`cargo test --manifest-path src-tauri/Cargo.toml --locked activity::sources`.
