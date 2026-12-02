import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { windowsSigningTargets } from "../../scripts/agent-browser/windows-signing.mjs";

// Chrome for Testing ships unsigned Windows binaries. The Tauri bundler signs
// unsigned .exe/.dll resources in place, which changed the Chrome bytes after
// the browser preparation inventoried them, and the final check failed with
// "Pinned browser resources are missing or modified for win64" (release run
// 46850430253). Like signMac on macOS, the Windows preparation signs every
// portable executable before the inventory, so the bundler leaves them as is.
let scratch;
afterEach(() => {
  if (scratch) rmSync(scratch, { recursive: true, force: true });
  scratch = undefined;
});

describe("windowsSigningTargets", () => {
  it("lists every .exe and .dll under the browser stage, sorted, and nothing else", () => {
    scratch = mkdtempSync(path.join(os.tmpdir(), "clovy-browser-sign-"));
    const chrome = path.join(scratch, "chrome", "chrome-win64");
    mkdirSync(path.join(chrome, "locales"), { recursive: true });
    for (const file of [
      "clovy-agent-browser.exe",
      "provenance.json",
      "chrome/chrome-win64/chrome.exe",
      "chrome/chrome-win64/chrome.dll",
      "chrome/chrome-win64/VK_SWIFTSHADER.DLL",
      "chrome/chrome-win64/resources.pak",
      "chrome/chrome-win64/locales/en-US.pak",
    ])
      writeFileSync(path.join(scratch, file), "");

    expect(windowsSigningTargets(scratch)).toEqual(
      [
        "chrome/chrome-win64/VK_SWIFTSHADER.DLL",
        "chrome/chrome-win64/chrome.dll",
        "chrome/chrome-win64/chrome.exe",
        "clovy-agent-browser.exe",
      ].map((file) => path.join(scratch, file)),
    );
  });
});

describe("Windows browser preparation", () => {
  it("signs and verifies every portable executable of the stage, not only the engine", () => {
    const source = readFileSync("scripts/prepare-agent-browser.mjs", "utf8");
    const branch = source.slice(
      source.indexOf('if (process.platform === "win32" && identity !== null) {'),
      source.indexOf("const provenance = {"),
    );
    expect(branch).toContain("for (const file of windowsSigningTargets(stage))");
    expect(branch).toContain("verifyWindowsSignature(file, identity)");
    expect(branch).not.toContain("path.join(stage, pin.engine)");
  });
});
