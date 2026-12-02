import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

// The Windows build runs under PowerShell 7 and spawns Windows PowerShell 5.1
// (powershell.exe). An inherited PSModulePath made 5.1 load PowerShell 7's
// Microsoft.PowerShell.Archive and fail Expand-Archive with "Cannot find an
// overload for ExtractToDirectory" (release run 46811246017). Each preparer
// keeps its own copy of the filter so its tracked source covers the change.
const preparers = [
  "scripts/prepare-agent-browser.mjs",
  "scripts/prepare-agent-desktop.mjs",
  "scripts/prepare-windows-mcp.mjs",
];

function shippedFilter(source) {
  const match = /^function windowsPowerShellEnv\(env = process\.env\) \{\n[\s\S]*?\n\}\n/m.exec(
    source,
  );
  expect(match).not.toBeNull();
  return new Function("process", `${match[0]}\nreturn windowsPowerShellEnv;`)(process);
}

describe.each(preparers)("%s", (file) => {
  const source = readFileSync(file, "utf8");

  it("drops an inherited PSModulePath in any letter case and keeps the rest", () => {
    const parent = {
      PSModulePath: "C:\\program files\\powershell\\7\\Modules",
      psmodulepath: "C:\\other",
      PATH: "C:\\Windows",
      WINDOWS_CERTIFICATE_THUMBPRINT: "ABC",
    };
    const env = shippedFilter(source)(parent);
    expect(env).toEqual({ PATH: "C:\\Windows", WINDOWS_CERTIFICATE_THUMBPRINT: "ABC" });
    expect(parent.PSModulePath).toBe("C:\\program files\\powershell\\7\\Modules");
  });

  it("passes the filtered environment to spawnSync for powershell.exe", () => {
    const spawn = source.slice(source.indexOf("spawnSync(command"));
    const options = spawn.slice(0, spawn.indexOf("});"));
    expect(options).toMatch(
      /command === "powershell\.exe"\s*\?\s*\{?\s*(env: )?windowsPowerShellEnv\(/,
    );
    expect(source).not.toContain("windows-powershell-env.mjs");
  });
});

// Tauri runs the bundle signCommand (powershell.exe windows-sign.ps1) with the
// build's environment; with PowerShell 7's PSModulePath it failed "failed to
// run powershell.exe" (release run 46818888385). build-windows.ps1 hides the
// variable only around the Tauri build and restores it afterwards.
describe("scripts/build-windows.ps1", () => {
  const script = readFileSync("scripts/build-windows.ps1", "utf8");

  it("runs the Tauri build without PSModulePath and restores it", () => {
    const build = script.indexOf("& node scripts/tauri-build.mjs");
    expect(build).toBeGreaterThan(-1);
    const before = script.slice(0, build);
    const after = script.slice(build);
    const saved = before.lastIndexOf("$savedPSModulePath = $env:PSModulePath");
    expect(saved).toBeGreaterThan(-1);
    expect(before.slice(saved)).toContain("Remove-Item Env:PSModulePath");
    expect(before.slice(saved)).toMatch(/try \{\s*$/);
    expect(after).toMatch(/finally \{\s*\$env:PSModulePath = \$savedPSModulePath\s*\}/);
  });
});
