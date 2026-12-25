import { memo, useEffect, useRef, useState } from "react";
import { ChevronDown, ShieldCheck } from "lucide-react";
import { cn } from "cn";
import type { AgentKind } from "@/bindings/AgentKind";
import type { ModelInfo } from "@/bindings/ModelInfo";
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
import { effectiveEffort, pickModelChoice } from "@/lib/modelEffort";
import { type ChatSettings, PERMISSION_MODES, permissionLabel } from "@/lib/models";
import { IS_PHONE_APP } from "@/lib/platform";
import { useDeviceProviders } from "@/stores/models";
import { EffortPicker } from "./EffortPicker";
import { MobileModelEffortSheet } from "./MobileModelEffortSheet";
import { ModeSwitch, TOGGLE_PLAN_EVENT } from "./ModeSwitch";
import { ModelPicker } from "./ModelPicker";
import { t } from "@/i18n";

interface ChatSettingsBarProps {
  value: ChatSettings;
  onChange: (next: ChatSettings) => void;
  /** Remote device node id, or null for this PC. */
  device?: string | null;
  /** Existing chat: provider locked. */
  lockAgent?: boolean;
  disabled?: boolean;
  /** Group chat: each participant has its own model, only the permissions are shared. */
  permissionsOnly?: boolean;
}

const TRIGGER =
  "h-7 gap-1.5 px-2 text-xs font-normal text-muted-foreground transition-colors duration-150 hover:text-foreground [&>svg:last-child]:transition-transform [&>svg:last-child]:duration-200 data-[state=open]:[&>svg:last-child]:rotate-180";
/** Plan is the mode switch's job; the permissions menu holds how the agent acts when it executes. */
const EXEC_MODES = PERMISSION_MODES.filter((p) => p.id !== "plan");

