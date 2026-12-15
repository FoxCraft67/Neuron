import { type FormEvent, useCallback, useEffect, useRef, useState } from "react";
import { AlertCircle, ChevronRight, Loader2, Plus, RefreshCw, Trash2, TriangleAlert } from "lucide-react";
import { cn } from "cn";
import type { AgentKind } from "@/bindings/AgentKind";
import type { MarketplaceEntry } from "@/bindings/MarketplaceEntry";
import type { MarketplaceList } from "@/bindings/MarketplaceList";
import { Alert, AlertAction, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { AgentLogo } from "@/components/ui/AgentLogo";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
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
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Skeleton } from "@/components/ui/skeleton";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { t } from "@/i18n";
import { AGENTS } from "@/lib/agents";
import { ipc, ipcErrorMessage } from "@/lib/ipc";
import { toast } from "@/stores/toast";
import { CountPill } from "../CountPill";

/** Display order matching AGENT_ORDER (Antigravity marketplaces are read-only from agy cache). */
const SOURCE_DISPLAY_AGENTS: readonly AgentKind[] = ["claude_code", "antigravity", "codex"];
/** Agents whose CLI supports adding/updating marketplaces. */
const MARKETPLACE_CLI_AGENTS: readonly AgentKind[] = ["claude_code", "codex"];

interface MarketplacesCardProps {
  onMutated: () => void;
  openRequest?: { seq: number; agent?: AgentKind; source?: string } | null;
}

