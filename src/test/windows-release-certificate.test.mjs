import { readFileSync } from "node:fs";
import { describe, it, expect } from "./script-test.mjs";

// The owner signs Windows releases with a self-signed code-signing certificate
// (openspec change windows-certificado-proprio). verify-windows-artifacts.ps1
// requires Authenticode status Valid, so the disposable hosted runner trusts
// that certificate locally; a CA-issued certificate is never added to the roots.
const script = readFileSync("scripts/prepare-windows-release-certificate.ps1", "utf8");

describe("Windows release certificate preparation", () => {
  it("refuses anything but the ephemeral GitHub-hosted Windows runner first", () => {
    const guard = script.indexOf('$env:RUNNER_ENVIRONMENT -ne "github-hosted"');
    expect(guard).toBeGreaterThan(-1);
    expect(guard).toBeLessThan(script.indexOf("Import-PfxCertificate"));
  });

  it("trusts only a self-issued signer, on the runner machine stores", () => {
    const condition = script.indexOf("$signer.Subject -eq $signer.Issuer");
    expect(condition).toBeGreaterThan(script.indexOf("Import-PfxCertificate"));
    const trust = script.slice(condition);
    expect(trust).toContain("Cert:\\LocalMachine\\Root");
    expect(trust).toContain("Cert:\\LocalMachine\\TrustedPublisher");
    // Only the public certificate is trusted, never the PFX with its key.
    expect(trust).not.toMatch(/Import-PfxCertificate[^\n]*LocalMachine/);
  });
});
