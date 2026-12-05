import { type FormEvent, useEffect, useState } from "react";
import { AlertCircle, Eye, EyeOff, Globe, Loader2, Plus, Terminal, Trash2 } from "lucide-react";
import { cn } from "cn";
import type { AgentKind } from "@/bindings/AgentKind";
import type { ExtensionScope } from "@/bindings/ExtensionScope";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { AgentLogo } from "@/components/ui/AgentLogo";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { t } from "@/i18n";
import { AGENTS } from "@/lib/agents";
import { ipc, ipcErrorMessage } from "@/lib/ipc";
import { toast } from "@/stores/toast";
import { EXTENSION_AGENTS } from "./extensionMeta";

interface PairRow {
  id: number;
  key: string;
  value: string;
  revealed: boolean;
}

interface AddMcpDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  defaultAgent?: AgentKind | "all";
  mode: "global" | "project";
  projectId?: string | null;
  onAdded: () => void;
}

/** Split a command-line arguments string while honoring single and double quotes. */
function splitShellArgs(input: string): string[] {
  const out: string[] = [];
  let cur = "";
  let quote: '"' | "'" | null = null;
  for (let i = 0; i < input.length; i += 1) {
    const ch = input[i]!;
    if (quote !== null) {
      if (ch === quote) {
        quote = null;
      } else if (ch === "\\" && quote === '"' && i + 1 < input.length && input[i + 1] === '"') {
        cur += '"';
        i += 1;
      } else {
        cur += ch;
      }
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (/\s/.test(ch)) {
      if (cur.length > 0) {
        out.push(cur);
        cur = "";
      }
    } else {
      cur += ch;
    }
  }
  if (cur.length > 0) out.push(cur);
  return out;
}

export function AddMcpDialog({
  open,
  onOpenChange,
  defaultAgent = "all",
  mode,
  projectId = null,
  onAdded,
}: AddMcpDialogProps) {
  const [agent, setAgent] = useState<AgentKind>("claude_code");
  const [scope, setScope] = useState<ExtensionScope>("user");
  const [name, setName] = useState("");
  const [transport, setTransport] = useState<"stdio" | "http" | "sse">("stdio");
  const [command, setCommand] = useState("");
  const [argsText, setArgsText] = useState("");
  const [url, setUrl] = useState("");
  const [bearerEnv, setBearerEnv] = useState("");
  const [envPairs, setEnvPairs] = useState<PairRow[]>([]);
  const [headerPairs, setHeaderPairs] = useState<PairRow[]>([]);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    const initialAgent: AgentKind =
      defaultAgent !== "all" && defaultAgent !== "generic" ? defaultAgent : "claude_code";
    setAgent(initialAgent);
    setScope(mode === "project" && initialAgent === "claude_code" ? "project" : "user");
    setName("");
    setTransport("stdio");
    setCommand("");
    setArgsText("");
    setUrl("");
    setBearerEnv("");
    setEnvPairs([]);
    setHeaderPairs([]);
    setError(null);
    setSubmitting(false);
  }, [open, defaultAgent, mode]);

  const handleAgentChange = (next: AgentKind) => {
    setAgent(next);
    if (next !== "claude_code") {
      setScope("user");
      if (transport === "sse") setTransport("http");
    } else if (mode === "project") {
      setScope("project");
    }
    setError(null);
  };

  const addPair = (kind: "env" | "header") => {
    const row: PairRow = { id: Date.now() + Math.random(), key: "", value: "", revealed: false };
    if (kind === "env") setEnvPairs((prev) => [...prev, row]);
    else setHeaderPairs((prev) => [...prev, row]);
  };

  const updatePair = (kind: "env" | "header", id: number, patch: Partial<PairRow>) => {
    const updater = (prev: PairRow[]) => prev.map((r) => (r.id === id ? { ...r, ...patch } : r));
    if (kind === "env") setEnvPairs(updater);
    else setHeaderPairs(updater);
  };

  const removePair = (kind: "env" | "header", id: number) => {
    const filter = (prev: PairRow[]) => prev.filter((r) => r.id !== id);
    if (kind === "env") setEnvPairs(filter);
    else setHeaderPairs(filter);
  };

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (submitting) return;
    setError(null);
    setSubmitting(true);

    try {
      const trimmedName = name.trim();
      await ipc.addMcpServer({
        agent,
        name: trimmedName,
        scope,
        transportKind: transport,
        command: transport === "stdio" ? command.trim() : null,
        args: transport === "stdio" ? splitShellArgs(argsText) : [],
        url: transport === "stdio" ? null : url.trim(),
        env:
          transport === "stdio"
            ? envPairs.filter((p) => p.key.trim().length > 0).map((p) => ({ key: p.key.trim(), value: p.value }))
            : [],
        headers:
          transport !== "stdio" && agent !== "codex"
            ? headerPairs
                .filter((p) => p.key.trim().length > 0)
                .map((p) => ({ key: p.key.trim(), value: p.value }))
            : [],
        bearerTokenEnvVar: transport === "http" && agent === "codex" && bearerEnv.trim() ? bearerEnv.trim() : null,
        projectId: mode === "project" ? projectId : null,
      });
      toast({ tone: "ok", title: t("extensions.addMcpSuccess", { name: trimmedName }) });
      onOpenChange(false);
      onAdded();
    } catch (err: unknown) {
      setError(ipcErrorMessage(err));
    } finally {
      setSubmitting(false);
    }
  };

  const canSubmit =
    !submitting &&
    name.trim().length > 0 &&
    (transport === "stdio" ? command.trim().length > 0 : url.trim().length > 0);

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="flex max-h-[88vh] flex-col gap-4 sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{t("extensions.addMcpTitle")}</DialogTitle>
          <DialogDescription>{t("extensions.addMcpDescription")}</DialogDescription>
        </DialogHeader>

        <form onSubmit={(e) => void handleSubmit(e)} className="flex min-h-0 flex-1 flex-col gap-4">
          <div className="flex min-h-0 flex-1 flex-col gap-3.5 overflow-y-auto pr-1">
            {error && (
              <Alert variant="destructive">
                <AlertCircle aria-hidden />
                <AlertDescription className="text-xs">{error}</AlertDescription>
              </Alert>
            )}

            {/* Agent picker */}
            <div className="flex flex-col gap-1.5">
              <Label>{t("extensions.addMcpAgent")}</Label>
              <div className="grid grid-cols-3 gap-1.5">
                {EXTENSION_AGENTS.map((a) => (
                  <button
                    key={a}
                    type="button"
                    onClick={() => handleAgentChange(a)}
                    className={cn(
                      "flex h-9 cursor-pointer items-center justify-center gap-1.5 rounded-lg border px-2 text-xs transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/50",
                      agent === a
                        ? "border-foreground/25 bg-accent font-medium text-foreground"
                        : "border-border/70 bg-background/40 text-muted-foreground hover:bg-accent/50 hover:text-foreground",
                    )}
                  >
                    <AgentLogo agent={a} size={14} />
                    <span className="truncate">{AGENTS[a].short}</span>
                  </button>
                ))}
              </div>
            </div>

            {/* Scope (Claude Code supports project/local/user in project view) */}
            {mode === "project" && (
              <div className="flex flex-col gap-1.5">
                <Label>{t("extensions.addMcpScope")}</Label>
                {agent === "claude_code" ? (
                  <ToggleGroup
                    type="single"
                    variant="outline"
                    size="sm"
                    value={scope}
                    onValueChange={(v) => {
                      if (v === "project" || v === "local" || v === "user") setScope(v);
                    }}
                    className="w-full justify-start"
                  >
                    <ToggleGroupItem value="project" className="flex-1 text-xs">
                      {t("extensions.addMcpScopeProject")}
                    </ToggleGroupItem>
                    <ToggleGroupItem value="local" className="flex-1 text-xs">
                      {t("extensions.addMcpScopeLocal")}
                    </ToggleGroupItem>
                    <ToggleGroupItem value="user" className="flex-1 text-xs">
                      {t("extensions.addMcpScopeUser")}
                    </ToggleGroupItem>
                  </ToggleGroup>
                ) : (
                  <p className="rounded-md border border-dashed px-2.5 py-1.5 text-xs text-muted-foreground">
                    {t("extensions.addMcpScopeGlobalOnly", { agent: AGENTS[agent].label })}
                  </p>
                )}
              </div>
            )}

            {/* Server name */}
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="mcp-name">{t("extensions.addMcpName")}</Label>
              <Input
                id="mcp-name"
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder={t("extensions.addMcpNamePlaceholder")}
                className="font-mono text-xs"
                autoFocus
                required
              />
            </div>

            {/* Transport */}
            <div className="flex flex-col gap-1.5">
              <Label>{t("extensions.addMcpTransport")}</Label>
              <ToggleGroup
                type="single"
                variant="outline"
                size="sm"
                value={transport}
                onValueChange={(v) => {
                  if (v === "stdio" || v === "http" || v === "sse") setTransport(v);
                }}
                className="w-full justify-start"
              >
                <ToggleGroupItem value="stdio" className="flex-1 gap-1.5 text-xs">
                  <Terminal className="size-3.5" aria-hidden />
                  <span>{t("extensions.addMcpTransportStdio")}</span>
                </ToggleGroupItem>
                <ToggleGroupItem value="http" className="flex-1 gap-1.5 text-xs">
                  <Globe className="size-3.5" aria-hidden />
                  <span>{t("extensions.addMcpTransportHttp")}</span>
                </ToggleGroupItem>
                {agent === "claude_code" && (
                  <ToggleGroupItem value="sse" className="gap-1.5 px-3 text-xs">
                    <span>{t("extensions.addMcpTransportSse")}</span>
                  </ToggleGroupItem>
                )}
              </ToggleGroup>
            </div>

            {/* Stdio fields */}
            {transport === "stdio" ? (
              <>
                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="mcp-cmd">{t("extensions.addMcpCommand")}</Label>
                  <Input
                    id="mcp-cmd"
                    value={command}
                    onChange={(e) => setCommand(e.target.value)}
                    placeholder={t("extensions.addMcpCommandPlaceholder")}
                    className="font-mono text-xs"
                    required
                  />
                </div>

                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="mcp-args">{t("extensions.addMcpArgs")}</Label>
                  <Input
                    id="mcp-args"
                    value={argsText}
                    onChange={(e) => setArgsText(e.target.value)}
                    placeholder={t("extensions.addMcpArgsPlaceholder")}
                    className="font-mono text-xs"
                  />
                  <p className="text-[11px] text-muted-foreground">{t("extensions.addMcpArgsHint")}</p>
                </div>

                <KeyValueList
                  title={t("extensions.addMcpEnvTitle")}
                  pairs={envPairs}
                  keyPlaceholder={t("extensions.addMcpKeyPlaceholder")}
                  valuePlaceholder={t("extensions.addMcpValuePlaceholder")}
                  onAdd={() => addPair("env")}
                  onUpdate={(id, patch) => updatePair("env", id, patch)}
                  onRemove={(id) => removePair("env", id)}
                />
              </>
            ) : (
              <>
                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="mcp-url">{t("extensions.addMcpUrl")}</Label>
                  <Input
                    id="mcp-url"
                    type="url"
                    value={url}
                    onChange={(e) => setUrl(e.target.value)}
                    placeholder={t("extensions.addMcpUrlPlaceholder")}
                    className="font-mono text-xs"
                    required
                  />
                </div>

                {agent === "codex" ? (
                  <div className="flex flex-col gap-1.5">
                    <Label htmlFor="mcp-bearer-env">{t("extensions.addMcpBearerEnv")}</Label>
                    <Input
                      id="mcp-bearer-env"
                      value={bearerEnv}
                      onChange={(e) => setBearerEnv(e.target.value)}
                      placeholder={t("extensions.addMcpBearerEnvPlaceholder")}
                      className="font-mono text-xs"
                    />
                  </div>
                ) : (
                  <KeyValueList
                    title={t("extensions.addMcpHeadersTitle")}
                    pairs={headerPairs}
                    keyPlaceholder={t("extensions.addMcpHeaderKeyPlaceholder")}
                    valuePlaceholder={t("extensions.addMcpHeaderValuePlaceholder")}
                    onAdd={() => addPair("header")}
                    onUpdate={(id, patch) => updatePair("header", id, patch)}
                    onRemove={(id) => removePair("header", id)}
                  />
                )}
              </>
            )}
          </div>

          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => onOpenChange(false)} disabled={submitting}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={!canSubmit}>
              {submitting && <Loader2 className="size-3.5 animate-spin" aria-hidden />}
              <span>{submitting ? t("extensions.addMcpAdding") : t("extensions.addMcpSubmit")}</span>
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

