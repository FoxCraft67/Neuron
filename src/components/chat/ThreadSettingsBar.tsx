import { memo, useCallback, useRef } from "react";
import { deviceOfThread } from "@/lib/deviceRouting";
import { ipc, ipcErrorMessage } from "@/lib/ipc";
import type { ChatSettings } from "@/lib/models";
import { useLive } from "@/stores/live";
import { toast } from "@/stores/toast";
import { ChatSettingsBar } from "./ChatSettingsBar";
import { t } from "@/i18n";

/**
 * Settings of an existing chat. Changes apply to the next message: a running agent restarts and
 * resumes the conversation — except Claude Code's permission mode, switched live. The mode also follows the
 * agent (plan approved, EnterPlanMode) through `PermissionModeChanged`. The provider (CLI) is locked.
 */
export const ThreadSettingsBar = memo(function ThreadSettingsBar({ threadId }: { threadId: string }) {
  const agent = useLive((s) => s.threads[threadId]?.agent ?? "claude_code");
  const model = useLive((s) => s.threads[threadId]?.model ?? null);
  const effort = useLive((s) => s.threads[threadId]?.effort ?? null);
  const permissionMode = useLive((s) => s.threads[threadId]?.permissionMode ?? "manual");
  const planAutoApprove = useLive((s) => s.threads[threadId]?.planAutoApprove ?? false);
  const known = useLive((s) => threadId in s.threads);
  const isGroup = useLive((s) => (s.threads[threadId]?.group ?? null) !== null);
  const device = deviceOfThread(threadId);
  const reqSeqRef = useRef(0);

  const onChange = useCallback(
    (next: ChatSettings) => {
      const seq = ++reqSeqRef.current;
      const wantedPlanBypass = next.permissionMode === "plan" && Boolean(next.planAutoApprove);
      ipc
        .updateThreadSettings(threadId, {
          model: next.model,
          effort: next.effort,
          permissionMode: next.permissionMode,
          planAutoApprove: wantedPlanBypass,
        })
        .then((summary) => {
          if (seq !== reqSeqRef.current) return;
          useLive.getState().hydrate([summary]);
          if (wantedPlanBypass && summary.planAutoApprove !== true) {
            toast({
              tone: "warn",
              title: t("chat.planBypassUnsupportedTitle"),
              description: t("chat.planBypassUnsupportedDesc"),
            });
          }
        })
        .catch((err: unknown) => {
          if (seq !== reqSeqRef.current) return;
          toast({ tone: "danger", title: t("chat.settingNotApplied"), description: ipcErrorMessage(err) });
        });
    },
    [threadId],
  );

  return (
    <ChatSettingsBar
      key={threadId}
      value={{ agent, model, effort, permissionMode, planAutoApprove }}
      onChange={onChange}
      device={device}
      lockAgent
      permissionsOnly={isGroup}
      disabled={!known}
    />
  );
});
