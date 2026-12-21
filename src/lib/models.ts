/** Chat settings shared by the composer pickers (model, reasoning effort, permissions). */
import type { AgentKind } from "@/bindings/AgentKind";
import { t } from "@/i18n";

/** Labels for every reasoning level any provider may expose (getters: they follow the interface language). */
export const EFFORT_LABEL: Record<string, string> = {
  get minimal() {
    return t("shell.effortMinimal");
  },
  get low() {
    return t("shell.effortLow");
  },
  get medium() {
    return t("shell.effortMedium");
  },
  get high() {
    return t("shell.effortHigh");
  },
  get xhigh() {
    return t("shell.effortXhigh");
  },
  get max() {
    return t("shell.effortMax");
  },
  get ultra() {
    return t("shell.effortUltra");
  },
};

/** Default levels when a model doesn't list its own. */
export { DEFAULT_EFFORTS } from "@/lib/modelEffort";

/** `label` / `hint` are getters: they follow the interface language. */
export const PERMISSION_MODES = [
  {
    id: "manual",
    get label() {
      return t("shell.permManual");
    },
    get hint() {
      return t("shell.permManualHint");
    },
  },
  {
    id: "acceptEdits",
    get label() {
      return t("shell.permAcceptEdits");
    },
    get hint() {
      return t("shell.permAcceptEditsHint");
    },
  },
  {
    id: "auto",
    get label() {
      return t("shell.permAuto");
    },
    get hint() {
      return t("shell.permAutoHint");
    },
  },
  {
    id: "plan",
    get label() {
      return t("shell.permPlan");
    },
    get hint() {
      return t("shell.permPlanHint");
    },
  },
  {
    id: "bypassPermissions",
    get label() {
      return t("shell.permBypass");
    },
    get hint() {
      return t("shell.permBypassHint");
    },
  },
] as const;

export function effortLabel(id: string | null | undefined): string {
  if (!id) return t("shell.effortDefault");
  return EFFORT_LABEL[id] ?? id;
}

export function permissionLabel(id: string): string {
  return PERMISSION_MODES.find((p) => p.id === id)?.label ?? id;
}

/**
 * Compact display name for a model id (e.g. `claude-haiku-4-5-20251001` → `Haiku 4.5`,
 * `gpt-5.3-codex` → `GPT-5.3 Codex`, `gemini-2.5-flash` → `Gemini 2.5 Flash`).
 * Keep the full raw id in a `title` tooltip when using this helper.
 */
export function formatModelShort(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return "";
  // Strip provider prefix (`anthropic/…`, `models/…`), context bracket (`[1m]`), and date/latest suffixes.
  const cleaned = trimmed
    .replace(/^(?:anthropic|openai|google|models)\//i, "")
    .replace(/\[[^\]]+\]$/, "")
    .replace(/-\d{8}$/, "")
    .replace(/[-:]latest$/i, "");

  // Short aliases (`opus`, `sonnet`, `haiku`, `fable`).
  if (/^(?:opus|sonnet|haiku|fable)$/i.test(cleaned)) {
    return cleaned[0]!.toUpperCase() + cleaned.slice(1).toLowerCase();
  }

  // `claude-sonnet-5-6`, `claude-opus-5-6`, `claude-fable-5-2`, `claude-haiku-4-5`, `claude-opus-4`
  const claudeNew = /^claude-([a-z]+)-(\d+)(?:[-.](\d+))?(?:-(.+))?$/i.exec(cleaned);
  if (claudeNew) {
    const family = claudeNew[1]![0]!.toUpperCase() + claudeNew[1]!.slice(1).toLowerCase();
    const version = claudeNew[3] ? `${claudeNew[2]}.${claudeNew[3]}` : claudeNew[2]!;
    return claudeNew[4] ? `${family} ${version} ${claudeNew[4]}` : `${family} ${version}`;
  }

  // `claude-3-5-sonnet`, `claude-3-7-sonnet`
  const claudeOld = /^claude-(\d+)(?:[-.](\d+))?-([a-z]+)$/i.exec(cleaned);
  if (claudeOld) {
    const family = claudeOld[3]![0]!.toUpperCase() + claudeOld[3]!.slice(1).toLowerCase();
    const version = claudeOld[2] ? `${claudeOld[1]}.${claudeOld[2]}` : claudeOld[1]!;
    return `${family} ${version}`;
  }

  // `gemini-2.5-flash-lite`, `gemini-3-pro-high`
  const gemini = /^gemini-(.+)$/i.exec(cleaned);
  if (gemini) {
    const parts = gemini[1]!
      .split("-")
      .filter(Boolean)
      .map((p) => (/^\d/.test(p) ? p : p[0]!.toUpperCase() + p.slice(1)));
    return parts.length > 0 ? `Gemini ${parts.join(" ")}` : "Gemini";
  }

  // `gpt-5.3-codex`, `gpt-4.1-mini`
  const gpt = /^gpt-([0-9.]+)(?:-(.+))?$/i.exec(cleaned);
  if (gpt) {
    const suffix = gpt[2]
      ? " " + gpt[2].split("-").map((p) => (p ? p[0]!.toUpperCase() + p.slice(1) : "")).join(" ")
      : "";
    return `GPT-${gpt[1]}${suffix}`;
  }

  return cleaned;
}

/** Chat settings edited in the composer bar. `null` = CLI default. */
export interface ChatSettings {
  agent: AgentKind;
  model: string | null;
  effort: string | null;
  permissionMode: string;
  /** When `permissionMode === "plan"`, auto-approve non-interactive inspection tools (Claude Code). */
  planAutoApprove?: boolean;
}
