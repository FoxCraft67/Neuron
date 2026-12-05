import { useEffect, useState } from "react";
import { AlertCircle, Code2, Eye, FileText, FolderOpen, TriangleAlert } from "lucide-react";
import type { SkillDocument } from "@/bindings/SkillDocument";
import type { SkillEntry } from "@/bindings/SkillEntry";
import { Markdown } from "@/components/markdown/Markdown";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { AgentBadge } from "@/components/ui/AgentBadge";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Skeleton } from "@/components/ui/skeleton";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { t } from "@/i18n";
import { ipc, ipcErrorMessage } from "@/lib/ipc";
import { toast } from "@/stores/toast";
import { scopeLabel } from "./extensionMeta";

interface SkillPreviewDialogProps {
  skill: SkillEntry | null;
  onOpenChange: (open: boolean) => void;
  projectId?: string | null;
  threadId?: string | null;
  device?: string | null;
}

export function SkillPreviewDialog({
  skill,
  onOpenChange,
  projectId = null,
  threadId = null,
  device = null,
}: SkillPreviewDialogProps) {
  const [doc, setDoc] = useState<SkillDocument | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [mode, setMode] = useState<"rendered" | "raw">("rendered");

  const filePath = skill?.filePath ?? null;

  useEffect(() => {
    if (!filePath) {
      setDoc(null);
      setError(null);
      setLoading(false);
      return;
    }
    let cancelled = false;
    setLoading(true);
    setError(null);
    setMode("rendered");

    ipc
      .readSkillFile(filePath, { projectId, threadId, device })
      .then((loaded) => {
        if (!cancelled) {
          setDoc(loaded);
          setLoading(false);
        }
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          setDoc(null);
          setError(ipcErrorMessage(err));
          setLoading(false);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [filePath, projectId, threadId, device]);

  const openPath = async (target: string) => {
    try {
      await ipc.openExtensionPath(target, projectId, threadId);
    } catch (err: unknown) {
      toast({
        tone: "danger",
        title: t("extensions.openFailed"),
        description: ipcErrorMessage(err),
      });
    }
  };

  const canOpenLocal = !device && skill !== null;

  return (
    <Dialog open={skill !== null} onOpenChange={onOpenChange}>
      <DialogContent className="flex max-h-[85vh] flex-col gap-3 sm:max-w-2xl">
        {skill && (
          <>
            <DialogHeader className="min-w-0 pr-8">
              <div className="flex min-w-0 flex-wrap items-center gap-2">
                <DialogTitle className="truncate font-mono text-base">{skill.name}</DialogTitle>
                <Badge variant="outline" className="text-[11px]">
                  {scopeLabel(skill.scope)}
                </Badge>
                <AgentBadge agent={skill.agent} variant="short" className="text-xs" />
              </div>
              <DialogDescription className="flex flex-col gap-1 text-xs">
                {skill.description && <span className="text-muted-foreground">{skill.description}</span>}
                <code className="truncate font-mono text-[11px] text-muted-foreground/80" title={skill.filePath}>
                  {skill.filePath}
                </code>
              </DialogDescription>
            </DialogHeader>

            <div className="flex flex-wrap items-center justify-between gap-2 border-y py-2">
              <div className="flex min-w-0 flex-wrap items-center gap-1.5">
                {skill.extraDirs.length > 0 && (
                  <>
                    <span className="text-[11px] text-muted-foreground">{t("extensions.previewExtras")}:</span>
                    {skill.extraDirs.map((sub) => (
                      <Badge key={sub} variant="secondary" className="font-mono text-[10px]">
                        {sub}/
                      </Badge>
                    ))}
                  </>
                )}
              </div>
              <ToggleGroup
                type="single"
                size="sm"
                variant="outline"
                value={mode}
                onValueChange={(v) => {
                  if (v === "rendered" || v === "raw") setMode(v);
                }}
              >
                <ToggleGroupItem value="rendered" className="h-7 gap-1 px-2 text-xs">
                  <Eye className="size-3.5" aria-hidden />
                  <span>{t("extensions.previewRendered")}</span>
                </ToggleGroupItem>
                <ToggleGroupItem value="raw" className="h-7 gap-1 px-2 text-xs">
                  <Code2 className="size-3.5" aria-hidden />
                  <span>{t("extensions.previewRaw")}</span>
                </ToggleGroupItem>
              </ToggleGroup>
            </div>

            {doc?.truncated && (
              <Alert>
                <TriangleAlert aria-hidden />
                <AlertDescription>{t("extensions.previewTruncated")}</AlertDescription>
              </Alert>
            )}

            <div className="min-h-0 flex-1 overflow-y-auto rounded-lg border bg-background/50 p-4">
              {loading ? (
                <div className="flex flex-col gap-2" aria-label={t("extensions.previewLoading")}>
                  <Skeleton className="h-5 w-1/3" />
                  <Skeleton className="h-4 w-full" />
                  <Skeleton className="h-4 w-5/6" />
                  <Skeleton className="h-4 w-2/3" />
                </div>
              ) : error !== null ? (
                <Alert variant="destructive">
                  <AlertCircle aria-hidden />
                  <AlertTitle>{t("extensions.previewFailed")}</AlertTitle>
                  <AlertDescription>{error}</AlertDescription>
                </Alert>
              ) : doc ? (
                mode === "rendered" ? (
                  doc.body.trim().length > 0 ? (
                    <Markdown size="sm">{doc.body}</Markdown>
                  ) : (
                    <p className="text-xs text-muted-foreground">{t("extensions.previewEmpty")}</p>
                  )
                ) : (
                  <pre className="whitespace-pre-wrap break-words font-mono text-xs leading-relaxed text-foreground">
                    {doc.raw}
                  </pre>
                )
              ) : null}
            </div>

            <DialogFooter showCloseButton>
              {canOpenLocal && (
                <div className="flex flex-wrap items-center gap-2 sm:mr-auto">
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={() => void openPath(skill.filePath)}
                  >
                    <FileText className="size-3.5" aria-hidden />
                    <span>{t("extensions.openConfig")}</span>
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    onClick={() => void openPath(skill.dirPath)}
                  >
                    <FolderOpen className="size-3.5" aria-hidden />
                    <span>{t("extensions.openFolder")}</span>
                  </Button>
                </div>
              )}
            </DialogFooter>
          </>
        )}
      </DialogContent>
    </Dialog>
  );
}
