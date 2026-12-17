import { useEffect, useMemo, useState } from "react";
import { Blocks, BookOpen, ExternalLink, FolderKanban, Package, Plug } from "lucide-react";
import { cn } from "cn";
import type { AgentKind } from "@/bindings/AgentKind";
import type { SkillEntry } from "@/bindings/SkillEntry";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Popover,
  PopoverContent,
  PopoverDescription,
  PopoverHeader,
  PopoverTitle,
  PopoverTrigger,
} from "@/components/ui/popover";
import { Separator } from "@/components/ui/separator";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { t } from "@/i18n";
import { agentMeta } from "@/lib/agents";
import { IS_PHONE_APP } from "@/lib/platform";
import { extensionsCacheKey, useExtensions } from "@/stores/extensions";
import { useUi } from "@/stores/ui";
import { pluginSkillKey, scopeLabel } from "./extensionMeta";
import { SkillPreviewDialog } from "./SkillPreviewDialog";

interface ExtensionsIndicatorProps {
  threadId: string;
  agent: AgentKind;
  projectId: string | null;
  device: string | null;
  /** Icon-only trigger for narrow phone headers. */
  compact?: boolean;
}

export function ExtensionsIndicator({ threadId, agent, projectId, device, compact }: ExtensionsIndicatorProps) {
  const [open, setOpen] = useState(false);
  const [previewSkill, setPreviewSkill] = useState<SkillEntry | null>(null);

  const query = useMemo(() => ({ threadId, agent, device }), [threadId, agent, device]);
  const cacheKey = extensionsCacheKey(query);
  const entry = useExtensions((s) => s.entries[cacheKey]);

  useEffect(() => {
    setOpen(false);
    setPreviewSkill(null);
    if (agent === "generic") return;
    void useExtensions.getState().load(query);
  }, [agent, query]);

  if (agent === "generic") return null;

  const snapshot = entry?.snapshot ?? null;
  if (!snapshot) return null;

  const mcps = snapshot.mcps ?? [];
  const plugins = snapshot.plugins ?? [];
  const skills = snapshot.skills ?? [];

  const activeMcps = mcps.filter((m) => m.overriddenBy === null && m.enabled !== false);
  const activePlugins = plugins.filter((p) => p.enabled !== false && p.scope !== "builtin");
  // Skills shipped by an installed plugin are summed up by their plugin's line.
  const pluginKeys = new Set(plugins.map((p) => pluginSkillKey(p.agent, p.name)));
  const customSkills = skills.filter(
    (s) =>
      s.overriddenBy === null &&
      s.scope !== "builtin" &&
      !(s.scope === "plugin" && s.pluginName !== null && pluginKeys.has(pluginSkillKey(s.agent, s.pluginName))),
  );
  const builtinCount = skills.filter((s) => s.overriddenBy === null && s.scope === "builtin").length;

  const totalCount = activePlugins.length + activeMcps.length + customSkills.length;
  if (totalCount === 0 && builtinCount === 0) return null;

  const handleOpenProject = () => {
    if (!projectId) return;
    setOpen(false);
    useUi.getState().openProject(projectId, "extensions");
  };

  const handleOpenSettings = () => {
    setOpen(false);
    useUi.getState().openSettings("extensions");
  };

  return (
    <>
      <Popover open={open} onOpenChange={setOpen}>
        {compact ? (
          <PopoverTrigger asChild>
            <Button
              variant="ghost"
              size="icon-sm"
              aria-label={t("extensions.indicatorAria", {
                plugins: activePlugins.length,
                mcp: activeMcps.length,
                skills: customSkills.length,
              })}
              className="relative size-8 text-muted-foreground animate-in fade-in-0 duration-150"
            >
              <Blocks className="size-4" aria-hidden />
              {totalCount > 0 && (
                <span className="absolute top-0.5 right-0.5 flex h-3.5 min-w-3.5 items-center justify-center rounded-full bg-muted px-0.5 font-mono text-[9px] leading-none tabular-nums text-foreground">
                  {totalCount}
                </span>
              )}
            </Button>
          </PopoverTrigger>
        ) : (
          <Tooltip>
            <TooltipTrigger asChild>
              <PopoverTrigger asChild>
                <Button
                  variant="ghost"
                  size="sm"
                  aria-label={t("extensions.indicatorAria", {
                    plugins: activePlugins.length,
                    mcp: activeMcps.length,
                    skills: customSkills.length,
                  })}
                  className="animate-in fade-in-0 duration-150"
                >
                  <Blocks aria-hidden />
                  <span className="hidden md:inline">{t("extensions.indicatorButton")}</span>
                  <span className="rounded-full bg-muted px-1.5 font-mono text-[10px] tabular-nums text-muted-foreground">
                    {totalCount}
                  </span>
                </Button>
              </PopoverTrigger>
            </TooltipTrigger>
            <TooltipContent>{t("extensions.indicatorTooltip")}</TooltipContent>
          </Tooltip>
        )}

        <PopoverContent align="end" className="w-[380px] max-w-[calc(100vw-2rem)] gap-0 p-0">
          <PopoverHeader className="border-b p-3">
            <PopoverTitle>{t("extensions.indicatorTitle")}</PopoverTitle>
            <PopoverDescription className="text-xs">
              {t("extensions.indicatorSubtitle", { agent: agentMeta(agent).label })}
              {device && <span className="block text-[11px] text-muted-foreground/80">{t("extensions.indicatorRemoteNote")}</span>}
            </PopoverDescription>
          </PopoverHeader>

          <div className="flex max-h-80 min-w-0 flex-col gap-3 overflow-y-auto p-3">
            <section className="flex min-w-0 flex-col gap-1.5">
              <div className="flex items-center gap-1.5 text-[11px] font-medium uppercase tracking-wider text-muted-foreground">
                <Package className="size-3 shrink-0" aria-hidden />
                <span>{t("extensions.indicatorPluginsHeading", { n: activePlugins.length })}</span>
              </div>
              {activePlugins.length === 0 ? (
                <p className="text-xs text-muted-foreground">{t("extensions.indicatorNonePlugins")}</p>
              ) : (
                <ul className="flex min-w-0 flex-col gap-1">
                  {activePlugins.map((p) => (
                    <li
                      key={`${p.scope}:${p.id}`}
                      className="flex min-w-0 items-center justify-between gap-2 rounded-md bg-muted/40 px-2 py-1 text-xs"
                    >
                      <span className="truncate text-foreground">{p.displayName ?? p.name}</span>
                      {p.components.skills > 0 && (
                        <Badge variant="outline" className="shrink-0 text-[10px]">
                          {t("extensions.pluginSkills", { n: p.components.skills })}
                        </Badge>
                      )}
                    </li>
                  ))}
                </ul>
              )}
            </section>

            <Separator />

            <section className="flex min-w-0 flex-col gap-1.5">
              <div className="flex items-center gap-1.5 text-[11px] font-medium uppercase tracking-wider text-muted-foreground">
                <Plug className="size-3 shrink-0" aria-hidden />
                <span>{t("extensions.indicatorMcpHeading", { n: activeMcps.length })}</span>
              </div>
              {activeMcps.length === 0 ? (
                <p className="text-xs text-muted-foreground">{t("extensions.indicatorNoneMcp")}</p>
              ) : (
                <ul className="flex min-w-0 flex-col gap-1">
                  {activeMcps.map((m) => (
                    <li
                      key={`${m.scope}:${m.name}`}
                      className="flex min-w-0 items-center justify-between gap-2 rounded-md bg-muted/40 px-2 py-1 text-xs"
                    >
                      <span className="flex min-w-0 items-center gap-1.5">
                        <span
                          className={cn(
                            "size-1.5 shrink-0 rounded-full",
                            m.enabled === true ? "bg-ok" : "bg-warn",
                          )}
                          aria-hidden
                        />
                        <code className="truncate font-mono text-foreground">{m.name}</code>
                      </span>
                      <Badge variant="outline" className="shrink-0 text-[10px]">
                        {m.managedByNeuron ? t("extensions.scopeNeuron") : scopeLabel(m.scope)}
                      </Badge>
                    </li>
                  ))}
                </ul>
              )}
            </section>

            <Separator />

            <section className="flex min-w-0 flex-col gap-1.5">
              <div className="flex items-center gap-1.5 text-[11px] font-medium uppercase tracking-wider text-muted-foreground">
                <BookOpen className="size-3 shrink-0" aria-hidden />
                <span>{t("extensions.indicatorSkillsHeading", { n: customSkills.length })}</span>
              </div>
              {customSkills.length === 0 ? (
                <p className="text-xs text-muted-foreground">{t("extensions.indicatorNoneSkills")}</p>
              ) : (
                <ul className="flex min-w-0 flex-col gap-1">
                  {customSkills.map((s) => (
                    <li key={`${s.scope}:${s.filePath}`}>
                      <button
                        type="button"
                        onClick={() => {
                          setOpen(false);
                          setPreviewSkill(s);
                        }}
                        className="flex w-full min-w-0 cursor-pointer items-center justify-between gap-2 rounded-md bg-muted/40 px-2 py-1 text-left text-xs transition-colors hover:bg-accent"
                      >
                        <code className="truncate font-mono text-foreground">{s.name}</code>
                        <Badge variant="outline" className="shrink-0 text-[10px]">
                          {scopeLabel(s.scope)}
                        </Badge>
                      </button>
                    </li>
                  ))}
                </ul>
              )}
              {builtinCount > 0 && (
                <p className="text-[11px] text-muted-foreground">
                  {t("extensions.indicatorBuiltinNote", { n: builtinCount })}
                </p>
              )}
            </section>
          </div>

          {!IS_PHONE_APP && (
            <div className="flex flex-wrap items-center justify-end gap-1.5 border-t p-2">
              {projectId && (
                <Button variant="ghost" size="xs" onClick={handleOpenProject}>
                  <FolderKanban className="size-3.5" aria-hidden />
                  <span>{t("extensions.indicatorOpenProject")}</span>
                </Button>
              )}
              <Button variant="ghost" size="xs" onClick={handleOpenSettings}>
                <ExternalLink className="size-3.5" aria-hidden />
                <span>{t("extensions.indicatorOpenSettings")}</span>
              </Button>
            </div>
          )}
        </PopoverContent>
      </Popover>

      <SkillPreviewDialog
        skill={previewSkill}
        onOpenChange={(isOpen) => {
          if (!isOpen) setPreviewSkill(null);
        }}
        projectId={projectId}
        threadId={threadId}
        device={device}
      />
    </>
  );
}