/** Collapsible management card for Claude Code, Antigravity & Codex plugin marketplaces (sources). */
export function MarketplacesCard({ onMutated, openRequest }: MarketplacesCardProps) {
  const [open, setOpen] = useState(false);
  const cardRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const [list, setList] = useState<MarketplaceList | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [updatingAgent, setUpdatingAgent] = useState<Partial<Record<AgentKind, boolean>>>({});
  const [addAgent, setAddAgent] = useState<AgentKind>("claude_code");
  const [newSource, setNewSource] = useState("");
  const [adding, setAdding] = useState(false);
  const [removeTarget, setRemoveTarget] = useState<MarketplaceEntry | null>(null);
  const [removing, setRemoving] = useState(false);

  const loadedOnceRef = useRef(false);
  const reqIdRef = useRef(0);

  const loadMarketplaces = useCallback(() => {
    const reqId = ++reqIdRef.current;
    setLoading(true);
    setError(null);
    void ipc
      .listPluginMarketplaces()
      .then((res) => {
        if (reqId !== reqIdRef.current) return;
        setList(res);
        setLoading(false);
      })
      .catch((err: unknown) => {
        if (reqId !== reqIdRef.current) return;
        setError(ipcErrorMessage(err));
        setLoading(false);
      });
  }, []);

  useEffect(() => {
    if (open && !loadedOnceRef.current) {
      loadedOnceRef.current = true;
      loadMarketplaces();
    }
  }, [open, loadMarketplaces]);

  useEffect(() => {
    if (!openRequest) return;
    setOpen(true);
    if (openRequest.agent === "claude_code" || openRequest.agent === "codex") {
      setAddAgent(openRequest.agent);
    }
    if (openRequest.source) {
      setNewSource(openRequest.source);
    }
    requestAnimationFrame(() => {
      cardRef.current?.scrollIntoView({ behavior: "smooth", block: "nearest" });
      inputRef.current?.focus();
    });
  }, [openRequest]);

  useEffect(() => {
    return () => {
      reqIdRef.current += 1;
    };
  }, []);

  const handleUpdateAgent = async (agent: AgentKind) => {
    if (updatingAgent[agent]) return;
    setUpdatingAgent((prev) => ({ ...prev, [agent]: true }));
    try {
      await ipc.updatePluginMarketplaces(agent);
      toast({
        tone: "ok",
        title: t("extensions.storeSourcesUpdated", { agent: AGENTS[agent].label }),
      });
      loadMarketplaces();
      onMutated();
    } catch (err: unknown) {
      toast({
        tone: "danger",
        title: t("extensions.storeSourcesUpdateFailed", { agent: AGENTS[agent].label }),
        description: ipcErrorMessage(err),
      });
    } finally {
      setUpdatingAgent((prev) => ({ ...prev, [agent]: false }));
    }
  };

  const handleAddSource = async (e: FormEvent) => {
    e.preventDefault();
    const source = newSource.trim();
    if (!source || adding) return;
    setAdding(true);
    try {
      await ipc.addPluginMarketplace(addAgent, source);
      toast({
        tone: "ok",
        title: t("extensions.storeSourceAdded", { source }),
      });
      setNewSource("");
      loadMarketplaces();
      onMutated();
    } catch (err: unknown) {
      toast({
        tone: "danger",
        title: t("extensions.storeSourceAddFailed"),
        description: ipcErrorMessage(err),
      });
    } finally {
      setAdding(false);
    }
  };

  const confirmRemove = async () => {
    if (!removeTarget || removing) return;
    setRemoving(true);
    try {
      await ipc.removePluginMarketplace(removeTarget.agent, removeTarget.name);
      toast({
        tone: "ok",
        title: t("extensions.storeSourceRemoved", { name: removeTarget.name }),
      });
      setRemoveTarget(null);
      loadMarketplaces();
      onMutated();
    } catch (err: unknown) {
      toast({
        tone: "danger",
        title: t("extensions.storeSourceRemoveFailed"),
        description: ipcErrorMessage(err),
      });
    } finally {
      setRemoving(false);
    }
  };

  return (
    <>
      <Card ref={cardRef} size="sm" className="min-w-0">
        <Collapsible open={open} onOpenChange={setOpen}>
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
                    <span>{t("extensions.storeSourcesTitle")}</span>
                    {list && <CountPill value={list.marketplaces.length} />}
                  </CardTitle>
                  <CardDescription className="pl-6 text-xs">
                    {t("extensions.storeSourcesDescription")}
                  </CardDescription>
                </div>
              </button>
            </CollapsibleTrigger>
          </CardHeader>

          <CollapsibleContent>
            <CardContent className="flex min-w-0 flex-col gap-4 pt-0">
              {list && list.warnings.length > 0 && (
                <Alert>
                  <TriangleAlert aria-hidden />
                  <AlertDescription className="text-xs">
                    {list.warnings.map((w, i) => (
                      <div key={i}>{w}</div>
                    ))}
                  </AlertDescription>
                </Alert>
              )}

              {error !== null && list === null ? (
                <Alert variant="destructive" className="has-data-[slot=alert-action]:pr-28">
                  <AlertCircle aria-hidden />
                  <AlertTitle>{t("extensions.storeSourcesLoadFailed")}</AlertTitle>
                  <AlertDescription>{error}</AlertDescription>
                  <AlertAction>
                    <Button type="button" size="xs" variant="outline" onClick={loadMarketplaces}>
                      {t("common.retry")}
                    </Button>
                  </AlertAction>
                </Alert>
              ) : loading && list === null ? (
                <div className="flex flex-col gap-2">
                  <Skeleton className="h-10 w-full rounded-lg" />
                  <Skeleton className="h-10 w-full rounded-lg" />
                </div>
              ) : (
                <>
                  {SOURCE_DISPLAY_AGENTS.map((agent) => {
                    const entries = list ? list.marketplaces.filter((m) => m.agent === agent) : [];
                    const canUpdate = MARKETPLACE_CLI_AGENTS.includes(agent);
                    const isUpdating = Boolean(updatingAgent[agent]);
                    return (
                      <section key={agent} className="flex min-w-0 flex-col gap-1.5">
                        <div className="flex items-center justify-between gap-2">
                          <div className="flex items-center gap-1.5 text-xs font-medium text-foreground">
                            <AgentLogo agent={agent} size={14} className="shrink-0" />
                            <span>{AGENTS[agent].label}</span>
                          </div>
                          {canUpdate && (
                            <Button
                              type="button"
                              variant="ghost"
                              size="xs"
                              disabled={isUpdating}
                              onClick={() => void handleUpdateAgent(agent)}
                            >
                              <RefreshCw className={cn("size-3", isUpdating && "animate-spin")} aria-hidden />
                              <span>{t("extensions.storeSourcesUpdate")}</span>
                            </Button>
                          )}
                        </div>

                        {entries.length === 0 ? (
                          <p className="rounded-lg border border-dashed px-3 py-2 text-xs text-muted-foreground">
                            {t("extensions.storeSourcesEmpty")}
                          </p>
                        ) : (
                          <ul className="flex min-w-0 flex-col divide-y rounded-lg border bg-background/40">
                            {entries.map((entry) => {
                              const detail = entry.source ?? entry.path;
                              return (
                                <li
                                  key={`${entry.agent}:${entry.name}`}
                                  className="flex min-w-0 items-center justify-between gap-2 px-3 py-2"
                                >
                                  <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                                    <span className="truncate text-sm font-medium text-foreground">{entry.name}</span>
                                    {detail && (
                                      <span className="truncate font-mono text-xs text-muted-foreground">{detail}</span>
                                    )}
                                  </div>
                                  {entry.canRemove && (
                                    <Tooltip>
                                      <TooltipTrigger asChild>
                                        <Button
                                          type="button"
                                          variant="ghost"
                                          size="icon-sm"
                                          className="size-7 shrink-0 text-muted-foreground hover:text-destructive"
                                          aria-label={t("extensions.storeSourceRemoveAria", { name: entry.name })}
                                          onClick={() => setRemoveTarget(entry)}
                                        >
                                          <Trash2 className="size-3.5" aria-hidden />
                                        </Button>
                                      </TooltipTrigger>
                                      <TooltipContent>
                                        {t("extensions.storeSourceRemoveAria", { name: entry.name })}
                                      </TooltipContent>
                                    </Tooltip>
                                  )}
                                </li>
                              );
                            })}
                          </ul>
                        )}
                      </section>
                    );
                  })}

                  {/* Add a marketplace form */}
                  <form
                    onSubmit={(e) => void handleAddSource(e)}
                    className="flex min-w-0 flex-col gap-2 border-t pt-3 sm:flex-row sm:items-center"
                  >
                    <Select
                      value={addAgent}
                      onValueChange={(v) => {
                        if (v === "claude_code" || v === "codex") setAddAgent(v);
                      }}
                      disabled={adding}
                    >
                      <SelectTrigger className="w-full text-xs sm:w-36" aria-label={t("extensions.storeAgentLabel")}>
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {MARKETPLACE_CLI_AGENTS.map((a) => (
                          <SelectItem key={a} value={a} className="text-xs">
                            <span className="inline-flex items-center gap-1.5">
                              <AgentLogo agent={a} size={13} className="shrink-0" />
                              <span>{AGENTS[a].short}</span>
                            </span>
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>

                    <Input
                      ref={inputRef}
                      value={newSource}
                      onChange={(e) => setNewSource(e.target.value)}
                      placeholder={t("extensions.storeSourceAddPlaceholder")}
                      className="h-8 flex-1 font-mono text-xs"
                      disabled={adding}
                    />

                    <Button type="submit" size="sm" disabled={adding || newSource.trim().length === 0}>
                      {adding ? (
                        <Loader2 className="size-3.5 animate-spin" aria-hidden />
                      ) : (
                        <Plus className="size-3.5" aria-hidden />
                      )}
                      <span>{t("extensions.storeSourceAdd")}</span>
                    </Button>
                  </form>
                </>
              )}
            </CardContent>
          </CollapsibleContent>
        </Collapsible>
      </Card>

      {/* Confirm marketplace removal */}
      <Dialog
        open={removeTarget !== null}
        onOpenChange={(nextOpen) => {
          if (!nextOpen && !removing) setRemoveTarget(null);
        }}
      >
        <DialogContent
          className="sm:max-w-md"
          onEscapeKeyDown={(e) => {
            if (removing) e.preventDefault();
          }}
          onInteractOutside={(e) => {
            if (removing) e.preventDefault();
          }}
        >
          {removeTarget && (
            <>
              <DialogHeader>
                <DialogTitle>{t("extensions.storeSourceRemoveTitle", { name: removeTarget.name })}</DialogTitle>
                <DialogDescription>
                  {t("extensions.storeSourceRemoveDescription", { agent: AGENTS[removeTarget.agent].label })}
                </DialogDescription>
              </DialogHeader>
              <DialogFooter>
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => setRemoveTarget(null)}
                  disabled={removing}
                >
                  {t("common.cancel")}
                </Button>
                <Button
                  type="button"
                  variant="destructive"
                  onClick={() => void confirmRemove()}
                  disabled={removing}
                >
                  {removing && <Loader2 className="size-3.5 animate-spin" aria-hidden />}
                  <span>
                    {removing ? t("extensions.storeSourceRemoving") : t("extensions.storeSourceRemoveConfirm")}
                  </span>
                </Button>
              </DialogFooter>
            </>
          )}
        </DialogContent>
      </Dialog>
    </>
  );
}
