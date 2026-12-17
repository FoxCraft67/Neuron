import type { AgentKind } from "../../bindings/AgentKind.ts";
import type { ChatItem } from "../../bindings/ChatItem.ts";
import type { ThreadStatus } from "../../bindings/ThreadStatus.ts";

export interface PlanFollowUpContext {
  loaded: boolean;
  planMode: boolean;
  active: boolean;
  threadStatus: ThreadStatus;
  agent: AgentKind;
  lastItem: ChatItem | undefined;
}

/**
 * Codex and Antigravity have no native plan-approval card of their own: offer to execute the plan
 * only after a completed turn that actually ran in Plan mode (never just after toggling Plan mode
 * on an existing chat or after a cancelled/errored turn).
 */
export function shouldShowPlanFollowUp(ctx: PlanFollowUpContext): boolean {
  return (
    ctx.loaded &&
    ctx.planMode &&
    !ctx.active &&
    ctx.threadStatus === "done" &&
    ctx.agent !== "claude_code" &&
    ctx.agent !== "generic" &&
    ctx.lastItem?.kind === "turn" &&
    ctx.lastItem.permissionMode === "plan"
  );
}
