/**
 * Pure, render-free view logic for the private connectors (Google, Linear)
 * in local mode: scope-bundle metadata, account status labels, trust-mode
 * metadata and earned-autonomy gating, trust-mode tool composition, and
 * event-trigger metadata.
 *
 * Kept separate from the React components and the Tauri bindings so all of it
 * is unit-testable without a Tauri runtime. Copy follows Clovy's UI rules.
 */

import { type MessageKey, t } from "../i18n/translate";
import { errorCode } from "./errors";
import type {
  ConnectorAccountStatus,
  ConnectorPolicyCatalog,
  ConnectorProvider,
  ConnectorScopeBundle,
} from "./tauri";

// ---------------------------------------------------------------------------
// Scope bundles
// ---------------------------------------------------------------------------

export type ConnectorBundleMeta = {
  /** Checkbox label in the connect dialog. Sentence case. */
  label: string;
  /** One-line supporting copy under the label. */
  description: string;
  /** Short feature phrase for "This routine can: ..." summaries. */
  feature: string;
};

/** Copy fields that read the interface language on every access, so the
 * frozen maps below keep their shape while following a language switch. */
function localizedFields<K extends string>(keys: Record<K, MessageKey>): Record<K, string> {
  const fields = {} as Record<K, string>;
  for (const [field, key] of Object.entries(keys) as [K, MessageKey][]) {
    Object.defineProperty(fields, field, { enumerable: true, get: () => t(key) });
  }
  return fields;
}

function bundleCopy(name: string): ConnectorBundleMeta {
  return localizedFields({
    label: `lib.connectors.${name}.label` as MessageKey,
    description: `lib.connectors.${name}.description` as MessageKey,
    feature: `lib.connectors.${name}.feature` as MessageKey,
  });
}

/** Renderer-only copy. Bundle ownership and scopes come from Rust. */
export const BUNDLE_META: Readonly<Partial<Record<ConnectorScopeBundle, ConnectorBundleMeta>>> =
  Object.freeze({
    gmail_read: bundleCopy("gmailRead"),
    gmail_draft: bundleCopy("gmailDraft"),
    gmail_modify: bundleCopy("gmailModify"),
    gmail_send: bundleCopy("gmailSend"),
    calendar_read: bundleCopy("calendarRead"),
    calendar_events: bundleCopy("calendarEvents"),
    linear_read: bundleCopy("linearRead"),
    linear_write: bundleCopy("linearWrite"),
    github_read: bundleCopy("githubRead"),
    github_write: bundleCopy("githubWrite"),
  });

export function bundleMeta(bundle: ConnectorScopeBundle): ConnectorBundleMeta {
  return (
    BUNDLE_META[bundle] ?? {
      label: bundle.replace(/_/g, " "),
      description: t("lib.connectors.bundleFallbackDescription"),
      feature: bundle.replace(/_/g, " "),
    }
  );
}

/** The feature bundles a provider's connect dialog offers, in display
 * order. */
export function bundlesForProvider(
  policy: ConnectorPolicyCatalog,
  provider: ConnectorProvider,
): ConnectorScopeBundle[] {
  return policy.scopeBundles
    .filter((bundle) => bundle.provider === provider)
    .map((bundle) => bundle.id);
}

export function defaultBundlesForProvider(
  policy: ConnectorPolicyCatalog,
  provider: ConnectorProvider,
): ConnectorScopeBundle[] {
  return (
    policy.providers.find((definition) => definition.id === provider)?.defaultBundles ?? []
  ).slice();
}

/** True when the granted scope set satisfies `needed`, directly or because a
 * broader granted scope implies it. */
function grantsScope(
  policy: ConnectorPolicyCatalog,
  granted: Set<string>,
  needed: string,
): boolean {
  if (granted.has(needed)) return true;
  for (const held of granted) {
    if (policy.scopeImplications.find((entry) => entry.held === held)?.grants.includes(needed)) {
      return true;
    }
  }
  return false;
}

