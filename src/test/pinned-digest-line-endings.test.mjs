import { execFileSync } from "node:child_process";
import { describe, expect, it } from "vitest";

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
