import { memo, useState } from "react";
import { Brain, Check, ChevronDown, RefreshCw, X } from "lucide-react";
import { cn } from "cn";
import type { AgentKind } from "@/bindings/AgentKind";
import type { ModelInfo } from "@/bindings/ModelInfo";
import { AgentLogo, VendorLogo } from "@/components/ui/AgentLogo";
import { Button } from "@/components/ui/button";
import {
  Sheet,
  SheetClose,
  SheetContent,
  SheetDescription,
  SheetTitle,
  SheetTrigger,
} from "@/components/ui/sheet";
import { t } from "@/i18n";
import { AGENTS } from "@/lib/agents";
import { describeEffortControl, effectiveEffort, resolveModelId } from "@/lib/modelEffort";
import { effortLabel } from "@/lib/models";
import { findModel, useDeviceModelsLoading, useDeviceProviders, useModels } from "@/stores/models";

interface MobileModelEffortSheetProps {
  agent: AgentKind;
  model: string | null;
  effort: string | null;
  /** `model` null = provider default. */
  onChangeModel: (agent: AgentKind, model: ModelInfo | null) => void;
  /** New reasoning level and concrete model id (Antigravity families encode effort in the model id). */
  onChangeEffort: (effort: string | null, model: string | null) => void;
  /** Remote device node id, or null for this PC. */
  device?: string | null;
  /** Existing chat: provider locked (only show this chat's provider). */
  lockAgent?: boolean;
  disabled?: boolean;
}

/**
 * Combined model + reasoning selector for phones: opens a bottom sheet with no search input so the soft keyboard
 * never pops up unexpectedly.
 */
