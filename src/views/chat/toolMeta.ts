import {
  Bot,
  FilePen,
  FileSearch,
  Globe,
  type LucideIcon,
  SquareTerminal,
  Wrench,
} from "lucide-react";
import type { ToolStatus } from "@/bindings/ToolStatus";
import type { MessageKey } from "@/i18n";

/** Extract the base tool name (handles MCP-prefixed names like `mcp__server__Tool` or Codex `server.Tool`). */
export function baseToolName(name: string): string {
  const afterUnderscore = name.lastIndexOf("__") >= 0 ? name.slice(name.lastIndexOf("__") + 2) : name;
  const dot = afterUnderscore.lastIndexOf(".");
  return dot >= 0 ? afterUnderscore.slice(dot + 1) : afterUnderscore;
}

/** Planning tools whose raw tool cards are folded into a single `TaskPlanCard`. */
const PLAN_TOOL_NAMES = new Set([
  "TaskCreate",
  "TaskUpdate",
  "TaskList",
  "TaskGet",
  "todo_list",
  "update_steps",
]);

export function isPlanToolName(name: string): boolean {
  return PLAN_TOOL_NAMES.has(baseToolName(name));
}

export function toolIcon(name: string): LucideIcon {
  const base = baseToolName(name);
  switch (base) {
    case "Edit":
    case "Write":
    case "MultiEdit":
    case "NotebookEdit":
    case "edit_file":
    case "write_file":
    case "write_to_file":
    case "replace_file_content":
    case "multi_replace_file_content":
    case "remote_edit":
    case "remote_write":
      return FilePen;
    case "Read":
    case "Glob":
    case "Grep":
    case "LS":
    case "read_file":
    case "view_file":
    case "list_dir":
    case "find_by_name":
    case "grep_search":
    case "remote_read":
    case "remote_search":
      return FileSearch;
    case "Bash":
    case "PowerShell":
    case "BashOutput":
    case "run_command":
    case "execute_command":
    case "remote_run":
      return SquareTerminal;
    case "Task":
    case "Agent":
    case "invoke_subagent":
    case "browser_subagent":
      return Bot;
    case "search_web":
    case "fetch_web":
      return Globe;
    default:
      return base.startsWith("Web") ? Globe : Wrench;
  }
}

export const TOOL_STATUS: Record<
  ToolStatus,
  { label: MessageKey; text: string; border: string }
> = {
  running: { label: "chat.toolRunning", text: "text-live", border: "border-live/30" },
  background: { label: "chat.toolBackground", text: "text-live", border: "border-live/30" },
  ok: { label: "chat.toolDone", text: "text-muted-foreground", border: "border-border" },
  error: { label: "common.error", text: "text-destructive", border: "border-destructive/40" },
  denied: { label: "chat.denied", text: "text-warn", border: "border-warn/40" },
  cancelled: { label: "chat.toolCancelled", text: "text-muted-foreground", border: "border-border" },
};

/** Safe lookup resistant to unknown tool statuses emitted by newer paired hosts. */
export function toolStatusMeta(status: ToolStatus | string | undefined | null) {
  if (status && status in TOOL_STATUS) return TOOL_STATUS[status as ToolStatus];
  return TOOL_STATUS.ok;
}
