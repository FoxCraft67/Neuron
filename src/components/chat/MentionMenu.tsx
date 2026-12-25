import { AtSign } from "lucide-react";
import { cn } from "cn";
import type { AgentKind } from "@/bindings/AgentKind";
import { AgentLogo } from "@/components/ui/AgentLogo";
import { t } from "@/i18n";
import { AGENTS } from "@/lib/agents";

/** A participant that can be mentioned; `agent` null = everyone. */
export interface MentionOption {
  handle: string;
  agent: AgentKind | null;
}

interface MentionMenuProps {
  options: readonly MentionOption[];
  activeIndex: number;
  onPick: (option: MentionOption) => void;
  onHover: (index: number) => void;
}

/** « @ » menu of a group chat: who the message is for (keyboard handled by the message box). */
export function MentionMenu({ options, activeIndex, onPick, onHover }: MentionMenuProps) {
  return (
    <ul
      role="listbox"
      id="mention-menu-listbox"
      aria-label={t("chat.mentionTitle")}
      className="w-64 max-w-full overflow-hidden rounded-xl border bg-popover p-1 text-popover-foreground shadow-lg animate-in fade-in-0 slide-in-from-bottom-1 duration-150"
    >
      {options.map((option, index) => (
        <li
          key={option.handle}
          role="option"
          id={`mention-option-${index}`}
          aria-selected={index === activeIndex}
          className={cn(
            "flex cursor-pointer items-center gap-2 rounded-lg px-2.5 py-1.5 text-sm transition-colors duration-150",
            index === activeIndex && "bg-accent text-accent-foreground",
          )}
          onMouseEnter={() => onHover(index)}
          onMouseDown={(e) => {
            e.preventDefault();
            onPick(option);
          }}
        >
          {option.agent ? (
            <AgentLogo agent={option.agent} size={14} className="shrink-0" />
          ) : (
            <AtSign className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
          )}
          <span className="truncate">{option.handle}</span>
          {option.agent && (
            <span className="ml-auto shrink-0 text-xs text-muted-foreground">{AGENTS[option.agent].label}</span>
          )}
        </li>
      ))}
    </ul>
  );
}
