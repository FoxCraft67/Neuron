import { useEffect, useState } from "react";
import { AlertCircle, Check, Download, ExternalLink } from "lucide-react";
import type { CatalogPlugin } from "@/bindings/CatalogPlugin";
import { AgentLogo } from "@/components/ui/AgentLogo";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetFooter,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { Skeleton } from "@/components/ui/skeleton";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { t } from "@/i18n";
import { AGENTS } from "@/lib/agents";
import { formatInteger, formatTokens } from "@/lib/format";
import { ipc, ipcErrorMessage } from "@/lib/ipc";
import { pluginComponentLabels } from "../extensionMeta";

interface CatalogDetailSheetProps {
  plugin: CatalogPlugin | null;
  onOpenChange: (open: boolean) => void;
  onInstall: (plugin: CatalogPlugin) => void;
}

/** Right-side sheet showing full metadata, components, and lazy Claude CLI details for a catalog plugin. */
export function CatalogDetailSheet({ plugin, onOpenChange, onInstall }: CatalogDetailSheetProps) {
  const [detailsText, setDetailsText] = useState<string | null>(null);
  const [detailsLoading, setDetailsLoading] = useState(false);
  const [detailsError, setDetailsError] = useState<string | null>(null);

  const pluginAgent = plugin?.agent ?? null;
  const pluginId = plugin?.id ?? null;

  useEffect(() => {
    if (pluginAgent !== "claude_code" || pluginId === null) {
      setDetailsText(null);
      setDetailsLoading(false);
      setDetailsError(null);
      return;
    }

    let cancelled = false;
    setDetailsText(null);
    setDetailsError(null);
    setDetailsLoading(true);

    void ipc
      .pluginDetails(pluginAgent, pluginId)
      .then((text) => {
        if (cancelled) return;
        setDetailsText(text.trim());
        setDetailsLoading(false);
      })
      .catch((err: unknown) => {
        if (cancelled) return;
        setDetailsError(ipcErrorMessage(err));
        setDetailsLoading(false);
      });

    return () => {
      cancelled = true;
    };
  }, [pluginAgent, pluginId]);

  const chips = plugin?.components ? pluginComponentLabels(plugin.components) : [];
  const sourceUrl = plugin?.sourceUrl?.startsWith("https://") ? plugin.sourceUrl : null;

  return (
    <Sheet open={plugin !== null} onOpenChange={onOpenChange}>
      <SheetContent side="right" className="w-full sm:max-w-md">
        {plugin && (
          <>
            <SheetHeader className="pr-10">
              <div className="flex min-w-0 items-center gap-2">
                <AgentLogo agent={plugin.agent} size={18} className="shrink-0" />
                <SheetTitle className="truncate">{plugin.name}</SheetTitle>
              </div>
              <SheetDescription>{AGENTS[plugin.agent].label}</SheetDescription>
              <div className="mt-1 flex flex-wrap items-center gap-1.5">
                {plugin.version && (
                  <Badge variant="secondary" className="font-mono text-[10px]">
                    {plugin.version}
                  </Badge>
                )}
                <Badge
                  variant="outline"
                  title={`@${plugin.marketplace}`}
                  className="max-w-full min-w-0 justify-start font-mono text-[10px] text-muted-foreground"
                >
                  <span className="truncate">@{plugin.marketplace}</span>
                </Badge>
                {plugin.author && (
                  <span className="text-xs text-muted-foreground">
                    {t("extensions.pluginBy", { author: plugin.author })}
                  </span>
                )}
              </div>
            </SheetHeader>

            <div className="flex flex-1 flex-col gap-4 overflow-y-auto px-4">
              {/* Full description */}
              <p
                className={
                  plugin.description
                    ? "whitespace-pre-line text-sm text-foreground/90"
                    : "text-sm text-muted-foreground"
                }
              >
                {plugin.description || t("extensions.noDescription")}
              </p>

              {/* Structured facts */}
              <dl className="grid grid-cols-2 gap-x-4 gap-y-2.5 rounded-lg border bg-background/40 p-3 text-xs">
                {plugin.installCount !== null && (
                  <div className="flex flex-col gap-0.5">
                    <dt className="text-muted-foreground">{t("extensions.storeInstallsLabel")}</dt>
                    <dd className="font-mono tabular-nums text-foreground">{formatInteger(plugin.installCount)}</dd>
                  </div>
                )}
                {plugin.category && (
                  <div className="flex flex-col gap-0.5">
                    <dt className="text-muted-foreground">{t("extensions.storeCategory")}</dt>
                    <dd className="truncate text-foreground">{plugin.category}</dd>
                  </div>
                )}
                {plugin.contextTokens !== null && plugin.contextTokens > 0 && (
                  <div className="flex flex-col gap-0.5">
                    <dt className="text-muted-foreground">{t("extensions.storeContextLabel")}</dt>
                    <dd className="font-mono tabular-nums text-foreground">
                      {t("extensions.pluginContextTokens", { n: formatTokens(plugin.contextTokens) })}
                    </dd>
                  </div>
                )}
                <div className="flex flex-col gap-0.5">
                  <dt className="text-muted-foreground">{t("extensions.storeStatusLabel")}</dt>
                  <dd>
                    {plugin.installed ? (
                      <span className="inline-flex items-center gap-1 font-medium text-ok">
                        <Check className="size-3.5" aria-hidden />
                        <span>{t("extensions.storeInstalled")}</span>
                      </span>
                    ) : (
                      <span className="text-muted-foreground">{t("extensions.storeNotInstalled")}</span>
                    )}
                  </dd>
                </div>
              </dl>

              {/* Components */}
              <section className="flex flex-col gap-1.5">
                <h3 className="text-xs font-medium text-muted-foreground">{t("extensions.storeComponentsTitle")}</h3>
                {plugin.components === null || chips.length === 0 ? (
                  <p className="text-xs text-muted-foreground">{t("extensions.storeComponentsUnknown")}</p>
                ) : (
                  <div className="flex flex-wrap items-center gap-1.5">
                    {chips.map((chip) => (
                      <DetailChip key={chip.key} label={chip.label} hint={chip.hint} />
                    ))}
                  </div>
                )}
              </section>

              {/* Source link */}
              {sourceUrl && (
                <div>
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={() => void ipc.openLink(sourceUrl).catch(() => undefined)}
                  >
                    <ExternalLink className="size-3.5" aria-hidden />
                    <span>{t("extensions.storeSource")}</span>
                  </Button>
                </div>
              )}

              {/* Lazy CLI details (Claude Code only) */}
              {plugin.agent === "claude_code" && (
                <section className="flex flex-col gap-1.5">
                  <h3 className="text-xs font-medium text-muted-foreground">{t("extensions.storeDetailsTitle")}</h3>
                  {detailsLoading ? (
                    <div className="flex flex-col gap-2 py-1" aria-busy="true">
                      <span className="sr-only">{t("extensions.storeDetailsLoading")}</span>
                      <Skeleton className="h-3.5 w-full" />
                      <Skeleton className="h-3.5 w-5/6" />
                      <Skeleton className="h-3.5 w-4/5" />
                      <Skeleton className="h-3.5 w-2/3" />
                    </div>
                  ) : detailsError !== null ? (
                    <div className="flex items-start gap-1.5 rounded-lg border border-destructive/30 bg-background/40 p-2.5 text-xs text-destructive">
                      <AlertCircle className="mt-0.5 size-3.5 shrink-0" aria-hidden />
                      <div className="flex min-w-0 flex-col gap-0.5">
                        <span className="font-medium">{t("extensions.storeDetailsFailed")}</span>
                        <span className="break-words text-destructive/90">{detailsError}</span>
                      </div>
                    </div>
                  ) : detailsText ? (
                    <pre className="max-h-72 overflow-auto rounded-lg border bg-background/40 p-3 font-mono text-[11px] leading-relaxed whitespace-pre-wrap text-muted-foreground">
                      {detailsText}
                    </pre>
                  ) : (
                    <p className="text-xs text-muted-foreground">{t("extensions.storeDetailsEmpty")}</p>
                  )}
                </section>
              )}
            </div>

            <SheetFooter>
              {plugin.installed ? (
                <div className="flex w-full items-center justify-center gap-1.5 rounded-lg border bg-background/40 py-2 text-xs font-medium text-ok">
                  <Check className="size-3.5" aria-hidden />
                  <span>{t("extensions.storeInstalled")}</span>
                </div>
              ) : (
                <Button type="button" className="w-full" onClick={() => onInstall(plugin)}>
                  <Download className="size-3.5" aria-hidden />
                  <span>{t("extensions.storeInstall")}</span>
                </Button>
              )}
            </SheetFooter>
          </>
        )}
      </SheetContent>
    </Sheet>
  );
}

function DetailChip({ label, hint }: { label: string; hint: string | null }) {
  const badge = (
    <Badge variant="secondary" className="text-[11px]">
      {label}
    </Badge>
  );
  if (!hint) return badge;
  return (
    <Tooltip>
      <TooltipTrigger asChild>{badge}</TooltipTrigger>
      <TooltipContent className="max-w-xs">{hint}</TooltipContent>
    </Tooltip>
  );
}
