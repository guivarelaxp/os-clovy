import { describe, expect, it } from "vitest";
import {
  accountStatusMeta,
  actionToolLabel,
  bundleMeta,
  bundlesForProvider,
  bundlesFromScopes,
  connectorActionTools,
  defaultBundlesForProvider,
  grantedFeatureLabels,
  isConnectorNotConfiguredError,
  missingConnectorPresentationIds,
  providerFromServer,
  scopesCoverBundles,
} from "../lib/connectors";
import { representativeConnectorPolicy } from "./fixtures/connector-policy";

const GMAIL_READONLY = "https://www.googleapis.com/auth/gmail.readonly";
const GMAIL_COMPOSE = "https://www.googleapis.com/auth/gmail.compose";
const CALENDAR_EVENTS = "https://www.googleapis.com/auth/calendar.events";

describe("native connector policy projection", () => {
  const policy = representativeConnectorPolicy();

  it("preserves provider order, availability, bundle order, and defaults", () => {
    expect(policy.providers.map((provider) => provider.id)).toEqual([
      "google",
      "linear",
      "github",
      "notion",
    ]);
    expect(policy.providers.every((provider) => provider.enabled)).toBe(true);
    expect(bundlesForProvider(policy, "google")).toEqual([
      "gmail_read",
      "gmail_draft",
      "gmail_modify",
      "gmail_send",
      "calendar_read",
      "calendar_events",
    ]);
    expect(bundlesForProvider(policy, "linear")).toEqual(["linear_read", "linear_write"]);
    expect(bundlesForProvider(policy, "github")).toEqual(["github_read", "github_write"]);
    expect(defaultBundlesForProvider(policy, "google")).toEqual(["gmail_read", "calendar_read"]);
    expect(defaultBundlesForProvider(policy, "linear")).toEqual(["linear_read"]);
    expect(defaultBundlesForProvider(policy, "github")).toEqual(["github_read"]);
  });

  it("projects native bundle scopes without a renderer scope registry", () => {
    expect(
      bundlesFromScopes(policy, ["openid", "email", GMAIL_READONLY, CALENDAR_EVENTS], "google"),
    ).toEqual(["gmail_read", "calendar_events"]);
    expect(bundlesFromScopes(policy, ["read"], "linear")).toEqual(["linear_read"]);
    expect(bundlesFromScopes(policy, ["read"], "github")).toEqual(["github_read"]);
    expect(bundlesFromScopes(policy, ["read"], "google")).toEqual([]);
    expect(grantedFeatureLabels(policy, [GMAIL_READONLY, GMAIL_COMPOSE], "google")).toEqual([
      "Read mail",
      "Draft replies",
    ]);
  });

  it("uses native scope implications for eligibility", () => {
    expect(scopesCoverBundles(policy, [CALENDAR_EVENTS], ["calendar_read"])).toBe(true);
    expect(
      scopesCoverBundles(
        policy,
        ["https://www.googleapis.com/auth/gmail.modify"],
        ["gmail_read", "gmail_draft"],
      ),
    ).toBe(true);
    expect(scopesCoverBundles(policy, [GMAIL_READONLY], ["gmail_modify"])).toBe(false);
  });

  it("applies a native policy change in the renderer with no second policy edit", () => {
    const changed = representativeConnectorPolicy();
    changed.scopeImplications.push({
      held: GMAIL_COMPOSE,
      grants: [GMAIL_READONLY],
    });
    expect(scopesCoverBundles(changed, [GMAIL_COMPOSE], ["gmail_read"])).toBe(true);
  });

  it("has presentation copy for every native bundle and action identity", () => {
    expect(missingConnectorPresentationIds(policy)).toEqual([]);
    for (const bundle of policy.scopeBundles) {
      const meta = bundleMeta(bundle.id);
      for (const text of [meta.label, meta.description, meta.feature]) {
        expect(text).not.toMatch(/[–—]/);
      }
      expect(meta.label).not.toMatch(/^[A-Z\s]+$/);
    }
  });
});

describe("account and run status", () => {
  it("labels connector account states", () => {
    expect(accountStatusMeta("connected", "google")).toMatchObject({
      label: "Connected",
      tone: "ok",
    });
    expect(accountStatusMeta("reconnect_required", "linear").blurb).toBe(
      "Linear needs you to sign in again before Clovy can use this workspace.",
    );
    expect(accountStatusMeta("unavailable", "notion").label).toBe("Status unavailable");
  });

  it("recognizes connector configuration errors", () => {
    expect(
      isConnectorNotConfiguredError({ code: "connector_not_configured", message: "no client id" }),
    ).toBe(true);
    expect(isConnectorNotConfiguredError(new Error("boom"))).toBe(false);
  });
});

describe("connector server and action presentation", () => {
  const policy = representativeConnectorPolicy();

  it("maps server names using native ownership prefixes", () => {
    expect(providerFromServer(policy, "june_gmail_actions")).toBe("google");
    expect(providerFromServer(policy, "june_gcal_auto_abc123")).toBe("google");
    expect(providerFromServer(policy, "june_linear_auto_xyz")).toBe("linear");
    expect(providerFromServer(policy, "june_notion_actions")).toBe("notion");
    expect(providerFromServer(policy, "june_github_actions")).toBe("github");
    expect(providerFromServer(policy, "web")).toBeNull();
  });

  it("labels native action identities and preserves colliding tool ids", () => {
    expect(actionToolLabel(policy, "add_comment", "june_linear_actions")).toBe("Comment on issues");
    expect(actionToolLabel(policy, "add_comment", "june_github_actions")).toBe("Add comment");
    expect(actionToolLabel(policy, "notion-create-pages", "june_notion_actions")).toBe(
      "Create Notion pages",
    );
    expect(actionToolLabel(policy, "notion-update-page", "june_notion_actions")).toBe(
      "Update Notion pages",
    );
    expect(actionToolLabel(policy, "create_issue")).toBe("Create issues");
    expect(actionToolLabel(policy, "do_thing", "june_github_actions")).toBe("do thing");
    expect(
      connectorActionTools(policy)
        .filter((tool) => tool.provider === "github")
        .map((tool) => tool.label),
    ).toEqual(["Create issue", "Update issue", "Add comment"]);
  });
});
