import { useEffect, useMemo, useState } from "react";
import { Copy, ExternalLink, Loader2, TriangleAlert } from "lucide-react";
import type { CatalogPlugin } from "@/bindings/CatalogPlugin";
import type { ExtensionScope } from "@/bindings/ExtensionScope";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { t } from "@/i18n";
import { AGENTS } from "@/lib/agents";
import { deviceOfProject } from "@/lib/deviceRouting";
import { ipc, ipcErrorMessage } from "@/lib/ipc";
import { useNav } from "@/stores/nav";
import { toast } from "@/stores/toast";

interface InstallPluginDialogProps {
  plugin: CatalogPlugin | null;
  onOpenChange: (open: boolean) => void;
  onInstalled: () => void;
}

/** Confirmation & scope picker dialog for installing a plugin from the catalog. */
export function InstallPluginDialog({ plugin, onOpenChange, onInstalled }: InstallPluginDialogProps) {
  const projects = useNav((s) => s.projects);
  const localProjects = useMemo(
    () => projects.filter((p) => deviceOfProject(p.id) === null),
    [projects],
  );

  const [scope, setScope] = useState<"user" | "project">("user");
  const [projectId, setProjectId] = useState("");
  const [installing, setInstalling] = useState(false);

  const pluginKey = plugin ? `${plugin.agent}:${plugin.id}` : null;

  useEffect(() => {
    setScope("user");
    setInstalling(false);
  }, [pluginKey]);

  useEffect(() => {
    if (localProjects.length === 0) {
      setProjectId("");
    } else if (!localProjects.some((p) => p.id === projectId)) {
      setProjectId(localProjects[0]!.id);
    }
  }, [localProjects, projectId]);

  const handleCopyCommand = async (command: string) => {
    try {
      await navigator.clipboard.writeText(command);
      toast({ tone: "ok", title: t("extensions.copied") });
    } catch {
      /* clipboard denied */
    }
  };

  const handleInstall = async () => {
    if (!plugin || installing) return;
    const effectiveScope: ExtensionScope = plugin.agent === "claude_code" ? scope : "user";
    if (effectiveScope === "project" && !projectId) return;

    setInstalling(true);
    try {
      await ipc.installPlugin({
        agent: plugin.agent,
        id: plugin.id,
        scope: effectiveScope,
        projectId: effectiveScope === "project" ? projectId : null,
      });
      toast({
        tone: "ok",
        title: t("extensions.storeInstallSuccess", { name: plugin.name }),
        description: t("extensions.pluginNextSession"),
      });
      onInstalled();
      onOpenChange(false);
    } catch (err: unknown) {
      toast({
        tone: "danger",
        title: t("extensions.storeInstallFailed"),
        description: ipcErrorMessage(err),
      });
    } finally {
      setInstalling(false);
    }
  };

  const sourceUrl = plugin?.sourceUrl?.startsWith("https://") ? plugin.sourceUrl : null;
  const showRisk =
    plugin !== null &&
    (plugin.components === null ||
      plugin.components.hooks ||
      plugin.components.mcpServers > 0 ||
      plugin.requiresCommand);

  const cliCommand =
    plugin?.agent === "claude_code"
      ? `claude plugin install ${plugin.id}`
      : plugin?.agent === "antigravity"
        ? `agy plugin install ${plugin.id}`
        : plugin?.agent === "codex"
          ? `codex plugin add ${plugin.id}`
          : null;

  const canConfirm =
    plugin !== null &&
    !installing &&
    !(plugin.agent === "claude_code" && scope === "project" && !projectId);

  return (
    <Dialog
      open={plugin !== null}
      onOpenChange={(open) => {
        if (!open && !installing) onOpenChange(false);
      }}
    >
      <DialogContent
        className="sm:max-w-md"
        showCloseButton={!installing}
        onEscapeKeyDown={(e) => {
          if (installing) e.preventDefault();
        }}
        onInteractOutside={(e) => {
          if (installing) e.preventDefault();
        }}
      >
        {plugin && (
          <>
            <DialogHeader>
              <DialogTitle>{t("extensions.storeInstallTitle", { name: plugin.name })}</DialogTitle>
              <DialogDescription>
                {t("extensions.storeInstallDescription", { agent: AGENTS[plugin.agent].label })}
              </DialogDescription>
            </DialogHeader>

            <div className="flex flex-col gap-3.5">
              {/* Scope selector */}
              {plugin.agent === "claude_code" ? (
                <div className="flex flex-col gap-2">
                  <Label>{t("extensions.storeScope")}</Label>
                  <ToggleGroup
                    type="single"
                    variant="outline"
                    size="sm"
                    spacing={0}
                    value={scope}
                    onValueChange={(v) => {
                      if (v === "user" || v === "project") setScope(v);
                    }}
                    className="w-full"
                    disabled={installing}
                  >
                    <ToggleGroupItem value="user" className="h-8 flex-1 text-xs">
                      {t("extensions.storeScopeUser")}
                    </ToggleGroupItem>
                    <ToggleGroupItem
                      value="project"
                      className="h-8 flex-1 text-xs"
                      disabled={localProjects.length === 0 || installing}
                    >
                      {t("extensions.storeScopeProject")}
                    </ToggleGroupItem>
                  </ToggleGroup>

                  {scope === "project" && (
                    localProjects.length > 0 ? (
                      <Select value={projectId} onValueChange={setProjectId} disabled={installing}>
                        <SelectTrigger className="w-full text-xs" aria-label={t("extensions.storeScopeProjectPick")}>
                          <SelectValue placeholder={t("extensions.storeScopeProjectPick")} />
                        </SelectTrigger>
                        <SelectContent>
                          {localProjects.map((p) => (
                            <SelectItem key={p.id} value={p.id} className="text-xs">
                              <span className="truncate">{p.name}</span>
                            </SelectItem>
                          ))}
                        </SelectContent>
                      </Select>
                    ) : (
                      <p className="text-xs text-muted-foreground">{t("extensions.storeScopeNoProject")}</p>
                    )
                  )}
                </div>
              ) : (
                <p className="rounded-lg border border-dashed px-2.5 py-2 text-xs text-muted-foreground">
                  {t("extensions.storeScopeUserOnly", { agent: AGENTS[plugin.agent].label })}
                </p>
              )}

              {/* Execution risk notice */}
              {showRisk && (
                <Alert>
                  <TriangleAlert className="text-warn" aria-hidden />
                  <AlertTitle className="text-xs">{t("extensions.storeRiskTitle")}</AlertTitle>
                  <AlertDescription className="flex flex-col items-start gap-1.5 text-xs">
                    <span>{t("extensions.storeRiskBody")}</span>
                    {sourceUrl && (
                      <Button
                        type="button"
                        variant="link"
                        size="xs"
                        className="h-auto p-0 text-xs"
                        onClick={() => void ipc.openLink(sourceUrl).catch(() => undefined)}
                      >
                        <span>{t("extensions.storeSource")}</span>
                        <ExternalLink className="size-3" aria-hidden />
                      </Button>
                    )}
                  </AlertDescription>
                </Alert>
              )}

              {/* Marketplace command confirmation hint */}
              {plugin.requiresCommand && (
                <div className="flex flex-col gap-2 rounded-lg border bg-background/40 p-3">
                  <p className="text-xs text-muted-foreground">{t("extensions.storeRequiresCommand")}</p>
                  {cliCommand && (
                    <div className="flex items-center justify-between gap-2 rounded-md border bg-muted/40 px-2.5 py-1.5">
                      <code className="min-w-0 flex-1 truncate font-mono text-[11px] text-foreground">
                        {cliCommand}
                      </code>
                      <Button
                        type="button"
                        variant="ghost"
                        size="icon-xs"
                        aria-label={t("extensions.copyCommand")}
                        onClick={() => void handleCopyCommand(cliCommand)}
                      >
                        <Copy className="size-3" aria-hidden />
                      </Button>
                    </div>
                  )}
                </div>
              )}
            </div>

            <DialogFooter>
              <Button
                type="button"
                variant="outline"
                onClick={() => onOpenChange(false)}
                disabled={installing}
              >
                {t("common.cancel")}
              </Button>
              <Button type="button" onClick={() => void handleInstall()} disabled={!canConfirm}>
                {installing && <Loader2 className="size-3.5 animate-spin" aria-hidden />}
                <span>
                  {installing ? t("extensions.storeInstalling") : t("extensions.storeInstallConfirm")}
                </span>
              </Button>
            </DialogFooter>
          </>
        )}
      </DialogContent>
    </Dialog>
  );
}
