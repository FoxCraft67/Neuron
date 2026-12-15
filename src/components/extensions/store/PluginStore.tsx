import { useCallback, useEffect, useId, useState } from "react";
import { AlertCircle, Loader2, Plus, RefreshCw, Search, Store, TriangleAlert, X } from "lucide-react";
import { cn } from "cn";
import type { AgentKind } from "@/bindings/AgentKind";
import type { CatalogPlugin } from "@/bindings/CatalogPlugin";
import type { CatalogSort } from "@/bindings/CatalogSort";
import { Alert, AlertAction, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { AgentLogo } from "@/components/ui/AgentLogo";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Skeleton } from "@/components/ui/skeleton";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { t } from "@/i18n";
import { AGENTS } from "@/lib/agents";
import { formatInteger } from "@/lib/format";
import { CardEmpty } from "@/views/project/CardEmpty";
import { SettingSwitch } from "@/views/settings/SettingSwitch";
import { FilterPill } from "../FilterPill";
import { AntigravityInstallCard } from "./AntigravityInstallCard";
import { CatalogCard } from "./CatalogCard";
import { CatalogDetailSheet } from "./CatalogDetailSheet";
import { InstallPluginDialog } from "./InstallPluginDialog";
import { MarketplacesCard } from "./MarketplacesCard";
import { useCatalogQuery } from "./useCatalogQuery";

/** Agents with searchable catalogs, in AGENT_ORDER (claude_code, antigravity, codex). */
const CATALOG_AGENTS: readonly AgentKind[] = ["claude_code", "antigravity", "codex"];
const ALL_SOURCES = "__all__";
const SEARCH_DEBOUNCE_MS = 250;

interface PluginStoreProps {
  onMutated: () => void;
}

