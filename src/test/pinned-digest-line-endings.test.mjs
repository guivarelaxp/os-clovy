import { execFileSync } from "node:child_process";
import { describe, expect, it } from "vitest";

// src-tauri/agent-desktop-pin.json pins SHA-256 digests of these files. A
// Windows checkout converts text to CRLF unless .gitattributes keeps LF, and
// the Windows release then failed with "Owned browser runtime source digest
// mismatch" (release run 46814129167).
const pinnedSources = [
  "src-tauri/agent-desktop-pin.json",
  "src-tauri/agent-desktop/Cargo.lock",
  "src-tauri/agent-desktop/source-review.md",
  "src-tauri/src/computer_use_owned_runtime.rs",
];

describe("pinned digest sources keep LF on every platform", () => {
  it.each(pinnedSources)("%s is checked out with eol=lf", (file) => {
    const output = execFileSync("git", ["check-attr", "eol", "--", file], { encoding: "utf8" });
    expect(output.trim()).toBe(`${file}: eol: lf`);
  });
});
