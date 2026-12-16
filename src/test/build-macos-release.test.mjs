import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it, expect } from "./script-test.mjs";

const SCRIPT = "scripts/build-macos-release.sh";

// `--check` prints the plan the variables select and exits before building,
// importing a certificate or running codesign.
function plan(env = {}) {
  const result = spawnSync("bash", [SCRIPT, "--check"], {
    encoding: "utf8",
    env: {
      PATH: process.env.PATH,
      HOME: process.env.HOME,
      SIGNING_ENV_FILE: "/nonexistent/.env.signing",
      ...env,
    },
  });
  const lines = Object.fromEntries(
    result.stdout
      .trim()
      .split("\n")
      .filter((line) => line.includes("="))
      .map((line) => line.split("=")),
  );
  return { status: result.status, stderr: result.stderr, plan: lines };
}

const notarization = {
  APPLE_API_ISSUER: "issuer",
  APPLE_API_KEY: "KEYID",
  APPLE_API_KEY_P8_BASE64: "cDg=",
};

describe("macOS release build plan", () => {
  it("prepares the Local resource and checks the universal payload for retired helpers", () => {
    const script = readFileSync(SCRIPT, "utf8");
    const local = script.indexOf("pnpm local-transcriber:prepare -- --release");
    const build = script.indexOf("pnpm tauri build");
    expect(script).not.toMatch(/browser:prepare|computer-use:prepare|prepare-agent-browser/);
    const guard = script.slice(
      script.indexOf('retired_payload="$(find "$app/Contents"'),
      script.indexOf("codesign --verify --deep"),
    );
    for (const name of [
      "agent-browser",
      "agent-desktop",
      "computer-use",
      "Computer Use",
      "agent-skills",
    ])
      expect(guard).toContain(name);
    expect(local).toBeGreaterThanOrEqual(0);
    expect(local).toBeLessThan(build);
  });

  it("accepts the current bundle and rejects each retired payload anywhere in Contents", () => {
    const script = readFileSync(SCRIPT, "utf8");
    const guard = script.slice(
      script.indexOf('retired_payload="$(find'),
      script.indexOf("codesign --verify --deep"),
    );
    const app = mkdtempSync(join(tmpdir(), "clovy-mac-guard-"));
    const run = () => spawnSync("bash", ["-ec", guard], { env: { ...process.env, app } }).status;
    try {
      mkdirSync(join(app, "Contents/Resources/native/bin"), { recursive: true });
      mkdirSync(join(app, "Contents/MacOS"));
      writeFileSync(join(app, "Contents/Resources/native/bin/clovy-mcp"), "relay");
      expect(run()).toBe(0);
      for (const name of [
        "MacOS/clovy-computer-use-driver",
        "Resources/agent-browser",
        "Resources/Agent-Desktop",
        "Resources/native/agent-skills",
        "Resources/native/Clovy Computer Use.app",
      ]) {
        const file = join(app, "Contents", name);
        writeFileSync(file, "fixture");
        expect(run()).toBe(1);
        rmSync(file);
      }
    } finally {
      rmSync(app, { recursive: true, force: true });
    }
  });

  it("signs ad hoc and skips notarization without Apple variables", () => {
    const { status, plan: result } = plan();
    expect(status).toBe(0);
    expect(result).toMatchObject({ signing: "adhoc", notarize: "no", updater: "off" });
  });

  it("signs with the identity when one is set", () => {
    const { status, plan: result } = plan({
      APPLE_SIGNING_IDENTITY: "Developer ID Application: X",
    });
    expect(status).toBe(0);
    expect(result).toMatchObject({ signing: "identity", notarize: "no" });
  });

  it("notarizes only with the identity and the App Store Connect key", () => {
    const { status, plan: result } = plan({
      APPLE_SIGNING_IDENTITY: "Developer ID Application: X",
      ...notarization,
    });
    expect(status).toBe(0);
    expect(result).toMatchObject({ signing: "identity", notarize: "yes" });
  });

  it("refuses notarization settings without an identity", () => {
    const { status, stderr } = plan(notarization);
    expect(status).not.toBe(0);
    expect(stderr).toContain("APPLE_SIGNING_IDENTITY");
  });

  it("refuses incomplete notarization settings", () => {
    const { status, stderr } = plan({
      APPLE_SIGNING_IDENTITY: "Developer ID Application: X",
      APPLE_API_KEY: "KEYID",
    });
    expect(status).not.toBe(0);
    expect(stderr).toContain("APPLE_API_ISSUER");
  });

  it("passes no Apple variable to Tauri when CI sends absent secrets as empty", () => {
    const empty = Object.fromEntries(
      [
        "APPLE_SIGNING_IDENTITY",
        "APPLE_CERTIFICATE",
        "APPLE_CERTIFICATE_PASSWORD",
        "APPLE_API_ISSUER",
        "APPLE_API_KEY",
        "APPLE_API_KEY_P8_BASE64",
      ].map((name) => [name, ""]),
    );
    const { status, plan: result } = plan(empty);
    expect(status).toBe(0);
    expect(result).toMatchObject({ signing: "adhoc", notarize: "no", tauri_apple_env: "" });
  });

  it("keeps an ad hoc build from importing a certificate it was given", () => {
    const { plan: result } = plan({ APPLE_CERTIFICATE: "cDEy", APPLE_CERTIFICATE_PASSWORD: "x" });
    expect(result).toMatchObject({ signing: "adhoc", tauri_apple_env: "" });
  });

  it("creates signed updater artifacts when the updater key is present", () => {
    const { status, plan: result } = plan({ TAURI_SIGNING_PRIVATE_KEY: "key" });
    expect(status).toBe(0);
    expect(result).toMatchObject({ signing: "adhoc", updater: "on" });
  });

  it("replaces the signed-only DMG script", () => {
    const pkg = JSON.parse(readFileSync("package.json", "utf8"));
    expect(pkg.scripts["tauri:build:release-mac"]).toBe(`./${SCRIPT}`);
    expect(pkg.scripts["tauri:build:signed-dmg"]).toBeUndefined();
    expect(existsSync("scripts/build-signed-dmg.sh")).toBe(false);
    const script = readFileSync(SCRIPT, "utf8");
    expect(script).toContain("CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_STRIP=none");
    expect(script).toContain("src-tauri/tauri.release.conf.json");
    expect(script).toContain("clovy-signing.keychain-db");
  });
});
