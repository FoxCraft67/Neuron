import { Brain, ChevronDown } from "lucide-react";
import type { AgentKind } from "@/bindings/AgentKind";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { t } from "@/i18n";
import { describeEffortControl, effectiveEffort, resolveModelId } from "@/lib/modelEffort";
import { effortLabel } from "@/lib/models";
import { useDeviceProviders } from "@/stores/models";

const DEFAULT = "default";

interface EffortPickerProps {
  agent: AgentKind;
  model: string | null;
  effort: string | null;
  /** New level, and the model id to use with it (Antigravity families: each level is its own model). */
  onChange: (effort: string | null, model: string | null) => void;
  /** Remote device node id, or null for this PC. */
  device?: string | null;
  className?: string;
  disabled?: boolean;
  /** Controlled opening (keyboard shortcut); uncontrolled when absent. */
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  /** Called instead of giving the focus back to the trigger when the menu closes. */
  onCloseAutoFocus?: (event: Event) => void;
}

/** Reasoning level of the chosen model (« Par défaut » + the levels it accepts). */
export function EffortPicker({
  agent,
  model: modelId,
  effort,
  onChange,
  device = null,
  className,
  disabled,
  open,
  onOpenChange,
  onCloseAutoFocus,
}: EffortPickerProps) {
  const providers = useDeviceProviders(device);
  const control = describeEffortControl(providers, agent, modelId);
  if (!control.supported) return null;
  const shown = effectiveEffort(providers, agent, modelId, effort);

  return (
    <DropdownMenu open={open} onOpenChange={onOpenChange}>
      <DropdownMenuTrigger asChild>
        <Button
          variant="ghost"
          size="sm"
          className={className}
          disabled={disabled}
          aria-label={t("chat.reasoningLevel")}
          title={`${t("chat.reasoningLevel")} · ${effortLabel(shown)}`}
        >
          <Brain className="size-3.5" />
          <span className="in-[[data-fit~='3']]:hidden">{effortLabel(shown)}</span>
          <ChevronDown className="size-3.5 opacity-60 in-[[data-fit~='5']]:hidden" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="w-48" onCloseAutoFocus={onCloseAutoFocus}>
        <DropdownMenuLabel className="text-xs text-muted-foreground">{t("chat.reasoning")}</DropdownMenuLabel>
        <DropdownMenuRadioGroup
          value={shown ?? DEFAULT}
          onValueChange={(v) => {
            const next = v === DEFAULT ? null : v;
            // Families (Antigravity): the level is a different model id.
            onChange(next, control.isFamily && control.model ? resolveModelId(control.model, next) : modelId);
          }}
        >
          {/* Families: every level is a concrete model, so there is no separate "default". */}
          {!control.isFamily && (
            <>
              <DropdownMenuRadioItem value={DEFAULT}>
                {t("chat.byDefault")}
                {control.defaultEffort ? ` (${effortLabel(control.defaultEffort)})` : ""}
              </DropdownMenuRadioItem>
              <DropdownMenuSeparator />
            </>
          )}
          {control.efforts.map((e) => (
            <DropdownMenuRadioItem key={e} value={e}>
              {effortLabel(e)}
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
