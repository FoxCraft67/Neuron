import { type FormEvent, useState } from "react";
import { Download, Import, Loader2 } from "lucide-react";
import { AgentLogo } from "@/components/ui/AgentLogo";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { t } from "@/i18n";
import { ipc, ipcErrorMessage } from "@/lib/ipc";
import { toast } from "@/stores/toast";

interface AntigravityInstallCardProps {
  onMutated: () => void;
}

/** Antigravity direct install by plugin name/URL/path, or import from Claude Code. */
export function AntigravityInstallCard({ onMutated }: AntigravityInstallCardProps) {
  const [pluginRef, setPluginRef] = useState("");
  const [installing, setInstalling] = useState(false);
  const [importing, setImporting] = useState(false);

  const busy = installing || importing;

  const handleInstall = async (e: FormEvent) => {
    e.preventDefault();
    const id = pluginRef.trim();
    if (!id || busy) return;
    setInstalling(true);
    try {
      await ipc.installPlugin({
        agent: "antigravity",
        id,
        scope: "user",
        projectId: null,
      });
      toast({
        tone: "ok",
        title: t("extensions.storeInstallSuccess", { name: id }),
        description: t("extensions.pluginNextSession"),
      });
      setPluginRef("");
      onMutated();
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

  const handleImportClaude = async () => {
    if (busy) return;
    setImporting(true);
    try {
      const output = await ipc.importClaudePluginsIntoAntigravity();
      const summary = output.trim();
      toast({
        tone: "ok",
        title: t("extensions.storeAgyImported"),
        description: summary || t("extensions.pluginNextSession"),
      });
      onMutated();
    } catch (err: unknown) {
      toast({
        tone: "danger",
        title: t("extensions.storeAgyImportFailed"),
        description: ipcErrorMessage(err),
      });
    } finally {
      setImporting(false);
    }
  };

  return (
    <Card size="sm" className="min-w-0">
      <CardHeader>
        <CardTitle className="flex items-center gap-2 text-sm">
          <AgentLogo agent="antigravity" size={15} className="shrink-0" />
          <span>{t("extensions.storeAgyTitle")}</span>
        </CardTitle>
        <CardDescription className="text-xs">{t("extensions.storeAgyDescription")}</CardDescription>
      </CardHeader>

      <CardContent className="flex min-w-0 flex-col gap-3">
        <form onSubmit={(e) => void handleInstall(e)} className="flex min-w-0 flex-col gap-2 sm:flex-row sm:items-center">
          <Input
            value={pluginRef}
            onChange={(e) => setPluginRef(e.target.value)}
            placeholder={t("extensions.storeAgyPlaceholder")}
            className="h-8 flex-1 font-mono text-xs"
            disabled={busy}
          />
          <Button type="submit" size="sm" disabled={busy || pluginRef.trim().length === 0}>
            {installing ? (
              <Loader2 className="size-3.5 animate-spin" aria-hidden />
            ) : (
              <Download className="size-3.5" aria-hidden />
            )}
            <span>{t("extensions.storeInstall")}</span>
          </Button>
        </form>

        <div>
          <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => void handleImportClaude()}>
            {importing ? (
              <Loader2 className="size-3.5 animate-spin" aria-hidden />
            ) : (
              <Import className="size-3.5" aria-hidden />
            )}
            <span>{t("extensions.storeAgyImport")}</span>
          </Button>
        </div>
      </CardContent>
    </Card>
  );
}
