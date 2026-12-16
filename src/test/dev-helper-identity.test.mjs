import { describe, it, expect } from "./script-test.mjs";
import { devHelperBundleIdentifier } from "../../scripts/dev-helper-identity.mjs";

describe("Local helper development identity", () => {
  const baseIdentifier = "dev.guilhermexp.clovy.local-transcriber";

  it("is stable within a worktree and isolated between worktrees", () => {
    const first = devHelperBundleIdentifier({
      baseIdentifier,
      profile: "debug",
      worktreeRoot: "/tmp/clovy-worktree-a",
    });
    const same = devHelperBundleIdentifier({
      baseIdentifier,
      profile: "debug",
      worktreeRoot: "/tmp/clovy-worktree-a",
    });
    const second = devHelperBundleIdentifier({
      baseIdentifier,
      profile: "debug",
      worktreeRoot: "/tmp/clovy-worktree-b",
    });

    expect(first).toBe(same);
    expect(first).not.toBe(second);
    expect(first).toMatch(/^dev\.guilhermexp\.clovy\.local-transcriber\.dev\.w[0-9a-f]{12}$/);
  });

  it("keeps the production bundle identifier fixed", () => {
    expect(
      devHelperBundleIdentifier({
        baseIdentifier,
        profile: "release",
        worktreeRoot: "/tmp/any-worktree",
      }),
    ).toBe(baseIdentifier);
  });
});
