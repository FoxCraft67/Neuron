import { useCallback, useEffect, useMemo, useState } from "react";
import {
  AlertCircle,
  Blocks,
  BookOpen,
  ChevronRight,
  Loader2,
  Package,
  Plug,
  Plus,
  RefreshCw,
  Search,
  Sparkles,
  Store,
  TriangleAlert,
  X,
} from "lucide-react";
import { cn } from "cn";
import type { AgentKind } from "@/bindings/AgentKind";
import type { McpHealthResult } from "@/bindings/McpHealthResult";
import type { McpServerEntry } from "@/bindings/McpServerEntry";
import type { PluginEntry } from "@/bindings/PluginEntry";
import type { SkillEntry } from "@/bindings/SkillEntry";
import { Alert, AlertAction, AlertDescription, AlertTitle } from "@/components/ui/alert";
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
import type { ExtensionsTab } from "@/stores/ui";
import { CardEmpty } from "@/views/project/CardEmpty";
import { CardSectionLabel } from "@/views/project/CardSectionLabel";
import { AddMcpDialog } from "./AddMcpDialog";
import { CountPill } from "./CountPill";
import { CreateSkillDialog } from "./CreateSkillDialog";
import {
  EXTENSION_AGENTS,
  isProjectScope,
  matchesMcpQuery,
  matchesPluginQuery,
  matchesSkillQuery,
  pluginSkillKey,
  scopeLabel,
} from "./extensionMeta";
import { FilterPill } from "./FilterPill";
import { LocationRow } from "./LocationRow";
import { McpRow } from "./McpRow";
import { PluginCard } from "./PluginCard";
import { SkillPreviewDialog } from "./SkillPreviewDialog";
import { SkillRow } from "./SkillRow";
import { PluginStore } from "./store/PluginStore";

interface ExtensionsBrowserProps {
  mode: "global" | "project";
  projectId?: string | null;
  device?: string | null;
  initialTab?: ExtensionsTab;
}

function pluginRowKey(p: PluginEntry): string {
  return `${p.agent}:${p.scope}:${p.id}`;
}

const EMPTY_SKILLS: SkillEntry[] = [];

function mcpRowKey(m: McpServerEntry): string {
  return `${m.agent}:${m.scope}:${m.name}:${m.sourcePath ?? ""}`;
}

function mcpHealthKey(m: McpServerEntry): string {
  return `${m.agent}:${m.name}`;
}