/** Model (all providers) · reasoning effort · permissions. Plain menus: no hover-scrolling lists. */
export const ChatSettingsBar = memo(function ChatSettingsBar({
  value,
  onChange,
  device = null,
  lockAgent,
  disabled,
  permissionsOnly = false,
}: ChatSettingsBarProps) {
  const providers = useDeviceProviders(device);
  const note = providers.find((p) => p.agent === value.agent)?.note;

  // Execution mode to come back to when leaving Plan (and shown by the permissions menu meanwhile).
  const plan = value.permissionMode === "plan";
  const planBypass = plan && Boolean(value.planAutoApprove);
  const [execMode, setExecMode] = useState(() =>
    plan ? (planBypass ? "bypassPermissions" : "manual") : value.permissionMode,
  );
  useEffect(() => {
    if (value.permissionMode !== "plan") {
      setExecMode(value.permissionMode);
    } else if (value.planAutoApprove) {
      setExecMode("bypassPermissions");
    } else {
      setExecMode((prev) => (prev === "bypassPermissions" ? "manual" : prev));
    }
  }, [value.permissionMode, value.planAutoApprove]);
  const shownMode = plan ? (planBypass ? "bypassPermissions" : execMode) : value.permissionMode;
  const bypassActive = (!plan && value.permissionMode === "bypassPermissions") || planBypass;
  const deferredInPlan = plan && !planBypass;

  const togglePlan = (next: boolean) =>
    onChange(
      next
        ? { ...value, permissionMode: "plan", planAutoApprove: execMode === "bypassPermissions" }
        : { ...value, permissionMode: execMode, planAutoApprove: false },
    );
  // Maj+Tab in the message box (latest props through a ref: the listener is registered once).
  const toggleRef = useRef(() => {});
  toggleRef.current = () => {
    if (!disabled && value.agent !== "generic") togglePlan(!plan);
  };
  useEffect(() => {
    const handler = () => toggleRef.current();
    window.addEventListener(TOGGLE_PLAN_EVENT, handler);
    return () => window.removeEventListener(TOGGLE_PLAN_EVENT, handler);
  }, []);

  const handleModelChange = (agent: AgentKind, next: ModelInfo | null) => {
    // Keep the effort only if the new model explicitly supports it.
    const currentEffort = effectiveEffort(providers, value.agent, value.model, value.effort);
    const { model, effort } = pickModelChoice(next, currentEffort);
    onChange({ ...value, agent, model, effort });
  };

  return (
    <>
      {permissionsOnly ? null : IS_PHONE_APP ? (
        <MobileModelEffortSheet
          agent={value.agent}
          model={value.model}
          effort={value.effort}
          device={device}
          lockAgent={lockAgent}
          disabled={disabled}
          onChangeModel={handleModelChange}
          onChangeEffort={(effort, model) => onChange({ ...value, effort, model })}
        />
      ) : (
        <ModelPicker
          agent={value.agent}
          model={value.model}
          device={device}
          lockAgent={lockAgent}
          disabled={disabled}
          onChange={handleModelChange}
        />
      )}

      {/* Generic CLIs: no reasoning level nor permission prompts. */}
      {value.agent !== "generic" && (
        <>
          {!IS_PHONE_APP && !permissionsOnly && (
            <EffortPicker
              agent={value.agent}
              model={value.model}
              effort={value.effort}
              device={device}
              className={TRIGGER}
              disabled={disabled}
              onChange={(effort, model) => onChange({ ...value, effort, model })}
            />
          )}

          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button
                variant="ghost"
                size="sm"
                className={cn(
                  TRIGGER,
                  bypassActive && "text-warn hover:text-warn",
                  deferredInPlan && "opacity-60 hover:opacity-100",
                )}
                disabled={disabled}
                title={
                  deferredInPlan ? t("chat.planModeTriggerHint") : `${t("chat.permissions")} · ${permissionLabel(shownMode)}`
                }
                aria-label={t("chat.permissions")}
              >
                <ShieldCheck className="size-3.5" />
                <span className="in-[[data-fit~='4']]:hidden">{permissionLabel(shownMode)}</span>
                <ChevronDown className="size-3.5 opacity-60 in-[[data-fit~='5']]:hidden" />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="start" className="w-72 max-w-[calc(100vw-2rem)]">
              <DropdownMenuLabel className="text-xs text-muted-foreground">{t("chat.permissions")}</DropdownMenuLabel>
              <DropdownMenuRadioGroup
                value={shownMode}
                onValueChange={(v) => {
                  if (plan) {
                    if (v === "bypassPermissions") {
                      if (!value.planAutoApprove) {
                        onChange({ ...value, permissionMode: "plan", planAutoApprove: true });
                      }
                    } else {
                      setExecMode(v);
                      if (value.planAutoApprove) {
                        onChange({ ...value, permissionMode: "plan", planAutoApprove: false });
                      }
                    }
                  } else {
                    onChange({ ...value, permissionMode: v, planAutoApprove: false });
                  }
                }}
              >
                {EXEC_MODES.map((p) => (
                  <DropdownMenuRadioItem key={p.id} value={p.id} className="items-start py-1.5">
                    <div className="flex flex-col">
                      <span className={p.id === "bypassPermissions" ? "text-warn" : undefined}>{p.label}</span>
                      <span className="text-xs text-muted-foreground">{p.hint}</span>
                    </div>
                  </DropdownMenuRadioItem>
                ))}
              </DropdownMenuRadioGroup>
              {plan && (
                <>
                  <DropdownMenuSeparator />
                  <p className="px-2 py-1.5 text-xs text-muted-foreground">
                    {t(planBypass ? "chat.planBypassActiveNote" : "chat.planModeActiveNote")}
                  </p>
                </>
              )}
              {note && !permissionsOnly && (
                <>
                  <DropdownMenuSeparator />
                  <p className="px-2 py-1.5 text-xs text-muted-foreground">{note}</p>
                </>
              )}
            </DropdownMenuContent>
          </DropdownMenu>

          <ModeSwitch plan={plan} onChange={togglePlan} disabled={disabled} />
        </>
      )}
    </>
  );
});
