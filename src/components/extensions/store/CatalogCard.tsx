import { memo } from "react";
import { Check, Download, Zap } from "lucide-react";
import type { CatalogPlugin } from "@/bindings/CatalogPlugin";
import { AgentLogo } from "@/components/ui/AgentLogo";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { t } from "@/i18n";
import { AGENTS } from "@/lib/agents";
import { formatTokens } from "@/lib/format";
import { pluginComponentLabels } from "../extensionMeta";

interface CatalogCardProps {
  plugin: CatalogPlugin;
  onOpen: (plugin: CatalogPlugin) => void;
  onInstall: (plugin: CatalogPlugin) => void;
}

/** One plugin entry in the store grid; opens the detail sheet on click/Enter. */
export const CatalogCard = memo(function CatalogCard({ plugin, onOpen, onInstall }: CatalogCardProps) {
  const chips = plugin.components ? pluginComponentLabels(plugin.components) : [];

  return (
    <li className="min-w-0">
      <div
        role="button"
        tabIndex={0}
        aria-label={t("extensions.storeOpenDetails", { name: plugin.name })}
        onClick={() => onOpen(plugin)}
        onKeyDown={(e) => {
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            onOpen(plugin);
          }
        }}
        className="flex h-full min-w-0 cursor-pointer flex-col gap-2 rounded-lg border bg-background/40 px-3 py-2.5 transition-colors duration-150 outline-none hover:bg-accent/50 focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/50"
      >
        {/* Top identity row */}
        <div className="flex min-w-0 flex-wrap items-center gap-1.5">
          <Tooltip>
            <TooltipTrigger asChild>
              <span className="inline-flex shrink-0 items-center">
                <AgentLogo agent={plugin.agent} size={15} />
              </span>
            </TooltipTrigger>
            <TooltipContent>{AGENTS[plugin.agent].label}</TooltipContent>
          </Tooltip>
          <span className="truncate text-sm font-medium text-foreground">{plugin.name}</span>
          {plugin.version && (
            <Badge variant="secondary" className="font-mono text-[10px]">
              {plugin.version}
            </Badge>
          )}
          <Badge
            variant="outline"
            title={`@${plugin.marketplace}`}
            className="max-w-52 min-w-0 justify-start font-mono text-[10px] text-muted-foreground"
          >
            <span className="truncate">@{plugin.marketplace}</span>
          </Badge>
        </div>

        {/* Description (2-line reserve so cards align in the grid; Codex catalogs have none) */}
        {plugin.description && (
          <p className="line-clamp-2 min-h-8 text-xs leading-4 text-muted-foreground">{plugin.description}</p>
        )}

        {/* Footer metadata + install action */}
        <div className="mt-auto flex flex-wrap items-center justify-between gap-2 pt-0.5">
          <div className="flex min-w-0 flex-wrap items-center gap-1">
            {plugin.installCount !== null && (
              <span className="mr-1 inline-flex items-center gap-1 font-mono text-[11px] tabular-nums text-muted-foreground">
                <Download className="size-3 shrink-0" aria-hidden />
                <span>{t("extensions.storeInstalls", { n: formatTokens(plugin.installCount) })}</span>
              </span>
            )}
            {chips.map((chip) => (
              <CatalogChip key={chip.key} label={chip.label} hint={chip.hint} />
            ))}
            {plugin.contextTokens !== null && plugin.contextTokens > 0 && (
              <Tooltip>
                <TooltipTrigger asChild>
                  <Badge variant="outline" className="gap-1 font-mono text-[10px] tabular-nums text-muted-foreground">
                    <Zap className="size-2.5" aria-hidden />
                    <span>{t("extensions.pluginContextTokens", { n: formatTokens(plugin.contextTokens) })}</span>
                  </Badge>
                </TooltipTrigger>
                <TooltipContent className="max-w-xs">{t("extensions.pluginContextTokensHint")}</TooltipContent>
              </Tooltip>
            )}
            {plugin.category && (
              <Badge variant="outline" className="text-[10px] text-muted-foreground">
                {plugin.category}
              </Badge>
            )}
          </div>

          <div className="shrink-0">
            {plugin.installed ? (
              <span className="inline-flex items-center gap-1 text-xs font-medium text-ok">
                <Check className="size-3.5" aria-hidden />
                <span>{t("extensions.storeInstalled")}</span>
              </span>
            ) : (
              <Button
                type="button"
                variant="outline"
                size="xs"
                onClick={(e) => {
                  e.stopPropagation();
                  onInstall(plugin);
                }}
                onKeyDown={(e) => {
                  e.stopPropagation();
                }}
              >
                <Download className="size-3" aria-hidden />
                <span>{t("extensions.storeInstall")}</span>
              </Button>
            )}
          </div>
        </div>
      </div>
    </li>
  );
});

function CatalogChip({ label, hint }: { label: string; hint: string | null }) {
  const badge = (
    <Badge variant="secondary" className="text-[10px]">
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
