import { createHash } from "node:crypto";
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";

export function windowsSigningIdentity(env) {
  const thumbprint = env.WINDOWS_CERTIFICATE_THUMBPRINT?.trim();
  if (thumbprint) return `store-sha1:${thumbprint.toUpperCase()}`;
  const certificate = env.WINDOWS_CERTIFICATE_PATH?.trim();
  const password = env.WINDOWS_CERTIFICATE_PASSWORD?.trim();
  if (!!certificate !== !!password)
    throw new Error(
      "Both WINDOWS_CERTIFICATE_PATH and WINDOWS_CERTIFICATE_PASSWORD are required for PFX signing.",
    );
  return certificate
    ? `pfx-sha256:${createHash("sha256").update(readFileSync(certificate)).digest("hex")}`
    : null;
}

// Every portable executable of a prepared browser stage, sorted. The Tauri
// bundler signs unsigned .exe/.dll resources in place, so the preparation signs
// them all before taking the inventory, as signMac does on macOS.
export function windowsSigningTargets(directory) {
  const targets = [];
  const visit = (dir) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const file = path.join(dir, entry.name);
      if (entry.isDirectory()) visit(file);
      else if (entry.isFile() && /\.(exe|dll)$/i.test(entry.name)) targets.push(file);
    }
  };
  visit(directory);
  return targets.sort();
}
