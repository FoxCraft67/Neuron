import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  AlertCircle,
  Blocks,
  BookOpen,
  Check,
  ChevronRight,
  Copy,
  Eye,
  FileCode2,
  FolderOpen,
  Globe,
  KeyRound,
  Link2,
  Loader2,
  Plug,
  Plus,
  RefreshCw,
  Search,
  Sparkles,
  Terminal,
  Trash2,
  TriangleAlert,
  X,
} from "lucide-react";
import { cn } from "cn";
import type { AgentKind } from "@/bindings/AgentKind";
import type { ExtensionLocation } from "@/bindings/ExtensionLocation";
import type { McpHealthResult } from "@/bindings/McpHealthResult";
import type { McpServerEntry } from "@/bindings/McpServerEntry";
import type { SkillEntry } from "@/bindings/SkillEntry";
import { Alert, AlertAction, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { AgentLogo } from "@/components/ui/AgentLogo";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardAction,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Skeleton } from "@/components/ui/skeleton";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { t } from "@/i18n";
import { AGENTS } from "@/lib/agents";
import { ipc, ipcErrorMessage } from "@/lib/ipc";
import { extensionsCacheKey, useExtensions } from "@/stores/extensions";
import { toast } from "@/stores/toast";
import { CardEmpty } from "@/views/project/CardEmpty";
import { CardSectionLabel } from "@/views/project/CardSectionLabel";
import { SettingSwitch } from "@/views/settings/SettingSwitch";
import { AddMcpDialog } from "./AddMcpDialog";
import { CreateSkillDialog } from "./CreateSkillDialog";
import {
  EXTENSION_AGENTS,
  formatTransport,
  isProjectScope,
  matchesMcpQuery,
  matchesSkillQuery,
  scopeLabel,
} from "./extensionMeta";
import { SkillPreviewDialog } from "./SkillPreviewDialog";

interface ExtensionsBrowserProps {
  mode: "global" | "project";
  projectId?: string | null;
  device?: string | null;
}

function mcpRowKey(m: McpServerEntry): string {
  return `${m.agent}:${m.scope}:${m.name}:${m.sourcePath ?? ""}`;
}

function mcpHealthKey(m: McpServerEntry): string {
  return `${m.agent}:${m.name}`;
}