export function ExtensionsBrowser({ mode, projectId = null, device = null, initialTab = "plugins" }: ExtensionsBrowserProps) {
  const query = useMemo(
    () => ({ projectId: mode === "project" ? projectId : null, device }),
    [mode, projectId, device],
  );
  const cacheKey = extensionsCacheKey(query);
  const entry = useExtensions((s) => s.entries[cacheKey]);

  const showStore = mode === "global" && !device;
  const [agentFilter, setAgentFilter] = useState<AgentKind | "all">("all");
  const [tab, setTab] = useState<ExtensionsTab>(initialTab === "store" && !showStore ? "plugins" : initialTab);
  useEffect(() => {
    setTab(initialTab === "store" && !showStore ? "plugins" : initialTab);
  }, [initialTab, showStore]);
  const activeTab: ExtensionsTab = tab === "store" && !showStore ? "plugins" : tab;
  const [search, setSearch] = useState("");
  const [builtinOpen, setBuiltinOpen] = useState(false);
  const [builtinPluginsOpen, setBuiltinPluginsOpen] = useState(false);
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
  const [togglingPlugins, setTogglingPlugins] = useState<Record<string, boolean>>({});
  const [uninstallTarget, setUninstallTarget] = useState<PluginEntry | null>(null);
  const [uninstalling, setUninstalling] = useState(false);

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
    for (const p of snapshot.plugins) {
      if (p.scope === "builtin") continue;
      counts.all += 1;
      counts[p.agent] += 1;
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

  const filteredPlugins = useMemo(() => {
    if (!snapshot) return [];
    return snapshot.plugins.filter((p) => {
      if (agentFilter !== "all" && p.agent !== agentFilter) return false;
      return matchesPluginQuery(p, normalizedSearch);
    });
  }, [snapshot, agentFilter, normalizedSearch]);
  const installedPlugins = useMemo(() => filteredPlugins.filter((p) => p.scope !== "builtin"), [filteredPlugins]);
  const builtinPlugins = useMemo(() => filteredPlugins.filter((p) => p.scope === "builtin"), [filteredPlugins]);

  /** Skills shipped by each installed plugin (`agent:pluginName` → skills), from the unfiltered snapshot. */
  const skillsByPlugin = useMemo(() => {
    const map = new Map<string, SkillEntry[]>();
    if (!snapshot) return map;
    const installed = new Set(snapshot.plugins.map((p) => pluginSkillKey(p.agent, p.name)));
    for (const s of snapshot.skills) {
      if (s.scope !== "plugin" || !s.pluginName) continue;
      const key = pluginSkillKey(s.agent, s.pluginName);
      if (!installed.has(key)) continue;
      const list = map.get(key);
      if (list) list.push(s);
      else map.set(key, [s]);
    }
    return map;
  }, [snapshot]);

  const customSkills = useMemo(() => filteredSkills.filter((s) => s.scope !== "builtin"), [filteredSkills]);
  const isInstalledPluginSkill = useCallback(
    (s: SkillEntry) => s.scope === "plugin" && s.pluginName !== null && skillsByPlugin.has(pluginSkillKey(s.agent, s.pluginName)),
    [skillsByPlugin],
  );
  const ownSkills = useMemo(() => customSkills.filter((s) => !isInstalledPluginSkill(s)), [customSkills, isInstalledPluginSkill]);
  const fromPluginSkills = useMemo(
    () => customSkills.filter(isInstalledPluginSkill),
    [customSkills, isInstalledPluginSkill],
  );
  const builtinSkills = useMemo(() => filteredSkills.filter((s) => s.scope === "builtin"), [filteredSkills]);

  const filteredLocations = useMemo(() => {
    if (!snapshot) return [];
    return snapshot.locations.filter((loc) => agentFilter === "all" || loc.agent === agentFilter);
  }, [snapshot, agentFilter]);

  const projectMcps = useMemo(() => filteredMcps.filter((m) => isProjectScope(m.scope)), [filteredMcps]);
  const globalMcps = useMemo(() => filteredMcps.filter((m) => !isProjectScope(m.scope)), [filteredMcps]);
  const projectSkills = useMemo(() => ownSkills.filter((s) => isProjectScope(s.scope)), [ownSkills]);
  const globalSkills = useMemo(() => ownSkills.filter((s) => !isProjectScope(s.scope)), [ownSkills]);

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

  const handleTogglePlugin = useCallback(
    async (p: PluginEntry, nextEnabled: boolean) => {
      const k = pluginRowKey(p);
      const name = p.displayName ?? p.name;
      setTogglingPlugins((prev) => ({ ...prev, [k]: true }));
      try {
        await ipc.setPluginEnabled(p.agent, p.id, p.scope, nextEnabled, effectiveProjectId);
        toast({
          tone: "ok",
          title: t(nextEnabled ? "extensions.pluginToggledEnabled" : "extensions.pluginToggledDisabled", { name }),
          description: t("extensions.pluginNextSession"),
        });
        reloadAfterMutation();
      } catch (err: unknown) {
        toast({ tone: "danger", title: t("extensions.pluginToggleFailed"), description: ipcErrorMessage(err) });
      } finally {
        setTogglingPlugins((prev) => {
          const copy = { ...prev };
          delete copy[k];
          return copy;
        });
      }
    },
    [effectiveProjectId, reloadAfterMutation],
  );

  const confirmUninstallPlugin = async () => {
    if (!uninstallTarget || uninstalling) return;
    setUninstalling(true);
    try {
      await ipc.uninstallPlugin(uninstallTarget.agent, uninstallTarget.id, uninstallTarget.scope, effectiveProjectId);
      toast({
        tone: "ok",
        title: t("extensions.uninstallPluginSuccess", { name: uninstallTarget.displayName ?? uninstallTarget.name }),
        description: t("extensions.pluginNextSession"),
      });
      setUninstallTarget(null);
      reloadAfterMutation();
    } catch (err: unknown) {
      toast({ tone: "danger", title: t("extensions.uninstallPluginFailed"), description: ipcErrorMessage(err) });
    } finally {
      setUninstalling(false);
    }
  };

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

  const renderPluginList = (list: PluginEntry[]) => (
    <ul className="flex min-w-0 flex-col gap-2">
      {list.map((p) => (
        <PluginCard
          key={pluginRowKey(p)}
          entry={p}
          skills={skillsByPlugin.get(pluginSkillKey(p.agent, p.name)) ?? EMPTY_SKILLS}
          canManage={canManage}
          toggling={Boolean(togglingPlugins[pluginRowKey(p)])}
          onToggle={handleTogglePlugin}
          onUninstall={setUninstallTarget}
          onPreviewSkill={setPreviewSkill}
          onOpenPath={handleOpenPath}
        />
      ))}
    </ul>
  );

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
  const showBuiltinPluginsExpanded =
    builtinPluginsOpen || (normalizedSearch.length > 0 && builtinPlugins.length > 0);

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
          {activeTab !== "store" && (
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
                  type="text"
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
          )}

          {/* Non-fatal warnings */}
          {activeTab !== "store" && snapshot && snapshot.warnings.length > 0 && (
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
              value={activeTab}
              onValueChange={(v) => {
                if (v === "plugins" || v === "mcp" || v === "skills" || (showStore && v === "store")) setTab(v);
              }}
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <TabsList>
                  <TabsTrigger value="plugins" className="gap-1.5">
                    <Package className="size-3.5" aria-hidden />
                    <span>{t("extensions.tabPlugins")}</span>
                    <CountPill value={installedPlugins.length} />
                  </TabsTrigger>
                  <TabsTrigger value="skills" className="gap-1.5">
                    <BookOpen className="size-3.5" aria-hidden />
                    <span>{t("extensions.tabSkills")}</span>
                    <CountPill value={customSkills.length} />
                  </TabsTrigger>
                  <TabsTrigger value="mcp" className="gap-1.5">
                    <Plug className="size-3.5" aria-hidden />
                    <span>{t("extensions.tabMcp")}</span>
                    <CountPill value={filteredMcps.length} />
                  </TabsTrigger>
                  {showStore && (
                    <TabsTrigger value="store" className="gap-1.5">
                      <Store className="size-3.5" aria-hidden />
                      <span>{t("extensions.tabStore")}</span>
                    </TabsTrigger>
                  )}
                </TabsList>

                {canManage &&
                  (activeTab === "mcp" ? (
                    <Button type="button" size="sm" variant="outline" onClick={() => setAddMcpOpen(true)}>
                      <Plus className="size-3.5" aria-hidden />
                      <span>{t("extensions.addMcpButton")}</span>
                    </Button>
                  ) : activeTab === "skills" ? (
                    <Button type="button" size="sm" variant="outline" onClick={() => setCreateSkillOpen(true)}>
                      <Plus className="size-3.5" aria-hidden />
                      <span>{t("extensions.createSkillButton")}</span>
                    </Button>
                  ) : null)}
              </div>

              <TabsContent value="plugins" className="mt-3 flex min-w-0 flex-col gap-4">
                {installedPlugins.length === 0 ? (
                  <CardEmpty icon={Package}>
                    {normalizedSearch ? (
                      t("extensions.emptySearch", { query: search.trim() })
                    ) : (
                      <span className="inline-flex flex-wrap items-center gap-1.5">
                        <span>{t("extensions.emptyPluginsStore")}</span>
                        {showStore && (
                          <Button
                            type="button"
                            variant="link"
                            size="xs"
                            className="h-auto p-0 text-xs"
                            onClick={() => setTab("store")}
                          >
                            {t("extensions.storeBrowse")}
                          </Button>
                        )}
                      </span>
                    )}
                  </CardEmpty>
                ) : (
                  renderPluginList(installedPlugins)
                )}

                {builtinPlugins.length > 0 && (
                  <Collapsible open={showBuiltinPluginsExpanded} onOpenChange={setBuiltinPluginsOpen}>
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
                        <span>{t("extensions.groupBuiltinPlugins", { n: builtinPlugins.length })}</span>
                      </button>
                    </CollapsibleTrigger>
                    <CollapsibleContent className="pt-2">{renderPluginList(builtinPlugins)}</CollapsibleContent>
                  </Collapsible>
                )}
              </TabsContent>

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
                ) : (
                  <section className="flex min-w-0 flex-col gap-2">
                    <CardSectionLabel>{t("extensions.groupPersonal")}</CardSectionLabel>
                    {ownSkills.length === 0 ? (
                      <CardEmpty icon={BookOpen}>
                        {normalizedSearch
                          ? t("extensions.emptySearch", { query: search.trim() })
                          : t("extensions.emptySkillsGlobal")}
                      </CardEmpty>
                    ) : (
                      renderSkillList(ownSkills)
                    )}
                  </section>
                )}

                {fromPluginSkills.length > 0 && (
                  <section className="flex min-w-0 flex-col gap-2">
                    <CardSectionLabel>{t("extensions.groupFromPlugins")}</CardSectionLabel>
                    {renderSkillList(fromPluginSkills)}
                  </section>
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

              {showStore && (
                <TabsContent value="store" className="mt-3 flex min-w-0 flex-col gap-4">
                  <PluginStore onMutated={reloadAfterMutation} />
                </TabsContent>
              )}
            </Tabs>
          )}
        </CardContent>
      </Card>

      {/* Collapsible inspected paths card */}
      {activeTab !== "store" && filteredLocations.length > 0 && (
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

      {/* Confirm plugin uninstall */}
      <Dialog
        open={uninstallTarget !== null}
        onOpenChange={(open) => {
          if (!open && !uninstalling) setUninstallTarget(null);
        }}
      >
        <DialogContent className="sm:max-w-md">
          {uninstallTarget && (
            <>
              <DialogHeader>
                <DialogTitle>
                  {t("extensions.uninstallPluginTitle", { name: uninstallTarget.displayName ?? uninstallTarget.name })}
                </DialogTitle>
                <DialogDescription>
                  {t("extensions.uninstallPluginDescription", { agent: AGENTS[uninstallTarget.agent].label })}
                </DialogDescription>
              </DialogHeader>
              <DialogFooter>
                <Button type="button" variant="outline" onClick={() => setUninstallTarget(null)} disabled={uninstalling}>
                  {t("common.cancel")}
                </Button>
                <Button
                  type="button"
                  variant="destructive"
                  onClick={() => void confirmUninstallPlugin()}
                  disabled={uninstalling}
                >
                  {uninstalling && <Loader2 className="size-3.5 animate-spin" aria-hidden />}
                  <span>
                    {uninstalling ? t("extensions.uninstallPluginRemoving") : t("extensions.uninstallPluginConfirm")}
                  </span>
                </Button>
              </DialogFooter>
            </>
          )}
        </DialogContent>
      </Dialog>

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
