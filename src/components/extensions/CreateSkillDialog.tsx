import { type FormEvent, useEffect, useState } from "react";
import { AlertCircle, Layers, Loader2 } from "lucide-react";
import { cn } from "cn";
import type { AgentKind } from "@/bindings/AgentKind";
import type { ExtensionScope } from "@/bindings/ExtensionScope";
import type { SkillTarget } from "@/bindings/SkillTarget";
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
import { Textarea } from "@/components/ui/textarea";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { t } from "@/i18n";
import { AGENTS } from "@/lib/agents";
import { ipc, ipcErrorMessage } from "@/lib/ipc";
import { toast } from "@/stores/toast";

interface CreateSkillDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  defaultAgent?: AgentKind | "all";
  mode: "global" | "project";
  projectId?: string | null;
  onCreated: () => void;
}

const TARGET_OPTIONS: ReadonlyArray<{ id: SkillTarget; agent?: AgentKind }> = [
  { id: "shared" },
  { id: "claude_code", agent: "claude_code" },
  { id: "antigravity", agent: "antigravity" },
  { id: "codex", agent: "codex" },
];

function previewDestination(target: SkillTarget, scope: ExtensionScope, slug: string): string {
  const safe = slug.trim() || "<nom>";
  if (scope === "project") {
    switch (target) {
      case "shared":
      case "antigravity":
        return `.agents/skills/${safe}/SKILL.md`;
      case "claude_code":
        return `.claude/skills/${safe}/SKILL.md`;
      case "codex":
        return `.codex/skills/${safe}/SKILL.md`;
    }
  }
  switch (target) {
    case "shared":
      return `~/.agents/skills/${safe}/SKILL.md`;
    case "claude_code":
      return `~/.claude/skills/${safe}/SKILL.md`;
    case "antigravity":
      return `~/.gemini/antigravity-cli/skills/${safe}/SKILL.md`;
    case "codex":
      return `~/.codex/skills/${safe}/SKILL.md`;
  }
}

export function CreateSkillDialog({
  open,
  onOpenChange,
  defaultAgent = "all",
  mode,
  projectId = null,
  onCreated,
}: CreateSkillDialogProps) {
  const [target, setTarget] = useState<SkillTarget>("shared");
  const [scope, setScope] = useState<ExtensionScope>("user");
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [body, setBody] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    const initialTarget: SkillTarget =
      defaultAgent === "claude_code" || defaultAgent === "antigravity" || defaultAgent === "codex"
        ? defaultAgent
        : "shared";
    setTarget(initialTarget);
    setScope(mode === "project" ? "project" : "user");
    setName("");
    setDescription("");
    setBody("");
    setError(null);
    setSubmitting(false);
  }, [open, defaultAgent, mode]);

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (submitting) return;
    setError(null);
    setSubmitting(true);

    try {
      const trimmedName = name.trim();
      await ipc.createSkill({
        target,
        scope,
        name: trimmedName,
        description: description.trim(),
        body,
        projectId: mode === "project" ? projectId : null,
      });
      toast({ tone: "ok", title: t("extensions.createSkillSuccess", { name: trimmedName }) });
      onOpenChange(false);
      onCreated();
    } catch (err: unknown) {
      setError(ipcErrorMessage(err));
    } finally {
      setSubmitting(false);
    }
  };

  const canSubmit = !submitting && name.trim().length > 0 && description.trim().length > 0;
  const destination = previewDestination(target, scope, name);

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="flex max-h-[88vh] flex-col gap-4 sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{t("extensions.createSkillTitle")}</DialogTitle>
          <DialogDescription>{t("extensions.createSkillDescription")}</DialogDescription>
        </DialogHeader>

        <form onSubmit={(e) => void handleSubmit(e)} className="flex min-h-0 flex-1 flex-col gap-4">
          <div className="flex min-h-0 flex-1 flex-col gap-3.5 overflow-y-auto pr-1">
            {error && (
              <Alert variant="destructive">
                <AlertCircle aria-hidden />
                <AlertDescription className="text-xs">{error}</AlertDescription>
              </Alert>
            )}

            {mode === "project" && (
              <div className="flex flex-col gap-1.5">
                <Label>{t("extensions.createSkillScope")}</Label>
                <ToggleGroup
                  type="single"
                  variant="outline"
                  size="sm"
                  value={scope}
                  onValueChange={(v) => {
                    if (v === "project" || v === "user") setScope(v);
                  }}
                  className="w-full justify-start"
                >
                  <ToggleGroupItem value="project" className="flex-1 text-xs">
                    {t("extensions.scopeProject")}
                  </ToggleGroupItem>
                  <ToggleGroupItem value="user" className="flex-1 text-xs">
                    {t("extensions.addMcpScopeUser")}
                  </ToggleGroupItem>
                </ToggleGroup>
              </div>
            )}

            <div className="flex flex-col gap-1.5">
              <Label>{t("extensions.createSkillTarget")}</Label>
              <div className="grid grid-cols-2 gap-1.5">
                {TARGET_OPTIONS.map((opt) => (
                  <button
                    key={opt.id}
                    type="button"
                    onClick={() => setTarget(opt.id)}
                    className={cn(
                      "flex h-9 cursor-pointer items-center gap-2 rounded-lg border px-2.5 text-xs transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/50",
                      target === opt.id
                        ? "border-foreground/25 bg-accent font-medium text-foreground"
                        : "border-border/70 bg-background/40 text-muted-foreground hover:bg-accent/50 hover:text-foreground",
                    )}
                  >
                    {opt.agent ? (
                      <AgentLogo agent={opt.agent} size={14} className="shrink-0" />
                    ) : (
                      <Layers className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
                    )}
                    <span className="truncate">
                      {opt.agent ? AGENTS[opt.agent].label : t("extensions.createSkillTargetShared")}
                    </span>
                  </button>
                ))}
              </div>
              <p className="truncate font-mono text-[11px] text-muted-foreground" title={destination}>
                {t("extensions.createSkillDestination")}: {destination}
              </p>
            </div>

            <div className="flex flex-col gap-1.5">
              <Label htmlFor="skill-name">{t("extensions.createSkillName")}</Label>
              <Input
                id="skill-name"
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder={t("extensions.createSkillNamePlaceholder")}
                className="font-mono text-xs"
                autoFocus
                required
              />
            </div>

            <div className="flex flex-col gap-1.5">
              <Label htmlFor="skill-desc">{t("extensions.createSkillDesc")}</Label>
              <Input
                id="skill-desc"
                value={description}
                onChange={(e) => setDescription(e.target.value)}
                placeholder={t("extensions.createSkillDescPlaceholder")}
                className="text-xs"
                required
              />
            </div>

            <div className="flex flex-col gap-1.5">
              <Label htmlFor="skill-body">{t("extensions.createSkillBody")}</Label>
              <Textarea
                id="skill-body"
                value={body}
                onChange={(e) => setBody(e.target.value)}
                placeholder={t("extensions.createSkillBodyPlaceholder")}
                rows={7}
                className="font-mono text-xs"
              />
            </div>
          </div>

          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => onOpenChange(false)} disabled={submitting}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={!canSubmit}>
              {submitting && <Loader2 className="size-3.5 animate-spin" aria-hidden />}
              <span>{submitting ? t("extensions.createSkillCreating") : t("extensions.createSkillSubmit")}</span>
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
