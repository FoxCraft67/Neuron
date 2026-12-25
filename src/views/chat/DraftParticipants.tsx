import { Plus, X } from "lucide-react";
import type { AgentKind } from "@/bindings/AgentKind";
import type { GroupMemberInput } from "@/bindings/GroupMemberInput";
import { EffortPicker } from "@/components/chat/EffortPicker";
import { ModelPicker } from "@/components/chat/ModelPicker";
import { AgentLogo } from "@/components/ui/AgentLogo";
import { Button } from "@/components/ui/button";
import { t } from "@/i18n";
import { GROUP_AGENTS, groupHandles, MAX_GROUP_MEMBERS } from "@/lib/group";
import { effectiveEffort, pickModelChoice } from "@/lib/modelEffort";
import { useDeviceProviders } from "@/stores/models";

interface DraftParticipantsProps {
  /** The chat's agents; only one = ordinary chat. */
  members: readonly GroupMemberInput[];
  onChange: (next: GroupMemberInput[]) => void;
  /** Paired computer they will run on (null: this device). */
  device: string | null;
}

/** New chat page: add agents to make it a group chat, and choose the model of each one. */
export function DraftParticipants({ members, onChange, device }: DraftParticipantsProps) {
  const providers = useDeviceProviders(device);
  const handles = groupHandles(members, providers);

  const add = () => {
    const usable = GROUP_AGENTS.filter((a) => providers.find((p) => p.agent === a)?.available ?? true);
    const agent: AgentKind = usable.find((a) => !members.some((m) => m.agent === a)) ?? usable[0] ?? "claude_code";
    onChange([...members, { agent, model: null, effort: null }]);
  };
  const set = (index: number, member: GroupMemberInput) =>
    onChange(members.map((m, i) => (i === index ? member : m)));

  const addButton = members.length < MAX_GROUP_MEMBERS && (
    <Button type="button" variant="outline" size="lg" onClick={add}>
      <Plus aria-hidden />
      {t("chat.groupAddAgent")}
    </Button>
  );
  if (members.length < 2) return addButton;

  return (
    <div className="flex w-full max-w-2xl flex-col items-center gap-2 animate-in fade-in-0 slide-in-from-top-1 duration-200">
      <ul className="flex w-full flex-col divide-y rounded-xl border bg-card text-left">
        {members.map((m, i) => (
          <li key={i} className="flex min-w-0 items-center gap-2 px-3 py-2 max-sm:flex-wrap max-sm:gap-y-1">
            <AgentLogo agent={m.agent} size={16} className="shrink-0" />
            <span className="flex min-w-0 flex-1 flex-col max-sm:basis-4/5">
              <span className="truncate text-sm font-medium text-foreground">{handles[i]}</span>
              {i === 0 && <span className="truncate text-xs text-muted-foreground">{t("chat.groupLead")}</span>}
            </span>
            <ModelPicker
              agent={m.agent}
              model={m.model}
              agents={GROUP_AGENTS}
              device={device}
              onChange={(agent, next) => {
                const { model, effort } = pickModelChoice(next, effectiveEffort(providers, m.agent, m.model, m.effort));
                set(i, { agent, model, effort });
              }}
            />
            <EffortPicker
              agent={m.agent}
              model={m.model}
              effort={m.effort}
              device={device}
              className="h-7 gap-1.5 px-2 text-xs font-normal text-muted-foreground max-sm:[&>span]:hidden"
              onChange={(effort, model) => set(i, { ...m, effort, model })}
            />
            <Button
              type="button"
              variant="ghost"
              size="icon"
              className="size-7 shrink-0 text-muted-foreground max-sm:ml-auto"
              aria-label={t("chat.groupRemoveAgent", { name: handles[i] ?? "" })}
              title={t("chat.groupRemoveAgent", { name: handles[i] ?? "" })}
              onClick={() => onChange(members.filter((_, j) => j !== i))}
            >
              <X />
            </Button>
          </li>
        ))}
      </ul>
      {addButton}
    </div>
  );
}
