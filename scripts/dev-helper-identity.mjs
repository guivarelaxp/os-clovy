import { createHash } from "node:crypto";
import path from "node:path";

export function devHelperBundleIdentifier({ baseIdentifier, profile, worktreeRoot }) {
  if (profile === "release") return baseIdentifier;
  if (profile !== "debug") {
    throw new Error(`Unsupported helper profile: ${profile}`);
  }
  return `${baseIdentifier}.dev.${devHelperWorktreeKey(worktreeRoot)}`;
}

export function devHelperWorktreeKey(worktreeRoot) {
  const normalized = path.resolve(worktreeRoot);
  const digest = createHash("sha256").update(normalized).digest("hex").slice(0, 12);
  return `w${digest}`;
}