export function ExtensionsBrowser({ mode, projectId = null, device = null }: ExtensionsBrowserProps) {
  const query = useMemo(
    () => ({ projectId: mode === "project" ? projectId : null, device }),
    [mode, projectId, device],
  );
  const cacheKey = extensionsCacheKey(query);
  const entry = useExtensions((s) => s.entries[cacheKey]);

  const [agentFilter, setAgentFilter] = useState<AgentKind | "all">("all");
  const [tab, setTab] = useState<"mcp" | "skills">("mcp");
  const [search, setSearch] = useState("");
  const [builtinOpen, setBuiltinOpen] = useState(false);
  const [locationsOpen, setLocationsOpen] = useState(false);
  const [previewSkill, setPreviewSkill] = useState<SkillEntry | null>(null);

  // Lot 2 management states
  const [addMcpOpen, setAddMcpOpen] = useState(false);
  const [createSkillOpen, setCreateSkillOpen] = useState(false);
  const [removeMcpTarget, setRemoveMcpTarget] = useState<McpServerEntry | null>(null);
  const [removingMcp, setRemovingMcp] = useState(false);
  const [deleteSkillTarget, setDeleteSkillTarget] = useState<SkillEntry | null>(null);
  const [deletingSkill, setDeletingSkill] = useState(false);
  const [togglingKeys, setTogglingKeys] = useState<Record<string, boolean>>({});
  const [checkingKeys, setCheckingKeys] = useState<Record<string, boolean>>({});
  const [healthByKey, setHealthByKey] = useState<Record<string, McpHealthResult>>({});

  useEffect(() => {
    void useExtensions.getState().load(query);
  }, [query]);

  const reloadAfterMutation = useCallback(() => {
    useExtensions.getState().invalidateAll();
    void useExtensions.getState().load(query, true);
  }, [query]);

  const refresh = useCallback(() => {
    setHealthByKey({});
    void useExtensions.getState().load(query, true);
  }, [query]);

  const snapshot = entry?.snapshot ?? null;
  const loading = entry?.loading ?? snapshot === null;
  const error = entry?.error ?? null;
  const normalizedSearch = search.trim().toLowerCase();
  const canManage = !device;
  const effectiveProjectId = mode === "project" ? projectId : null;

  const agentCounts = useMemo(() => {
    const counts: Record<AgentKind | "all", number> = {
      all: 0,
      claude_code: 0,
      antigravity: 0,
      codex: 0,
      generic: 0,
    };
    if (!snapshot) return counts;
    for (const m of snapshot.mcps) {
      counts.all += 1;
      counts[m.agent] += 1;
    }
    for (const s of snapshot.skills) {
      if (s.scope === "builtin") continue;
      counts.all += 1;
      counts[s.agent] += 1;
    }
    return counts;
  }, [snapshot]);

  const filteredMcps = useMemo(() => {
    if (!snapshot) return [];
    return snapshot.mcps.filter((m) => {
      if (agentFilter !== "all" && m.agent !== agentFilter) return false;
      return matchesMcpQuery(m, normalizedSearch);
    });
  }, [snapshot, agentFilter, normalizedSearch]);

  const filteredSkills = useMemo(() => {
    if (!snapshot) return [];
    return snapshot.skills.filter((s) => {
      if (agentFilter !== "all" && s.agent !== agentFilter) return false;
      return matchesSkillQuery(s, normalizedSearch);
    });
  }, [snapshot, agentFilter, normalizedSearch]);

  const customSkills = useMemo(() => filteredSkills.filter((s) => s.scope !== "builtin"), [filteredSkills]);
  const builtinSkills = useMemo(() => filteredSkills.filter((s) => s.scope === "builtin"), [filteredSkills]);

  const filteredLocations = useMemo(() => {
    if (!snapshot) return [];
    return snapshot.locations.filter((loc) => agentFilter === "all" || loc.agent === agentFilter);
  }, [snapshot, agentFilter]);

  const projectMcps = useMemo(() => filteredMcps.filter((m) => isProjectScope(m.scope)), [filteredMcps]);
  const globalMcps = useMemo(() => filteredMcps.filter((m) => !isProjectScope(m.scope)), [filteredMcps]);
  const projectSkills = useMemo(() => customSkills.filter((s) => isProjectScope(s.scope)), [customSkills]);
  const globalSkills = useMemo(() => customSkills.filter((s) => !isProjectScope(s.scope)), [customSkills]);

  const handleOpenPath = useCallback(
    async (path: string) => {
      try {
        await ipc.openExtensionPath(path, effectiveProjectId);
      } catch (err: unknown) {
        toast({
          tone: "danger",
          title: t("extensions.openFailed"),
          description: ipcErrorMessage(err),
        });
      }
    },
    [effectiveProjectId],
  );

  const handleToggleMcp = useCallback(
    async (m: McpServerEntry, nextEnabled: boolean) => {
      const k = mcpRowKey(m);
      setTogglingKeys((prev) => ({ ...prev, [k]: true }));
      try {
        await ipc.setMcpEnabled(m.agent, m.name, m.scope, nextEnabled, effectiveProjectId);
        toast({
          tone: "ok",
          title: t(nextEnabled ? "extensions.toggledEnabled" : "extensions.toggledDisabled", { name: m.name }),
        });
        setHealthByKey((prev) => {
          const copy = { ...prev };
          delete copy[mcpHealthKey(m)];
          return copy;
        });
        reloadAfterMutation();
      } catch (err: unknown) {
        toast({
          tone: "danger",
          title: t("extensions.toggleFailed"),
          description: ipcErrorMessage(err),
        });
      } finally {
        setTogglingKeys((prev) => {
          const copy = { ...prev };
          delete copy[k];
          return copy;
        });
      }
    },
    [effectiveProjectId, reloadAfterMutation],
  );

  const handleCheckHealth = useCallback(
    async (m: McpServerEntry) => {
      const k = mcpHealthKey(m);
      setCheckingKeys((prev) => ({ ...prev, [k]: true }));
      try {
        const res = await ipc.checkMcpHealth(m.agent, m.name, effectiveProjectId);
        setHealthByKey((prev) => ({ ...prev, [k]: res }));
      } catch (err: unknown) {
        toast({
          tone: "danger",
          title: t("extensions.healthFailed"),
          description: ipcErrorMessage(err),
        });
      } finally {
        setCheckingKeys((prev) => {
          const copy = { ...prev };
          delete copy[k];
          return copy;
        });
      }
    },
    [effectiveProjectId],
  );

  const confirmRemoveMcp = async () => {
    if (!removeMcpTarget || removingMcp) return;
    setRemovingMcp(true);
    try {
      await ipc.removeMcpServer(
        removeMcpTarget.agent,
        removeMcpTarget.name,
        removeMcpTarget.scope,
        effectiveProjectId,
      );
      toast({ tone: "ok", title: t("extensions.removeMcpSuccess", { name: removeMcpTarget.name }) });
      setHealthByKey((prev) => {
        const copy = { ...prev };
        delete copy[mcpHealthKey(removeMcpTarget)];
        return copy;
      });
      setRemoveMcpTarget(null);
      reloadAfterMutation();
    } catch (err: unknown) {
      toast({
        tone: "danger",
        title: t("extensions.removeMcpFailed"),
        description: ipcErrorMessage(err),
      });
    } finally {
      setRemovingMcp(false);
    }
  };

  const confirmDeleteSkill = async () => {
    if (!deleteSkillTarget || deletingSkill) return;
    setDeletingSkill(true);
    try {
      await ipc.deleteSkill(deleteSkillTarget.filePath, effectiveProjectId);
      toast({ tone: "ok", title: t("extensions.deleteSkillSuccess", { name: deleteSkillTarget.name }) });
      setDeleteSkillTarget(null);
      reloadAfterMutation();
    } catch (err: unknown) {
      toast({
        tone: "danger",
        title: t("extensions.deleteSkillFailed"),
        description: ipcErrorMessage(err),
      });
    } finally {
      setDeletingSkill(false);
    }
  };

  const renderMcpList = (list: McpServerEntry[]) => (
    <ul className="flex min-w-0 flex-col divide-y rounded-lg border bg-background/40">
      {list.map((m) => {
        const rKey = mcpRowKey(m);
        const hKey = mcpHealthKey(m);
        return (
          <McpRow
            key={rKey}
            entry={m}
            canManage={canManage}
            toggling={Boolean(togglingKeys[rKey])}
            checkingHealth={Boolean(checkingKeys[hKey])}
            health={m.overriddenBy === null ? (healthByKey[hKey] ?? null) : null}
            onOpenPath={handleOpenPath}
            onToggle={handleToggleMcp}
            onCheckHealth={handleCheckHealth}
            onRemove={setRemoveMcpTarget}
          />
        );
      })}
    </ul>
  );

  const renderSkillList = (list: SkillEntry[]) => (
    <ul className="flex min-w-0 flex-col divide-y rounded-lg border bg-background/40">
      {list.map((s) => (
        <SkillRow
          key={`${s.agent}:${s.scope}:${s.filePath}`}
          entry={s}
          canManage={canManage}
          onPreview={setPreviewSkill}
          onOpenPath={handleOpenPath}
          onDelete={setDeleteSkillTarget}
        />
      ))}
    </ul>
  );

  const showBuiltinsExpanded = builtinOpen || (normalizedSearch.length > 0 && builtinSkills.length > 0);

  return (
    <div className="flex min-w-0 flex-col gap-4">
      <Card size="sm" className="min-w-0 animate-in fade-in-0 slide-in-from-bottom-1 duration-200">
        <CardHeader>
          <CardTitle className="flex items-center gap-2">
            <Blocks className="size-4 shrink-0 text-muted-foreground" aria-hidden />
            <span>{t("extensions.title")}</span>
          </CardTitle>
          <CardDescription>
            {mode === "project" ? t("extensions.projectDescription") : t("extensions.settingsDescription")}
          </CardDescription>
          <CardAction>
            <Tooltip>
              <TooltipTrigger asChild>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-sm"
                  aria-label={t("extensions.refresh")}
                  disabled={loading}
                  onClick={refresh}
                >
                  <RefreshCw className={cn("size-4", loading && "animate-spin")} aria-hidden />
                </Button>
              </TooltipTrigger>
              <TooltipContent>{t("extensions.refresh")}</TooltipContent>
            </Tooltip>
          </CardAction>
        </CardHeader>

        <CardContent className="flex min-w-0 flex-col gap-4">
          {/* Agent filter + search toolbar */}
          <div className="flex min-w-0 flex-col gap-2.5 sm:flex-row sm:items-center sm:justify-between">
            <div className="flex flex-wrap items-center gap-1.5">
              <FilterPill
                active={agentFilter === "all"}
                onClick={() => setAgentFilter("all")}
                label={t("extensions.allAgents")}
                count={snapshot ? agentCounts.all : undefined}
              />
              {EXTENSION_AGENTS.map((agent) => (
                <FilterPill
                  key={agent}
                  active={agentFilter === agent}
                  onClick={() => setAgentFilter(agent)}
                  label={AGENTS[agent].short}
                  agent={agent}
                  count={snapshot ? agentCounts[agent] : undefined}
                />
              ))}
            </div>

            <div className="relative w-full sm:w-64">
              <Search
                className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground"
                aria-hidden
              />
              <Input
                type="search"
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                placeholder={t("extensions.searchPlaceholder")}
                className="h-8 pl-8 pr-7 text-xs"
              />
              {search && (
                <button
                  type="button"
                  onClick={() => setSearch("")}
                  aria-label={t("common.close")}
                  className="absolute top-1/2 right-2 -translate-y-1/2 rounded-sm text-muted-foreground hover:text-foreground"
                >
                  <X className="size-3.5" aria-hidden />
                </button>
              )}
            </div>
          </div>

          {/* Non-fatal warnings */}
          {snapshot && snapshot.warnings.length > 0 && (
            <Alert>
              <TriangleAlert aria-hidden />
              <AlertDescription className="text-xs">
                {snapshot.warnings.map((w, i) => (
                  <div key={i}>{w}</div>
                ))}
              </AlertDescription>
            </Alert>
          )}

          {/* Error state when nothing loaded */}
          {error !== null && snapshot === null ? (
            <Alert variant="destructive" className="has-data-[slot=alert-action]:pr-28">
              <AlertCircle aria-hidden />
              <AlertTitle>{t("extensions.loadFailed")}</AlertTitle>
              <AlertDescription>{error}</AlertDescription>
              <AlertAction>
                <Button type="button" size="xs" variant="outline" onClick={refresh}>
                  {t("common.retry")}
                </Button>
              </AlertAction>
            </Alert>
          ) : loading && snapshot === null ? (
            <div className="flex flex-col gap-2.5 py-2">
              <Skeleton className="h-9 w-56" />
              <Skeleton className="h-16 w-full" />
              <Skeleton className="h-16 w-full" />
              <Skeleton className="h-16 w-full" />
            </div>
          ) : (
            <Tabs
              value={tab}
              onValueChange={(v) => {
                if (v === "mcp" || v === "skills") setTab(v);
              }}
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <TabsList>
                  <TabsTrigger value="mcp" className="gap-1.5">
                    <Plug className="size-3.5" aria-hidden />
                    <span>{t("extensions.tabMcp")}</span>
                    <CountPill value={filteredMcps.length} />
                  </TabsTrigger>
                  <TabsTrigger value="skills" className="gap-1.5">
                    <BookOpen className="size-3.5" aria-hidden />
                    <span>{t("extensions.tabSkills")}</span>
                    <CountPill value={customSkills.length} />
                  </TabsTrigger>
                </TabsList>

                {canManage &&
                  (tab === "mcp" ? (
                    <Button type="button" size="sm" variant="outline" onClick={() => setAddMcpOpen(true)}>
                      <Plus className="size-3.5" aria-hidden />
                      <span>{t("extensions.addMcpButton")}</span>
                    </Button>
                  ) : (
                    <Button type="button" size="sm" variant="outline" onClick={() => setCreateSkillOpen(true)}>
                      <Plus className="size-3.5" aria-hidden />
                      <span>{t("extensions.createSkillButton")}</span>
                    </Button>
                  ))}
              </div>

              <TabsContent value="mcp" className="mt-3 flex min-w-0 flex-col gap-4">
                {mode === "project" ? (
                  <>
                    <section className="flex min-w-0 flex-col gap-2">
                      <CardSectionLabel>{t("extensions.groupProject")}</CardSectionLabel>
                      {projectMcps.length === 0 ? (
                        <CardEmpty icon={Plug}>
                          {normalizedSearch
                            ? t("extensions.emptySearch", { query: search.trim() })
                            : t("extensions.emptyMcpProject")}
                        </CardEmpty>
                      ) : (
                        renderMcpList(projectMcps)
                      )}
                    </section>

                    {globalMcps.length > 0 && (
                      <section className="flex min-w-0 flex-col gap-2">
                        <CardSectionLabel>{t("extensions.groupGlobal")}</CardSectionLabel>
                        {renderMcpList(globalMcps)}
                      </section>
                    )}
                  </>
                ) : filteredMcps.length === 0 ? (
                  <CardEmpty icon={Plug}>
                    {normalizedSearch
                      ? t("extensions.emptySearch", { query: search.trim() })
                      : t("extensions.emptyMcpGlobal")}
                  </CardEmpty>
                ) : (
                  renderMcpList(filteredMcps)
                )}
              </TabsContent>

              <TabsContent value="skills" className="mt-3 flex min-w-0 flex-col gap-4">
                {mode === "project" ? (
                  <>
                    <section className="flex min-w-0 flex-col gap-2">
                      <CardSectionLabel>{t("extensions.groupProject")}</CardSectionLabel>
                      {projectSkills.length === 0 ? (
                        <CardEmpty icon={BookOpen}>
                          {normalizedSearch
                            ? t("extensions.emptySearch", { query: search.trim() })
                            : t("extensions.emptySkillsProject")}
                        </CardEmpty>
                      ) : (
                        renderSkillList(projectSkills)
                      )}
                    </section>

                    {globalSkills.length > 0 && (
                      <section className="flex min-w-0 flex-col gap-2">
                        <CardSectionLabel>{t("extensions.groupGlobal")}</CardSectionLabel>
                        {renderSkillList(globalSkills)}
                      </section>
                    )}
                  </>
                ) : customSkills.length === 0 ? (
                  <CardEmpty icon={BookOpen}>
                    {normalizedSearch
                      ? t("extensions.emptySearch", { query: search.trim() })
                      : t("extensions.emptySkillsGlobal")}
                  </CardEmpty>
                ) : (
                  renderSkillList(customSkills)
                )}

                {builtinSkills.length > 0 && (
                  <Collapsible open={showBuiltinsExpanded} onOpenChange={setBuiltinOpen}>
                    <CollapsibleTrigger asChild>
                      <button
                        type="button"
                        className="group flex w-full cursor-pointer items-center gap-1.5 rounded-md py-1 text-left text-xs font-medium text-muted-foreground transition-colors hover:text-foreground"
                      >
                        <ChevronRight
                          className="size-3.5 shrink-0 transition-transform duration-150 group-data-[state=open]:rotate-90"
                          aria-hidden
                        />
                        <Sparkles className="size-3.5 shrink-0" aria-hidden />
                        <span>{t("extensions.groupBuiltin", { n: builtinSkills.length })}</span>
                      </button>
                    </CollapsibleTrigger>
                    <CollapsibleContent className="pt-2">{renderSkillList(builtinSkills)}</CollapsibleContent>
                  </Collapsible>
                )}
              </TabsContent>
            </Tabs>
          )}
        </CardContent>
      </Card>

      {/* Collapsible inspected paths card */}
      {filteredLocations.length > 0 && (
        <Card size="sm" className="min-w-0">
          <Collapsible open={locationsOpen} onOpenChange={setLocationsOpen}>
            <CardHeader className="py-3">
              <CollapsibleTrigger asChild>
                <button
                  type="button"
                  className="group flex w-full cursor-pointer items-center justify-between gap-2 text-left outline-none"
                >
                  <div className="flex min-w-0 flex-col gap-0.5">
                    <CardTitle className="flex items-center gap-2 text-sm">
                      <ChevronRight
                        className="size-4 shrink-0 text-muted-foreground transition-transform duration-150 group-data-[state=open]:rotate-90"
                        aria-hidden
                      />
                      <span>{t("extensions.locationsTitle")}</span>
                      <CountPill value={filteredLocations.filter((l) => l.exists).length} />
                    </CardTitle>
                    <CardDescription className="pl-6 text-xs">
                      {t("extensions.locationsDescription")}
                    </CardDescription>
                  </div>
                </button>
              </CollapsibleTrigger>
            </CardHeader>
            <CollapsibleContent>
              <CardContent className="pt-0">
                <ul className="flex min-w-0 flex-col divide-y rounded-lg border bg-background/40">
                  {filteredLocations.map((loc) => (
                    <LocationRow
                      key={`${loc.agent}:${loc.kind}:${loc.path}`}
                      loc={loc}
                      canOpenLocal={canManage}
                      onOpenPath={handleOpenPath}
                    />
                  ))}
                </ul>
              </CardContent>
            </CollapsibleContent>
          </Collapsible>
        </Card>
      )}

      {/* Skill Markdown preview */}
      <SkillPreviewDialog
        skill={previewSkill}
        onOpenChange={(open) => {
          if (!open) setPreviewSkill(null);
        }}
        projectId={effectiveProjectId}
        device={device}
      />

      {/* Add MCP dialog */}
      {canManage && (
        <AddMcpDialog
          open={addMcpOpen}
          onOpenChange={setAddMcpOpen}
          defaultAgent={agentFilter}
          mode={mode}
          projectId={effectiveProjectId}
          onAdded={reloadAfterMutation}
        />
      )}

      {/* Create Skill dialog */}
      {canManage && (
        <CreateSkillDialog
          open={createSkillOpen}
          onOpenChange={setCreateSkillOpen}
          defaultAgent={agentFilter}
          mode={mode}
          projectId={effectiveProjectId}
          onCreated={reloadAfterMutation}
        />
      )}

      {/* Confirm MCP removal */}
      <Dialog
        open={removeMcpTarget !== null}
        onOpenChange={(open) => {
          if (!open && !removingMcp) setRemoveMcpTarget(null);
        }}
      >
        <DialogContent className="sm:max-w-md">
          {removeMcpTarget && (
            <>
              <DialogHeader>
                <DialogTitle>{t("extensions.removeMcpTitle", { name: removeMcpTarget.name })}</DialogTitle>
                <DialogDescription>
                  {t("extensions.removeMcpDescription", {
                    agent: AGENTS[removeMcpTarget.agent].label,
                    scope: scopeLabel(removeMcpTarget.scope),
                  })}
                </DialogDescription>
              </DialogHeader>
              <DialogFooter>
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => setRemoveMcpTarget(null)}
                  disabled={removingMcp}
                >
                  {t("common.cancel")}
                </Button>
                <Button
                  type="button"
                  variant="destructive"
                  onClick={() => void confirmRemoveMcp()}
                  disabled={removingMcp}
                >
                  {removingMcp && <Loader2 className="size-3.5 animate-spin" aria-hidden />}
                  <span>{removingMcp ? t("extensions.removeMcpRemoving") : t("extensions.removeMcpConfirm")}</span>
                </Button>
              </DialogFooter>
            </>
          )}
        </DialogContent>
      </Dialog>

      {/* Confirm Skill deletion */}
      <Dialog
        open={deleteSkillTarget !== null}
        onOpenChange={(open) => {
          if (!open && !deletingSkill) setDeleteSkillTarget(null);
        }}
      >
        <DialogContent className="sm:max-w-md">
          {deleteSkillTarget && (
            <>
              <DialogHeader>
                <DialogTitle>
                  {t(
                    deleteSkillTarget.isSymlink
                      ? "extensions.deleteSkillTitleSymlink"
                      : "extensions.deleteSkillTitle",
                    { name: deleteSkillTarget.name },
                  )}
                </DialogTitle>
                <DialogDescription className="break-words">
                  {t(
                    deleteSkillTarget.isSymlink
                      ? "extensions.deleteSkillDescriptionSymlink"
                      : "extensions.deleteSkillDescription",
                    { path: deleteSkillTarget.dirPath },
                  )}
                </DialogDescription>
              </DialogHeader>
              <DialogFooter>
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => setDeleteSkillTarget(null)}
                  disabled={deletingSkill}
                >
                  {t("common.cancel")}
                </Button>
                <Button
                  type="button"
                  variant="destructive"
                  onClick={() => void confirmDeleteSkill()}
                  disabled={deletingSkill}
                >
                  {deletingSkill && <Loader2 className="size-3.5 animate-spin" aria-hidden />}
                  <span>
                    {deletingSkill
                      ? t("extensions.deleteSkillDeleting")
                      : t(
                          deleteSkillTarget.isSymlink
                            ? "extensions.deleteSkillConfirmSymlink"
                            : "extensions.deleteSkillConfirm",
                        )}
                  </span>
                </Button>
              </DialogFooter>
            </>
          )}
        </DialogContent>
      </Dialog>
    </div>
  );
}

