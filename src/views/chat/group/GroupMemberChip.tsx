import { memo, useState } from "react";
import { RotateCcw, Square } from "lucide-react";
import { cn } from "cn";
import type { GroupMember } from "@/bindings/GroupMember";
import { EffortPicker } from "@/components/chat/EffortPicker";
import { ModelPicker } from "@/components/chat/ModelPicker";
import { AgentLogo } from "@/components/ui/AgentLogo";
import { Button } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { t } from "@/i18n";
import { deviceOfThread } from "@/lib/deviceRouting";
import { ipc, ipcErrorMessage } from "@/lib/ipc";
import { effectiveEffort, pickModelChoice } from "@/lib/modelEffort";
import { describeStatus, statusMeta, TONE_BG } from "@/lib/status";
import { useChat } from "@/stores/chat";
import { useLive } from "@/stores/live";
import { useDeviceProviders } from "@/stores/models";
import { toast } from "@/stores/toast";
import { resumeGroup } from "./groupActions";

/** A participant above the message box: its state at a glance; its model and « stop / retry » behind a click. */
export const GroupMemberChip = memo(function GroupMemberChip({
  member,
  threadId,
}: {
  member: GroupMember;
  threadId: string;
}) {
  const [open, setOpen] = useState(false);
  const device = deviceOfThread(threadId);
  const providers = useDeviceProviders(device);
  const meta = statusMeta(member.status);
  const status = describeStatus(member.status, null);

  const change = (model: string | null, effort: string | null) => {
    const group = useLive.getState().threads[threadId];
    if (!group) return;
    ipc
      .updateThreadSettings(member.threadId, {
        model,
        effort,
        permissionMode: group.permissionMode,
        planAutoApprove: group.planAutoApprove,
      })
      .catch((err: unknown) =>
        toast({ tone: "danger", title: t("chat.settingNotApplied"), description: ipcErrorMessage(err) }),
      );
  };

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          title={`${member.handle} · ${status}`}
          className="flex h-7 min-w-0 shrink-0 items-center gap-1.5 rounded-md px-1.5 text-xs text-muted-foreground outline-none transition-colors duration-150 hover:bg-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 data-[state=open]:bg-accent"
        >
          <AgentLogo agent={member.agent} size={13} className="shrink-0" />
          <span className="max-w-28 truncate max-sm:hidden">{member.handle}</span>
          <span className={cn("size-1.5 shrink-0 rounded-full", TONE_BG[meta.tone])} aria-hidden />
          <span className="sr-only">
            {member.handle} · {status}
          </span>
        </button>
      </PopoverTrigger>
      <PopoverContent align="start" side="top" className="w-72 max-w-[calc(100vw-2rem)]">
        <div className="flex min-w-0 items-center gap-2 px-1">
          <AgentLogo agent={member.agent} size={16} className="shrink-0" />
          <span className="truncate font-medium">{member.handle}</span>
          <span className="ml-auto shrink-0 text-xs text-muted-foreground">{status}</span>
        </div>
        <div className="flex min-w-0 items-center gap-1">
          <ModelPicker
            agent={member.agent}
            model={member.model}
            device={device}
            lockAgent
            onChange={(_, next) => {
              const { model, effort } = pickModelChoice(
                next,
                effectiveEffort(providers, member.agent, member.model, member.effort),
              );
              change(model, effort);
            }}
          />
          <EffortPicker
            agent={member.agent}
            model={member.model}
            effort={member.effort}
            device={device}
            className="h-7 gap-1.5 px-2 text-xs font-normal text-muted-foreground"
            onChange={(effort, model) => change(model, effort)}
          />
        </div>
        <Button
          variant="outline"
          size="sm"
          onClick={() => {
            setOpen(false);
            if (meta.active) void useChat.getState().stop(member.threadId);
            else void resumeGroup(threadId, member.threadId);
          }}
        >
          {meta.active ? <Square className="fill-current" /> : <RotateCcw />}
          {t(meta.active ? "chat.groupStopOne" : "chat.groupRestartOne", { name: member.handle })}
        </Button>
      </PopoverContent>
    </Popover>
  );
});