/** Maps an account's granted scope identifiers back to the feature bundles it
 * explicitly holds, in registry order, scoped to that account's provider so a
 * hypothetical scope-string collision across providers can never cross-match.
 * Exact match (not superset): this drives display and reconnect, which should
 * reflect what was actually granted, not what a broader scope could stand in
 * for. Unknown identifiers (identity scopes, future grants) are ignored: the
 * UI shows features, not raw scopes. */
export function bundlesFromScopes(
  policy: ConnectorPolicyCatalog,
  scopeUrls: string[],
  provider: ConnectorProvider,
): ConnectorScopeBundle[] {
  const granted = new Set(scopeUrls);
  return policy.scopeBundles
    .filter((bundle) => bundle.provider === provider)
    .filter((bundle) => bundle.scopeIds.every((scope) => granted.has(scope)))
    .map((bundle) => bundle.id);
}

/** "Read mail, draft replies and calendar" — the human feature list an
 * account's grants render as. */
export function grantedFeatureLabels(
  policy: ConnectorPolicyCatalog,
  scopeUrls: string[],
  provider: ConnectorProvider,
): string[] {
  return bundlesFromScopes(policy, scopeUrls, provider).map((bundle) => bundleMeta(bundle).label);
}

/** True when the account's granted scopes already cover every bundle a routine
 * needs, counting a broader granted scope as covering a narrower need (so a
 * read-only briefing runs on an account that granted calendar write). */
export function scopesCoverBundles(
  policy: ConnectorPolicyCatalog,
  scopeUrls: string[],
  bundles: readonly ConnectorScopeBundle[],
): boolean {
  const granted = new Set(scopeUrls);
  return bundles.every((bundleId) => {
    const bundle = policy.scopeBundles.find((entry) => entry.id === bundleId);
    return Boolean(bundle?.scopeIds.every((scope) => grantsScope(policy, granted, scope)));
  });
}

// ---------------------------------------------------------------------------
// Account status
// ---------------------------------------------------------------------------

export type ConnectorStatusMeta = {
  label: string;
  tone: "ok" | "attention";
  blurb: string;
};

const STATUS_LABELS: Readonly<
  Record<ConnectorAccountStatus, { labelKey: MessageKey; tone: "ok" | "attention" }>
> = Object.freeze({
  connected: { labelKey: "lib.connectors.status.connected", tone: "ok" },
  reconnect_required: { labelKey: "lib.connectors.status.reconnectRequired", tone: "attention" },
  unavailable: { labelKey: "lib.connectors.status.unavailable", tone: "attention" },
});

/** Connected blurb is shared across providers; reconnect names the provider
 * and what it gates ("this account" for Google, "this workspace" for
 * Linear) so the prompt reads correctly for either. */
const RECONNECT_BLURB: Readonly<Record<ConnectorProvider, MessageKey>> = Object.freeze({
  google: "lib.connectors.blurb.reconnectGoogle",
  linear: "lib.connectors.blurb.reconnectLinear",
  notion: "lib.connectors.blurb.reconnectNotion",
  github: "lib.connectors.blurb.reconnectGithub",
});

function accountStatusBlurb(status: ConnectorAccountStatus, provider: ConnectorProvider): string {
  if (status === "reconnect_required") return t(RECONNECT_BLURB[provider]);
  if (status === "unavailable") return t("lib.connectors.blurb.unavailable");
  return t("lib.connectors.blurb.connected");
}

export function accountStatusMeta(
  status: ConnectorAccountStatus,
  provider: ConnectorProvider,
): ConnectorStatusMeta {
  const { labelKey, tone } = STATUS_LABELS[status];
  return { label: t(labelKey), tone, blurb: accountStatusBlurb(status, provider) };
}

/** True for the Rust "connector_not_configured" error: this build ships no
 * Google OAuth client id, so the connect flow cannot start. An expected
 * condition (dev builds), not a failure toast. */
