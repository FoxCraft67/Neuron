import type { AgentKind } from "@/bindings/AgentKind";
import type { ExtensionScope } from "@/bindings/ExtensionScope";
import type { McpServerEntry } from "@/bindings/McpServerEntry";
import type { McpTransport } from "@/bindings/McpTransport";
import type { SkillEntry } from "@/bindings/SkillEntry";
import { t } from "@/i18n";

export const EXTENSION_AGENTS: readonly AgentKind[] = ["claude_code", "antigravity", "codex"];

export function isProjectScope(scope: ExtensionScope): boolean {
  return scope === "project" || scope === "local" || scope === "plugin";
}

export function scopeLabel(scope: ExtensionScope): string {
  switch (scope) {
    case "project":
      return t("extensions.scopeProject");
    case "local":
      return t("extensions.scopeLocal");
    case "plugin":
      return t("extensions.scopePlugin");
    case "user":
      return t("extensions.scopeUser");
    case "builtin":
      return t("extensions.scopeBuiltin");
    case "neuron_managed":
      return t("extensions.scopeNeuron");
  }
}

export function formatTransport(transport: McpTransport): { badge: string; detail: string; isUrl: boolean } {
  switch (transport.kind) {
    case "stdio": {
      const parts = [transport.command, ...transport.args].filter(Boolean);
      return { badge: "stdio", detail: parts.join(" "), isUrl: false };
    }
    case "http":
      return { badge: "http", detail: transport.url, isUrl: true };
    case "sse":
      return { badge: "sse", detail: transport.url, isUrl: true };
  }
}

export function matchesMcpQuery(entry: McpServerEntry, q: string): boolean {
  if (!q) return true;
  const tr = formatTransport(entry.transport);
  return (
    entry.name.toLowerCase().includes(q) ||
    tr.detail.toLowerCase().includes(q) ||
    tr.badge.includes(q) ||
    (entry.pluginName?.toLowerCase().includes(q) ?? false) ||
    entry.envKeys.some((k) => k.toLowerCase().includes(q)) ||
    entry.headerKeys.some((k) => k.toLowerCase().includes(q))
  );
}

export function matchesSkillQuery(entry: SkillEntry, q: string): boolean {
  if (!q) return true;
  return (
    entry.name.toLowerCase().includes(q) ||
    entry.description.toLowerCase().includes(q) ||
    (entry.pluginName?.toLowerCase().includes(q) ?? false) ||
    entry.filePath.toLowerCase().includes(q)
  );
}