function KeyValueList({
  title,
  pairs,
  keyPlaceholder,
  valuePlaceholder,
  onAdd,
  onUpdate,
  onRemove,
}: {
  title: string;
  pairs: PairRow[];
  keyPlaceholder: string;
  valuePlaceholder: string;
  onAdd: () => void;
  onUpdate: (id: number, patch: Partial<PairRow>) => void;
  onRemove: (id: number) => void;
}) {
  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex items-center justify-between gap-2">
        <Label>{title}</Label>
        <Button type="button" variant="ghost" size="xs" onClick={onAdd} className="h-6 gap-1 px-2 text-xs">
          <Plus className="size-3" aria-hidden />
          <span>{t("extensions.addMcpAddPair")}</span>
        </Button>
      </div>
      {pairs.length > 0 && (
        <div className="flex flex-col gap-1.5">
          {pairs.map((row) => (
            <div key={row.id} className="flex items-center gap-1.5">
              <Input
                value={row.key}
                onChange={(e) => onUpdate(row.id, { key: e.target.value })}
                placeholder={keyPlaceholder}
                className="h-8 w-2/5 font-mono text-xs"
              />
              <div className="relative flex-1">
                <Input
                  type={row.revealed ? "text" : "password"}
                  value={row.value}
                  onChange={(e) => onUpdate(row.id, { value: e.target.value })}
                  placeholder={valuePlaceholder}
                  className="h-8 pr-8 font-mono text-xs"
                />
                <button
                  type="button"
                  onClick={() => onUpdate(row.id, { revealed: !row.revealed })}
                  aria-label={row.revealed ? t("extensions.addMcpHideSecret") : t("extensions.addMcpShowSecret")}
                  className="absolute top-1/2 right-2 -translate-y-1/2 text-muted-foreground hover:text-foreground"
                >
                  {row.revealed ? <EyeOff className="size-3.5" aria-hidden /> : <Eye className="size-3.5" aria-hidden />}
                </button>
              </div>
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                className="size-8 shrink-0 text-muted-foreground hover:text-destructive"
                onClick={() => onRemove(row.id)}
                aria-label={t("common.delete")}
              >
                <Trash2 className="size-3.5" aria-hidden />
              </Button>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