function FilterPill({
  active,
  onClick,
  label,
  agent,
  count,
}: {
  active: boolean;
  onClick: () => void;
  label: string;
  agent?: AgentKind;
  count?: number;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      aria-pressed={active}
      className={cn(
        "inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-full border px-2.5 text-xs transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/50",
        active
          ? "border-foreground/20 bg-accent font-medium text-foreground"
          : "border-transparent bg-muted/50 text-muted-foreground hover:bg-accent/60 hover:text-foreground",
      )}
    >
      {agent && <AgentLogo agent={agent} size={13} className="shrink-0" />}
      <span>{label}</span>
      {count !== undefined && (
        <span className="font-mono text-[10px] tabular-nums text-muted-foreground">{count}</span>
      )}
    </button>
  );
}

function CountPill({ value }: { value: number }) {
  return (
    <span className="rounded-full bg-muted px-1.5 font-mono text-[10px] tabular-nums text-muted-foreground">
      {value}
    </span>
  );
}

function McpRow({
  entry,
  canManage,
  toggling,
  checkingHealth,
  health,
  onOpenPath,
  onToggle,
  onCheckHealth,
  onRemove,
}: {
  entry: McpServerEntry;
  canManage: boolean;
  toggling: boolean;
  checkingHealth: boolean;
  health: McpHealthResult | null;
  onOpenPath: (path: string) => void;
  onToggle: (entry: McpServerEntry, nextEnabled: boolean) => void;
  onCheckHealth: (entry: McpServerEntry) => void;
  onRemove: (entry: McpServerEntry) => void;
}) {
  const [copied, setCopied] = useState(false);
  const timerRef = useRef<number | null>(null);
  const tr = formatTransport(entry.transport);

  useEffect(() => {
    return () => {
      if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    };
  }, []);

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(tr.detail);
      setCopied(true);
      if (timerRef.current !== null) window.clearTimeout(timerRef.current);
      timerRef.current = window.setTimeout(() => {
        timerRef.current = null;
        setCopied(false);
      }, 1500);
    } catch {
      /* ignore clipboard error */
    }
  };

  const dimmed = entry.overriddenBy !== null || entry.enabled === false;
  const isOn = entry.enabled === true;

  return (
    <li className={cn("flex min-w-0 flex-col gap-2 px-3 py-2.5", dimmed && "opacity-75")}>
      <div className="flex min-w-0 items-start justify-between gap-2">
        <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
          <Tooltip>
            <TooltipTrigger asChild>
              <span className="inline-flex shrink-0 items-center">
                <AgentLogo agent={entry.agent} size={15} />
              </span>
            </TooltipTrigger>
            <TooltipContent>{AGENTS[entry.agent].label}</TooltipContent>
          </Tooltip>

          <code className="truncate font-mono text-sm font-medium text-foreground">{entry.name}</code>

          <McpStatusBadge enabled={entry.enabled} reason={entry.disabledReason} />

          {entry.managedByNeuron ? (
            <Tooltip>
              <TooltipTrigger asChild>
                <Badge variant="secondary" className="text-[10px]">
                  {t("extensions.managedByNeuron")}
                </Badge>
              </TooltipTrigger>
              <TooltipContent className="max-w-xs">{t("extensions.managedByNeuronHint")}</TooltipContent>
            </Tooltip>
          ) : (
            <Badge variant="outline" className="text-[10px]">
              {entry.pluginName
                ? t("extensions.pluginLabel", { name: entry.pluginName })
                : scopeLabel(entry.scope)}
            </Badge>
          )}

          {entry.overriddenBy && (
            <Badge variant="outline" className="border-warn/40 text-[10px] text-warn">
              {t("extensions.overriddenBy", { scope: scopeLabel(entry.overriddenBy) })}
            </Badge>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-1">
          {canManage && entry.canToggle && (
            <Tooltip>
              <TooltipTrigger asChild>
                <span className="mr-1 inline-flex items-center">
                  <SettingSwitch
                    checked={isOn}
                    disabled={toggling}
                    onCheckedChange={(checked) => onToggle(entry, checked)}
                    aria-label={t(isOn ? "extensions.toggleDisable" : "extensions.toggleEnable", {
                      name: entry.name,
                    })}
                  />
                </span>
              </TooltipTrigger>
              <TooltipContent>
                {t(isOn ? "extensions.toggleDisable" : "extensions.toggleEnable", { name: entry.name })}
              </TooltipContent>
            </Tooltip>
          )}

          {canManage && entry.canCheckHealth && (
            <Tooltip>
              <TooltipTrigger asChild>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-sm"
                  className="size-7 text-muted-foreground"
                  disabled={checkingHealth}
                  aria-label={t("extensions.checkHealth")}
                  onClick={() => onCheckHealth(entry)}
                >
                  {checkingHealth ? (
                    <Loader2 className="size-3.5 animate-spin" aria-hidden />
                  ) : (
                    <Activity className="size-3.5" aria-hidden />
                  )}
                </Button>
              </TooltipTrigger>
              <TooltipContent>
                {checkingHealth ? t("extensions.checkingHealth") : t("extensions.checkHealth")}
              </TooltipContent>
            </Tooltip>
          )}

          <Tooltip>
            <TooltipTrigger asChild>
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                className="size-7 text-muted-foreground"
                aria-label={tr.isUrl ? t("extensions.copyUrl") : t("extensions.copyCommand")}
                onClick={() => void handleCopy()}
              >
                {copied ? <Check className="size-3.5 text-ok" aria-hidden /> : <Copy className="size-3.5" aria-hidden />}
              </Button>
            </TooltipTrigger>
            <TooltipContent>
              {copied ? t("extensions.copied") : tr.isUrl ? t("extensions.copyUrl") : t("extensions.copyCommand")}
            </TooltipContent>
          </Tooltip>

          {canManage && entry.sourcePath && (
            <Tooltip>
              <TooltipTrigger asChild>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-sm"
                  className="size-7 text-muted-foreground"
                  aria-label={t("extensions.openConfig")}
                  onClick={() => onOpenPath(entry.sourcePath!)}
                >
                  <FileCode2 className="size-3.5" aria-hidden />
                </Button>
              </TooltipTrigger>
              <TooltipContent>{entry.sourcePath}</TooltipContent>
            </Tooltip>
          )}

          {canManage && entry.canRemove && (
            <Tooltip>
              <TooltipTrigger asChild>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-sm"
                  className="size-7 text-muted-foreground hover:text-destructive"
                  aria-label={t("extensions.removeMcpAria", { name: entry.name })}
                  onClick={() => onRemove(entry)}
                >
                  <Trash2 className="size-3.5" aria-hidden />
                </Button>
              </TooltipTrigger>
              <TooltipContent>{t("extensions.removeMcpAria", { name: entry.name })}</TooltipContent>
            </Tooltip>
          )}
        </div>
      </div>

      {/* Command or URL */}
      <div className="flex min-w-0 items-center gap-2 pl-5">
        <Badge variant="secondary" className="shrink-0 gap-1 font-mono text-[10px] uppercase">
          {tr.isUrl ? <Globe className="size-2.5" aria-hidden /> : <Terminal className="size-2.5" aria-hidden />}
          <span>{tr.badge}</span>
        </Badge>
        <code className="min-w-0 flex-1 truncate font-mono text-xs text-muted-foreground" title={tr.detail}>
          {tr.detail}
        </code>
      </div>

      {/* Opt-in health result */}
      {health && <HealthLine result={health} />}

      {/* Env & header key names only */}
      {(entry.envKeys.length > 0 || entry.headerKeys.length > 0) && (
        <div className="flex flex-wrap items-center gap-1.5 pl-5">
          {entry.envKeys.map((key) => (
            <Tooltip key={`env:${key}`}>
              <TooltipTrigger asChild>
                <Badge variant="outline" className="gap-1 font-mono text-[10px] text-muted-foreground">
                  <KeyRound className="size-2.5" aria-hidden />
                  <span>{key}</span>
                </Badge>
              </TooltipTrigger>
              <TooltipContent>{t("extensions.envKeysTitle")}</TooltipContent>
            </Tooltip>
          ))}
          {entry.headerKeys.map((key) => (
            <Tooltip key={`hdr:${key}`}>
              <TooltipTrigger asChild>
                <Badge variant="outline" className="gap-1 font-mono text-[10px] text-muted-foreground">
                  <KeyRound className="size-2.5" aria-hidden />
                  <span>{key}</span>
                </Badge>
              </TooltipTrigger>
              <TooltipContent>{t("extensions.headerKeysTitle")}</TooltipContent>
            </Tooltip>
          ))}
        </div>
      )}
    </li>
  );
}

function HealthLine({ result }: { result: McpHealthResult }) {
  const toneClass =
    result.status === "ok"
      ? "border-ok/30 bg-ok/10 text-ok"
      : result.status === "pending"
        ? "border-warn/30 bg-warn/10 text-warn"
        : result.status === "error"
          ? "border-destructive/30 bg-destructive/10 text-destructive"
          : "border-border bg-muted/40 text-muted-foreground";

  const label =
    result.status === "ok"
      ? t("extensions.healthOk")
      : result.status === "pending"
        ? t("extensions.healthPending")
        : result.status === "disabled"
          ? t("extensions.healthDisabled")
          : result.status === "error"
            ? t("extensions.healthError")
            : t("extensions.healthUnknown");

  return (
    <div className="flex min-w-0 items-center gap-2 pl-5">
      <div
        className={cn(
          "flex min-w-0 flex-1 items-center gap-2 rounded-md border px-2 py-1 text-[11px]",
          toneClass,
        )}
      >
        <span className="shrink-0 font-medium">{label}</span>
        <span className="min-w-0 flex-1 truncate" title={result.summary}>
          {result.summary}
        </span>
        <span className="shrink-0 font-mono text-[10px] tabular-nums opacity-80">{result.latencyMs} ms</span>
      </div>
    </div>
  );
}

function McpStatusBadge({ enabled, reason }: { enabled: boolean | null; reason: string | null }) {
  if (enabled === true) {
    return (
      <Badge variant="outline" className="gap-1 text-[10px]">
        <span className="size-1.5 rounded-full bg-ok" aria-hidden />
        <span>{t("extensions.statusEnabled")}</span>
      </Badge>
    );
  }
  if (enabled === false) {
    const badge = (
      <Badge variant="outline" className="gap-1 text-[10px] text-muted-foreground">
        <span className="size-1.5 rounded-full bg-muted-foreground/60" aria-hidden />
        <span>{t("extensions.statusDisabled")}</span>
      </Badge>
    );
    if (!reason) return badge;
    return (
      <Tooltip>
        <TooltipTrigger asChild>{badge}</TooltipTrigger>
        <TooltipContent>{reason}</TooltipContent>
      </Tooltip>
    );
  }
  return (
    <Badge variant="outline" className="gap-1 border-warn/40 text-[10px] text-warn">
      <span className="size-1.5 rounded-full bg-warn" aria-hidden />
      <span>{t("extensions.statusPending")}</span>
    </Badge>
  );
}

function SkillRow({
  entry,
  canManage,
  onPreview,
  onOpenPath,
  onDelete,
}: {
  entry: SkillEntry;
  canManage: boolean;
  onPreview: (skill: SkillEntry) => void;
  onOpenPath: (path: string) => void;
  onDelete: (skill: SkillEntry) => void;
}) {
  const dimmed = entry.overriddenBy !== null;
  const sharedLabels = entry.sharedWith.map((a) => AGENTS[a].short).join(", ");

  return (
    <li className={cn("flex min-w-0 items-start justify-between gap-2 px-3 py-2.5", dimmed && "opacity-70")}>
      <button
        type="button"
        onClick={() => onPreview(entry)}
        className="group flex min-w-0 flex-1 cursor-pointer flex-col gap-1 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
      >
        <div className="flex min-w-0 flex-wrap items-center gap-1.5">
          <Tooltip>
            <TooltipTrigger asChild>
              <span className="inline-flex shrink-0 items-center">
                <AgentLogo agent={entry.agent} size={15} />
              </span>
            </TooltipTrigger>
            <TooltipContent>{AGENTS[entry.agent].label}</TooltipContent>
          </Tooltip>

          <code className="truncate font-mono text-sm font-medium text-foreground group-hover:underline">
            {entry.name}
          </code>

          <Badge variant="outline" className="text-[10px]">
            {entry.pluginName
              ? t("extensions.pluginLabel", { name: entry.pluginName })
              : scopeLabel(entry.scope)}
          </Badge>

          {entry.isSymlink && (
            <Tooltip>
              <TooltipTrigger asChild>
                <Badge variant="secondary" className="gap-1 text-[10px]">
                  <Link2 className="size-2.5" aria-hidden />
                  <span>{t("extensions.symlinkBadge")}</span>
                </Badge>
              </TooltipTrigger>
              <TooltipContent>{t("extensions.symlinkHint")}</TooltipContent>
            </Tooltip>
          )}

          {entry.sharedWith.length > 0 && (
            <Badge variant="secondary" className="gap-1 text-[10px]">
              <span>{t("extensions.sharedWith", { agents: sharedLabels })}</span>
            </Badge>
          )}

          {entry.overriddenBy && (
            <Badge variant="outline" className="border-warn/40 text-[10px] text-warn">
              {t("extensions.overriddenBy", { scope: scopeLabel(entry.overriddenBy) })}
            </Badge>
          )}
        </div>

        <p className="line-clamp-2 pl-5 text-xs text-muted-foreground">
          {entry.description || t("extensions.noDescription")}
        </p>

        {entry.extraDirs.length > 0 && (
          <div className="flex flex-wrap items-center gap-1 pl-5">
            {entry.extraDirs.map((sub) => (
              <Badge key={sub} variant="secondary" className="font-mono text-[10px]">
                {sub}/
              </Badge>
            ))}
          </div>
        )}
      </button>

      <div className="flex shrink-0 items-center gap-1">
        <Tooltip>
          <TooltipTrigger asChild>
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              className="size-7 text-muted-foreground"
              aria-label={t("extensions.preview")}
              onClick={() => onPreview(entry)}
            >
              <Eye className="size-3.5" aria-hidden />
            </Button>
          </TooltipTrigger>
          <TooltipContent>{t("extensions.preview")}</TooltipContent>
        </Tooltip>

        {canManage && (
          <Tooltip>
            <TooltipTrigger asChild>
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                className="size-7 text-muted-foreground"
                aria-label={t("extensions.openFolder")}
                onClick={() => onOpenPath(entry.dirPath)}
              >
                <FolderOpen className="size-3.5" aria-hidden />
              </Button>
            </TooltipTrigger>
            <TooltipContent>{entry.dirPath}</TooltipContent>
          </Tooltip>
        )}

        {canManage && entry.canDelete && (
          <Tooltip>
            <TooltipTrigger asChild>
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                className="size-7 text-muted-foreground hover:text-destructive"
                aria-label={t("extensions.deleteSkillAria", { name: entry.name })}
                onClick={() => onDelete(entry)}
              >
                <Trash2 className="size-3.5" aria-hidden />
              </Button>
            </TooltipTrigger>
            <TooltipContent>{t("extensions.deleteSkillAria", { name: entry.name })}</TooltipContent>
          </Tooltip>
        )}
      </div>
    </li>
  );
}

function LocationRow({
  loc,
  canOpenLocal,
  onOpenPath,
}: {
  loc: ExtensionLocation;
  canOpenLocal: boolean;
  onOpenPath: (path: string) => void;
}) {
  return (
    <li className="flex min-w-0 items-center justify-between gap-2 px-3 py-2 text-xs">
      <div className="flex min-w-0 flex-1 items-center gap-2">
        <AgentLogo agent={loc.agent} size={14} className="shrink-0" />
        <Badge variant="secondary" className="shrink-0 text-[10px]">
          {loc.kind === "mcp" ? t("extensions.locationKindMcp") : t("extensions.locationKindSkills")}
        </Badge>
        <code
          className={cn(
            "min-w-0 flex-1 truncate font-mono text-[11px]",
            loc.exists ? "text-foreground" : "text-muted-foreground/60",
          )}
          title={loc.path}
        >
          {loc.label}
        </code>
      </div>

      <div className="flex shrink-0 items-center gap-1.5">
        {!loc.exists ? (
          <span className="text-[11px] text-muted-foreground/60">{t("extensions.locationMissing")}</span>
        ) : canOpenLocal ? (
          <Button
            type="button"
            variant="ghost"
            size="xs"
            className="h-6 gap-1 px-2 text-[11px] text-muted-foreground"
            onClick={() => onOpenPath(loc.path)}
          >
            <FolderOpen className="size-3" aria-hidden />
            <span>{loc.kind === "skills" ? t("extensions.openFolder") : t("extensions.openConfig")}</span>
          </Button>
        ) : null}
      </div>
    </li>
  );
}
