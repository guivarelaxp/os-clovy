import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { relayManifest, verifyRelayManifest } from "../../scripts/prepare-windows-mcp.mjs";

// The final Windows payload check failed with a bare "MCP relay
// bytes/provenance do not match" (release run 46829259797). The error must
// name the fields and source files that differ so a release run is diagnosable.
const sources = [
  "src-tauri/Cargo.toml",
  "src-tauri/Cargo.lock",
  "src-tauri/build.rs",
  "src-tauri/tauri.conf.json",
  "src-tauri/tauri.windows.conf.json",
  "scripts/prepare-windows-mcp.mjs",
  "src-tauri/src/lib.rs",
];

let repo;
let executable;
const options = () => ({
  repo,
  executable,
  target: "x86_64-pc-windows-msvc",
  profile: "release",
  publisher: "ABC",
});

beforeEach(() => {
  repo = mkdtempSync(join(tmpdir(), "clovy-mcp-relay-"));
  for (const file of sources) {
    mkdirSync(join(repo, file, ".."), { recursive: true });
    writeFileSync(join(repo, file), `${file}\n`);
  }
  executable = join(repo, "clovy-mcp.exe");
  writeFileSync(executable, "MZ relay");
});
afterEach(() => rmSync(repo, { recursive: true, force: true }));

describe("MCP relay provenance manifest", () => {
  it("accepts the manifest of the same source, target, profile and publisher", () => {
    expect(() => verifyRelayManifest(relayManifest(options()), options())).not.toThrow();
  });

  it("names the source files that changed after staging", () => {
    const manifest = relayManifest(options());
    writeFileSync(join(repo, "src-tauri/src/lib.rs"), "changed\n");
    writeFileSync(join(repo, "src-tauri/src/new.rs"), "added\n");
    expect(() => verifyRelayManifest(manifest, options())).toThrow(
      /sourceSha256 \(changed: src-tauri\/src\/lib\.rs, src-tauri\/src\/new\.rs\)/,
    );
  });

  it("names every other field that differs", () => {
    const manifest = relayManifest(options());
    writeFileSync(executable, "MZ resigned");
    expect(() => verifyRelayManifest(manifest, { ...options(), profile: "dev" })).toThrow(
      /profile, executableSha256/,
    );
  });
});
