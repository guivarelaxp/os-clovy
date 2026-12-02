import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { windowsPowerShellEnv } from "../../scripts/windows-powershell-env.mjs";

// The Windows build runs under PowerShell 7 and spawns Windows PowerShell 5.1
// (powershell.exe). An inherited PSModulePath made 5.1 load PowerShell 7's
// Microsoft.PowerShell.Archive and fail Expand-Archive with "Cannot find an
// overload for ExtractToDirectory" (release run 46811246017).
describe("Windows PowerShell environment", () => {
  it("drops an inherited PSModulePath in any letter case and keeps the rest", () => {
    const parent = {
      PSModulePath: "C:\\program files\\powershell\\7\\Modules",
      psmodulepath: "C:\\other",
      PATH: "C:\\Windows",
      WINDOWS_CERTIFICATE_THUMBPRINT: "ABC",
    };
    const env = windowsPowerShellEnv(parent);
    expect(Object.keys(env).some((key) => key.toLowerCase() === "psmodulepath")).toBe(false);
    expect(env).toMatchObject({ PATH: "C:\\Windows", WINDOWS_CERTIFICATE_THUMBPRINT: "ABC" });
    expect(parent.PSModulePath).toBe("C:\\program files\\powershell\\7\\Modules");
  });

  it.each([
    "scripts/prepare-agent-browser.mjs",
    "scripts/prepare-agent-desktop.mjs",
    "scripts/prepare-windows-mcp.mjs",
  ])("%s starts powershell.exe with that environment", (file) => {
    const source = readFileSync(file, "utf8");
    expect(source).toContain('from "./windows-powershell-env.mjs"');
    expect(source).toMatch(
      /powershell\.exe[\s\S]*windowsPowerShellEnv\(|windowsPowerShellEnv\([\s\S]*powershell\.exe/,
    );
  });
});