export const MobileModelEffortSheet = memo(function MobileModelEffortSheet({
  agent,
  model,
  effort,
  onChangeModel,
  onChangeEffort,
  device = null,
  lockAgent,
  disabled,
}: MobileModelEffortSheetProps) {
  const [open, setOpen] = useState(false);
  const providers = useDeviceProviders(device);
  const loading = useDeviceModelsLoading(device);

  const current = findModel(providers, agent, model);
  const modelLabel = current?.label ?? model ?? t("chat.agentDefault", { agent: AGENTS[agent].label });
  const control = describeEffortControl(providers, agent, model);
  const shownEffort = effectiveEffort(providers, agent, model, effort);

  // On existing chats, hide other providers instead of filling the small screen with disabled rows.
  const visibleProviders = lockAgent ? providers.filter((p) => p.agent === agent) : providers;
  const summary =
    control.supported && shownEffort
      ? `${modelLabel} · ${effortLabel(shownEffort)}`
      : modelLabel;

  const pickModel = (nextAgent: AgentKind, nextModel: ModelInfo | null) => {
    onChangeModel(nextAgent, nextModel);
    // If the chosen model has no reasoning options, the user is done immediately.
    if (nextModel && nextModel.efforts.length === 0) {
      setOpen(false);
    }
  };

  const pickEffort = (next: string | null) => {
    const resolved = control.isFamily && control.model ? resolveModelId(control.model, next) : model;
    onChangeEffort(next, resolved);
  };

  return (
    <Sheet open={open} onOpenChange={setOpen}>
      <SheetTrigger asChild>
        <Button
          variant="ghost"
          size="sm"
          disabled={disabled}
          aria-label={control.supported ? t("chat.modelAndReasoning") : t("chat.model")}
          className="h-7 min-w-0 max-w-[235px] gap-1.5 px-2 text-xs font-normal text-muted-foreground transition-colors duration-150 hover:text-foreground [&>svg:last-child]:transition-transform [&>svg:last-child]:duration-150 data-[state=open]:[&>svg:last-child]:rotate-180"
        >
          {current ? <VendorLogo vendor={current.vendor} size={14} /> : <AgentLogo agent={agent} size={14} />}
          <span className="truncate">{modelLabel}</span>
          {control.supported && shownEffort && (
            <span className="shrink-0 text-muted-foreground/75">· {effortLabel(shownEffort)}</span>
          )}
          <ChevronDown className="size-3.5 shrink-0 opacity-60" />
        </Button>
      </SheetTrigger>

      <SheetContent
        side="bottom"
        showCloseButton={false}
        onOpenAutoFocus={(e) => e.preventDefault()}
        // React events bubble through the portal into InputGroupAddon, which would focus the composer textarea.
        onClick={(e) => e.stopPropagation()}
        className="mobile-bottom flex max-h-[82vh] flex-col gap-0 rounded-t-2xl p-0"
      >
        <div className="mx-auto mt-2 h-1 w-9 shrink-0 rounded-full bg-muted-foreground/30" aria-hidden />

        <div className="flex items-center justify-between gap-2 border-b px-4 pt-2.5 pb-3">
          <div className="min-w-0 flex-1">
            <SheetTitle className="text-sm font-semibold">
              {control.supported ? t("chat.modelAndReasoning") : t("chat.model")}
            </SheetTitle>
            <SheetDescription className="truncate text-xs">{summary}</SheetDescription>
          </div>
          <div className="flex shrink-0 items-center gap-1">
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={t("chat.refresh")}
              onClick={() => void useModels.getState().loadFor(device, true)}
              disabled={loading}
              className="text-muted-foreground"
            >
              <RefreshCw className={cn("size-4", loading && "animate-spin")} />
            </Button>
            <SheetClose asChild>
              <Button type="button" variant="ghost" size="icon-sm" aria-label={t("common.close")}>
                <X className="size-4" />
              </Button>
            </SheetClose>
          </div>
        </div>

        <div className="min-h-0 flex-1 overflow-y-auto px-3 py-2">
          {visibleProviders.length === 0 ? (
            <p className="py-8 text-center text-xs text-muted-foreground">
              {loading ? t("chat.loadingModels") : t("chat.noModel")}
            </p>
          ) : (
            <div className="flex flex-col gap-3">
              {visibleProviders.map((p) => {
                const locked = Boolean(lockAgent) && p.agent !== agent;
                const rowDisabled = locked || !p.available;
                return (
                  <section key={p.agent} className="flex flex-col gap-0.5">
                    <div className="flex items-center gap-1.5 px-2 py-1 text-xs font-medium text-muted-foreground">
                      <AgentLogo agent={p.agent} size={12} />
                      <span>{p.label}</span>
                      {!p.available && <span className="font-normal text-destructive">· {t("chat.notInstalled")}</span>}
                    </div>

                    <button
                      type="button"
                      disabled={rowDisabled}
                      onClick={() => pickModel(p.agent, null)}
                      className={cn(
                        "flex min-h-10 w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-sm transition-colors",
                        p.agent === agent && model === null ? "bg-accent text-foreground" : "text-foreground/90 active:bg-accent/70",
                        rowDisabled && "opacity-45",
                      )}
                    >
                      <AgentLogo agent={p.agent} size={15} />
                      <span className="min-w-0 flex-1 truncate">{t("chat.defaultModelItem")}</span>
                      <Check className={cn("size-4 shrink-0", p.agent === agent && model === null ? "opacity-100" : "opacity-0")} />
                    </button>

                    {p.models.map((m) => {
                      const selected = p.agent === agent && current?.id === m.id;
                      const detail = [
                        m.hint,
                        m.effortModels ? t("chat.reasoningLevels", { n: m.efforts.length }) : null,
                      ]
                        .filter(Boolean)
                        .join(" · ");
                      return (
                        <button
                          key={m.id}
                          type="button"
                          disabled={rowDisabled}
                          onClick={() => pickModel(p.agent, m)}
                          className={cn(
                            "flex min-h-10 w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-sm transition-colors",
                            selected ? "bg-accent text-foreground" : "text-foreground/90 active:bg-accent/70",
                            rowDisabled && "opacity-45",
                          )}
                        >
                          <VendorLogo vendor={m.vendor} size={15} />
                          <div className="flex min-w-0 flex-1 flex-col">
                            <span className="truncate">{m.label}</span>
                            {detail && <span className="truncate text-xs text-muted-foreground">{detail}</span>}
                          </div>
                          <Check className={cn("size-4 shrink-0", selected ? "opacity-100" : "opacity-0")} />
                        </button>
                      );
                    })}
                  </section>
                );
              })}

              {lockAgent && (
                <p className="px-2 pb-1 text-center text-[11px] text-muted-foreground">
                  {t("chat.changeProviderNewChat")}
                </p>
              )}
            </div>
          )}
        </div>

        {control.supported && (
          <div className="shrink-0 border-t bg-popover px-4 pt-3 pb-3">
            <div className="mb-2 flex items-center gap-1.5 text-xs font-medium text-muted-foreground">
              <Brain className="size-3.5" aria-hidden />
              <span>{t("chat.reasoning")}</span>
            </div>
            <div className="flex flex-wrap gap-1.5" role="radiogroup" aria-label={t("chat.reasoningLevel")}>
              {!control.isFamily && (
                <button
                  type="button"
                  role="radio"
                  aria-checked={shownEffort === null}
                  onClick={() => pickEffort(null)}
                  className={cn(
                    "min-h-8 rounded-lg px-3 text-xs transition-colors",
                    shownEffort === null
                      ? "bg-foreground font-medium text-background"
                      : "bg-muted/70 text-muted-foreground active:bg-accent",
                  )}
                >
                  {t("chat.byDefault")}
                  {control.defaultEffort ? ` (${effortLabel(control.defaultEffort)})` : ""}
                </button>
              )}
              {control.efforts.map((level) => {
                const active = shownEffort === level;
                return (
                  <button
                    key={level}
                    type="button"
                    role="radio"
                    aria-checked={active}
                    onClick={() => pickEffort(level)}
                    className={cn(
                      "min-h-8 rounded-lg px-3 text-xs transition-colors",
                      active
                        ? "bg-foreground font-medium text-background"
                        : "bg-muted/70 text-muted-foreground active:bg-accent",
                    )}
                  >
                    {effortLabel(level)}
                  </button>
                );
              })}
            </div>
          </div>
        )}
      </SheetContent>
    </Sheet>
  );
});