export function isConnectorNotConfiguredError(err: unknown): boolean {
  return errorCode(err) === "connector_not_configured";
}

/** Renderer projection of one native-owned connector action tool. */
export type ConnectorActionTool = {
  id: string;
  server: string;
  provider: ConnectorProvider;
  label: string;
  grantable: boolean;
};

/** Labels only. Tool/server ownership and grantability come from Rust. */
const ACTION_TOOL_LABELS: Readonly<Record<string, string>> = Object.freeze(
  localizedFields({
    "june_gmail_actions:create_draft": "lib.connectors.action.gmailCreateDraft",
    "june_gmail_actions:send_email": "lib.connectors.action.gmailSendEmail",
    "june_gmail_actions:modify_labels": "lib.connectors.action.gmailModifyLabels",
    "june_gmail_actions:archive": "lib.connectors.action.gmailArchive",
    "june_gcal_actions:create_event": "lib.connectors.action.gcalCreateEvent",
    "june_gcal_actions:respond_to_invite": "lib.connectors.action.gcalRespondToInvite",
    "june_linear_actions:create_issue": "lib.connectors.action.linearCreateIssue",
    "june_linear_actions:update_issue": "lib.connectors.action.linearUpdateIssue",
    "june_linear_actions:add_comment": "lib.connectors.action.linearAddComment",
    "june_linear_actions:create_project_update": "lib.connectors.action.linearCreateProjectUpdate",
    "june_notion_actions:notion-create-pages": "lib.connectors.action.notionCreatePages",
    "june_notion_actions:notion-update-page": "lib.connectors.action.notionUpdatePage",
    "june_github_actions:create_issue": "lib.connectors.action.githubCreateIssue",
    "june_github_actions:update_issue": "lib.connectors.action.githubUpdateIssue",
    "june_github_actions:add_comment": "lib.connectors.action.githubAddComment",
  }),
);

export function connectorActionTools(policy: ConnectorPolicyCatalog): ConnectorActionTool[] {
  return policy.actionTools.map((tool) => ({
    ...tool,
    label: ACTION_TOOL_LABELS[`${tool.server}:${tool.id}`] ?? tool.id.replace(/[_-]/g, " "),
  }));
}

/** A human label for a connector action tool id, for the approvals surface.
 * Pass the originating server when known: colliding ids resolve to that
 * provider's label. Falls back to a spaced form of the raw name for any
 * unmapped tool. */
export function actionToolLabel(
  policy: ConnectorPolicyCatalog,
  tool: string,
  server?: string,
): string {
  if (server) {
    const qualified = ACTION_TOOL_LABELS[`${server}:${tool}`];
    if (qualified) {
      return qualified;
    }
  }
  const firstIdentity = policy.actionTools.find((entry) => entry.id === tool);
  if (firstIdentity) {
    return (
      ACTION_TOOL_LABELS[`${firstIdentity.server}:${firstIdentity.id}`] ??
      tool.replace(/[_-]/g, " ")
    );
  }
  return tool.replace(/[_-]/g, " ");
}

/** The provider behind a connector MCP server name, for provider marks on the
 * approvals surface. Null for non-connector servers. */
export function providerFromServer(
  policy: ConnectorPolicyCatalog,
  server: string,
): "google" | "linear" | "notion" | "github" | null {
  return (
    policy.serverOwnerPrefixes.find((definition) => server.startsWith(definition.prefix))
      ?.provider ?? null
  );
}

/** Contract check for the renderer-only presentation maps. */
export function missingConnectorPresentationIds(policy: ConnectorPolicyCatalog): string[] {
  const missingBundles = policy.scopeBundles
    .filter((bundle) => !BUNDLE_META[bundle.id])
    .map((bundle) => `bundle:${bundle.id}`);
  const missingActions = policy.actionTools
    .filter((tool) => !ACTION_TOOL_LABELS[`${tool.server}:${tool.id}`])
    .map((tool) => `action:${tool.server}:${tool.id}`);
  return [...missingBundles, ...missingActions];
}