/** Searchable plugin store tab: Claude Code, Antigravity & Codex catalogs, Antigravity direct install, and sources. */
export function PluginStore({ onMutated }: PluginStoreProps) {
  const hideInstalledId = useId();
  const [agent, setAgent] = useState<AgentKind | null>(null);
  const [searchInput, setSearchInput] = useState("");
  const [debouncedQuery, setDebouncedQuery] = useState("");
  const [marketplace, setMarketplace] = useState<string | null>(null);
  const [sort, setSort] = useState<CatalogSort>("popular");
  const [hideInstalled, setHideInstalled] = useState(false);

  const [selectedPlugin, setSelectedPlugin] = useState<CatalogPlugin | null>(null);
  const [installTarget, setInstallTarget] = useState<CatalogPlugin | null>(null);
  const [sourcesRequest, setSourcesRequest] = useState<{ seq: number; agent?: AgentKind; source?: string } | null>(null);

  useEffect(() => {
    const timer = setTimeout(() => {
      setDebouncedQuery(searchInput.trim());
    }, SEARCH_DEBOUNCE_MS);
    return () => clearTimeout(timer);
  }, [searchInput]);

  const { items, total, marketplaces, warnings, pendingAgents, loading, loadingMore, error, loadMore, reload } = useCatalogQuery({
    agent,
    query: debouncedQuery,
    marketplace,
    sort,
    hideInstalled,
  });

  useEffect(() => {
    if (!loading && error === null && marketplace !== null && !marketplaces.some((m) => m.name === marketplace)) {
      setMarketplace(null);
    }
  }, [loading, error, marketplace, marketplaces]);

  const handleAgentChange = (next: AgentKind | null) => {
    setAgent(next);
    setMarketplace(null);
  };

  const handleOpenPlugin = useCallback((plugin: CatalogPlugin) => {
    setSelectedPlugin(plugin);
  }, []);

  const handleOpenInstall = useCallback((plugin: CatalogPlugin) => {
    setInstallTarget(plugin);
  }, []);

  const handleMutated = useCallback(() => {
    reload(false);
    onMutated();
  }, [reload, onMutated]);

  const handleInstalled = useCallback(() => {
    setSelectedPlugin((prev) => {
      if (!prev || !installTarget) return prev;
      if (prev.agent === installTarget.agent && prev.id === installTarget.id) {
        return { ...prev, installed: true };
      }
      return prev;
    });
    reload(false);
    onMutated();
  }, [installTarget, reload, onMutated]);

  const hasMore = items.length < total;

  return (
    <div className="flex min-w-0 flex-col gap-4">
      {/* Toolbar */}
      <div className="flex min-w-0 flex-wrap items-center gap-2">
        {/* Agent filter pills */}
        <div className="flex flex-wrap items-center gap-1.5">
          <FilterPill
            active={agent === null}
            onClick={() => handleAgentChange(null)}
            label={t("extensions.allAgents")}
          />
          {CATALOG_AGENTS.map((a) => (
            <FilterPill
              key={a}
              active={agent === a}
              onClick={() => handleAgentChange(a)}
              label={AGENTS[a].short}
              agent={a}
            />
          ))}
        </div>

        {/* Search input */}
        <div className="relative min-w-44 flex-1 sm:max-w-60">
          <Search
            className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground"
            aria-hidden
          />
          <Input
            type="text"
            value={searchInput}
            onChange={(e) => setSearchInput(e.target.value)}
            placeholder={t("extensions.storeSearchPlaceholder")}
            className="h-8 pl-8 pr-7 text-xs"
          />
          {searchInput && (
            <button
              type="button"
              onClick={() => setSearchInput("")}
              aria-label={t("common.close")}
              className="absolute top-1/2 right-2 -translate-y-1/2 rounded-sm text-muted-foreground hover:text-foreground"
            >
              <X className="size-3.5" aria-hidden />
            </button>
          )}
        </div>

        {/* Marketplace filter */}
        <Select
          value={marketplace ?? ALL_SOURCES}
          onValueChange={(v) => setMarketplace(v === ALL_SOURCES ? null : v)}
        >
          <SelectTrigger className="max-w-52 text-xs" aria-label={t("extensions.storeSourceLabel")}>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value={ALL_SOURCES} className="text-xs">
              {t("extensions.storeAllSources")}
            </SelectItem>
            {marketplaces.map((m) => (
              <SelectItem key={`${m.agent}:${m.name}`} value={m.name} className="text-xs">
                <span className="inline-flex min-w-0 items-center gap-1.5">
                  {agent === null && <AgentLogo agent={m.agent} size={13} className="shrink-0" />}
                  <span className="truncate">{m.name}</span>
                  <span className="shrink-0 font-mono text-[11px] tabular-nums text-muted-foreground">
                    · {formatInteger(m.count)}
                  </span>
                </span>
              </SelectItem>
            ))}
          </SelectContent>
        </Select>

        {/* Sort */}
        <ToggleGroup
          type="single"
          variant="outline"
          size="sm"
          spacing={0}
          value={sort}
          aria-label={t("extensions.storeSortLabel")}
          onValueChange={(v) => {
            if (v === "popular" || v === "name") setSort(v);
          }}
        >
          <ToggleGroupItem value="popular" className="h-8 text-xs">
            {t("extensions.storeSortPopular")}
          </ToggleGroupItem>
          <ToggleGroupItem value="name" className="h-8 text-xs">
            {t("extensions.storeSortName")}
          </ToggleGroupItem>
        </ToggleGroup>

        {/* Hide installed switch */}
        <div className="inline-flex items-center gap-1.5">
          <SettingSwitch id={hideInstalledId} checked={hideInstalled} onCheckedChange={setHideInstalled} />
          <label
            htmlFor={hideInstalledId}
            className="cursor-pointer text-xs text-muted-foreground transition-colors duration-150 select-none hover:text-foreground"
          >
            {t("extensions.storeHideInstalled")}
          </label>
        </div>

        {/* Refresh catalogs */}
        <Tooltip>
          <TooltipTrigger asChild>
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={t("extensions.storeRefresh")}
              disabled={loading}
              onClick={() => reload(true)}
            >
              <RefreshCw className={cn("size-3.5", loading && "animate-spin")} aria-hidden />
            </Button>
          </TooltipTrigger>
          <TooltipContent>{t("extensions.storeRefresh")}</TooltipContent>
        </Tooltip>
      </div>

      {/* Results count */}
      {(!loading || items.length > 0) && error === null && (
        <p className="font-mono text-xs tabular-nums text-muted-foreground">
          {t("extensions.storeResults", {
            shown: formatInteger(items.length),
            total: formatInteger(total),
          })}
        </p>
      )}

      {/* Catalogs still being read by their CLI */}
      {pendingAgents.length > 0 && error === null && (
        <p role="status" className="flex items-center gap-2 text-xs text-muted-foreground">
          <Loader2 className="size-3.5 animate-spin" aria-hidden />
          {t("extensions.storeCatalogPending", {
            agents: pendingAgents.map((a) => AGENTS[a].label).join(", "),
          })}
        </p>
      )}

      {/* Non-fatal warnings */}
      {warnings.length > 0 && (
        <Alert>
          <TriangleAlert aria-hidden />
          <AlertDescription className="text-xs">
            {warnings.map((w, i) => (
              <div key={i}>{w}</div>
            ))}
          </AlertDescription>
        </Alert>
      )}

      {/* Error */}
      {error !== null && (
        <Alert variant="destructive" className="has-data-[slot=alert-action]:pr-28">
          <AlertCircle aria-hidden />
          <AlertTitle>{t("extensions.storeLoadFailed")}</AlertTitle>
          <AlertDescription>{error}</AlertDescription>
          <AlertAction>
            <Button type="button" size="xs" variant="outline" onClick={() => reload(false)}>
              {t("common.retry")}
            </Button>
          </AlertAction>
        </Alert>
      )}

      {/* Catalog grid / skeleton / empty */}
      {loading && items.length === 0 ? (
        <div className="grid gap-2 sm:grid-cols-2">
          {Array.from({ length: 6 }, (_, i) => (
            <Skeleton key={i} className="h-[118px] rounded-lg" />
          ))}
        </div>
      ) : items.length === 0 && error === null ? (
        <CardEmpty icon={Store}>
          <div className="flex flex-col items-start gap-2">
            <span>
              {debouncedQuery
                ? t("extensions.storeEmptySearch", { query: debouncedQuery })
                : t("extensions.storeEmpty")}
            </span>
            {debouncedQuery && agent !== "antigravity" && (
              <>
                <span className="text-xs text-muted-foreground/85">{t("extensions.storeEmptySearchHint")}</span>
                <Button
                  type="button"
                  size="xs"
                  variant="outline"
                  onClick={() =>
                    setSourcesRequest((prev) => ({
                      seq: (prev?.seq ?? 0) + 1,
                      agent: agent ?? "claude_code",
                      source: debouncedQuery.includes("/") ? debouncedQuery : undefined,
                    }))
                  }
                >
                  <Plus className="size-3" aria-hidden />
                  <span>{t("extensions.storeAddSourceCta")}</span>
                </Button>
              </>
            )}
          </div>
        </CardEmpty>
      ) : items.length > 0 ? (
        <>
          <ul
            className={cn(
              "grid gap-2 transition-opacity duration-150 sm:grid-cols-2",
              loading && "opacity-60",
            )}
          >
            {items.map((plugin) => (
              <CatalogCard
                key={`${plugin.agent}:${plugin.id}`}
                plugin={plugin}
                onOpen={handleOpenPlugin}
                onInstall={handleOpenInstall}
              />
            ))}
          </ul>

          {hasMore && (
            <div className="flex justify-center pt-1">
              <Button type="button" variant="outline" size="sm" disabled={loadingMore || loading} onClick={loadMore}>
                {loadingMore && <Loader2 className="size-3.5 animate-spin" aria-hidden />}
                <span>{t("extensions.storeLoadMore")}</span>
              </Button>
            </div>
          )}
        </>
      ) : null}

      {/* Secondary management cards */}
      <div className="flex min-w-0 flex-col gap-4">
        <AntigravityInstallCard onMutated={handleMutated} />
        <MarketplacesCard onMutated={handleMutated} openRequest={sourcesRequest} />
      </div>

      {/* Plugin detail sheet */}
      <CatalogDetailSheet
        plugin={selectedPlugin}
        onOpenChange={(open) => {
          if (!open) setSelectedPlugin(null);
        }}
        onInstall={handleOpenInstall}
      />

      {/* Plugin install dialog */}
      <InstallPluginDialog
        plugin={installTarget}
        onOpenChange={(open) => {
          if (!open) setInstallTarget(null);
        }}
        onInstalled={handleInstalled}
      />
    </div>
  );
}
