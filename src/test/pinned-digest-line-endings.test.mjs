import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

// src-tauri/agent-desktop-pin.json pins SHA-256 digests of these files. A
// Windows checkout converts text to CRLF unless .gitattributes keeps LF, and
// the Windows release then failed with "Owned browser runtime source digest
// mismatch" (release run 46814129167).
const pinnedSources = [
  "src-tauri/agent-desktop-pin.json",
  "src-tauri/agent-desktop/Cargo.lock",
  "src-tauri/agent-desktop/patches/clovy-supervised-processes.patch",
  "src-tauri/agent-desktop/source-review.md",
  "src-tauri/src/computer_use_owned_runtime.rs",
];

describe("pinned digest sources keep LF on every platform", () => {
  it.each(pinnedSources)("%s is normalized text checked out with eol=lf", (file) => {
    // A later -text or binary rule would keep "eol: lf" but stop normalization.
    const output = execFileSync("git", ["check-attr", "text", "eol", "--", file], {
      encoding: "utf8",
    });
    expect(output.trim().split("\n")).toEqual([`${file}: text: set`, `${file}: eol: lf`]);
  });
});

// The MCP relay provenance hashes src-tauri/Cargo.toml before the Tauri build,
// and the Tauri CLI rewrites a CRLF manifest as LF when the build starts. The
// Windows release then failed the final check with "sourceSha256 (changed:
// src-tauri/Cargo.toml)" (release run 46837657365).
describe("files the Tauri CLI rewrites keep LF on every platform", () => {
  it("src-tauri/Cargo.toml is normalized text checked out with eol=lf", () => {
    const file = "src-tauri/Cargo.toml";
    const output = execFileSync("git", ["check-attr", "text", "eol", "--", file], {
      encoding: "utf8",
    });
    expect(output.trim().split("\n")).toEqual([`${file}: text: set`, `${file}: eol: lf`]);
  });
});

// The upstream agent-desktop source has no .gitattributes. git archive applies
// the runner's core.autocrlf, so on Windows the archived Cargo.lock came out
// with CRLF and failed "Archived lock differs from pinned source" (release run
// 46816608186). The archive must be produced without line-ending conversion.
describe("agent-desktop engine source archive", () => {
  it("disables autocrlf when archiving the pinned upstream commit", () => {
    const source = readFileSync("scripts/prepare-agent-desktop.mjs", "utf8");
    const call = source.slice(source.indexOf('spawnSync("git"'), source.indexOf("--format=tar"));
    expect(call).toContain('"-c", "core.autocrlf=false"');
    expect(call).toContain('"archive"');
  });
});
