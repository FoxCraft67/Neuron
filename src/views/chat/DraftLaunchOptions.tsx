import { AlertTriangle, ArrowRightLeft, FolderOpen } from "lucide-react";
import { DevicePicker } from "@/components/chat/DevicePicker";
import { LaunchTile } from "@/components/chat/LaunchTile";
import { Button } from "@/components/ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { t } from "@/i18n";

function folderName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

interface DraftLaunchOptionsProps {
  /** Chat of a project: its folder and its device are the project's. */
  inProject: boolean;
  aiDevice: string | null;
  workspaceDevice: string | null;
  deviceNameOf: (id: string | null) => string;
  split: boolean;
  canSplit: boolean;
  onToggleSplit: () => void;
  onAiDevice: (device: string | null) => void;
  onWorkspaceDevice: (device: string | null) => void;
  cwd: string;
  onBrowse: () => void;
  /** Why the AI and the files can't be on these two devices, or null. */
  crossError: string | null;
}

/** What is only chosen when a chat is created: where the AI runs, where the files are, the working folder. */
export function DraftLaunchOptions({
  inProject,
  aiDevice,
  workspaceDevice,
  deviceNameOf,
  split,
  canSplit,
  onToggleSplit,
  onAiDevice,
  onWorkspaceDevice,
  cwd,
  onBrowse,
  crossError,
}: DraftLaunchOptionsProps) {
  // A project on the only computer: nothing to choose.
  if (inProject && !canSplit && !split) return null;
  const crossDevice = aiDevice !== workspaceDevice;

  return (
    <div className="flex w-full max-w-2xl flex-col items-center gap-2 animate-in fade-in-0 slide-in-from-top-1 duration-200">
      {(!inProject || split) && (
        <div className="flex w-full flex-wrap gap-2">
          {split && <DevicePicker variant="tile" labelMode="ai" value={aiDevice} onChange={onAiDevice} />}
          {!inProject && (
            <>
              <DevicePicker
                variant="tile"
                labelMode={split ? "workspace" : "run"}
                value={workspaceDevice}
                onChange={onWorkspaceDevice}
              />
              <Tooltip>
                <TooltipTrigger asChild>
                  {/* Folder of a paired computer: its default one, shown but not chosen from here. */}
                  <LaunchTile
                    icon={FolderOpen}
                    label={t("chat.workFolderLabel")}
                    value={cwd ? folderName(cwd) : t("chat.folderButton")}
                    aria-disabled={workspaceDevice !== null}
                    onClick={workspaceDevice === null ? onBrowse : undefined}
                  />
                </TooltipTrigger>
                <TooltipContent className="max-w-md flex-col items-start gap-0.5 break-all">
                  <span>
                    {workspaceDevice
                      ? t("chat.remoteDefaultFolder", { device: deviceNameOf(workspaceDevice) })
                      : t("chat.pickWorkDir")}
                  </span>
                  {cwd && <span className="font-mono opacity-70">{cwd}</span>}
                </TooltipContent>
              </Tooltip>
            </>
          )}
        </div>
      )}

      {canSplit && (
        <Button type="button" variant="outline" size="lg" onClick={onToggleSplit}>
          <ArrowRightLeft aria-hidden />
          <span>{t(split ? "chat.mergeAiFiles" : "chat.splitAiFiles")}</span>
        </Button>
      )}

      {crossDevice &&
        (crossError ? (
          <p className="flex items-center gap-2 text-xs text-warn">
            <AlertTriangle className="size-3.5 shrink-0" aria-hidden />
            <span>{crossError}</span>
          </p>
        ) : (
          <p className="text-xs text-muted-foreground">
            {t("chat.crossDeviceSummary", { ai: deviceNameOf(aiDevice), workspace: deviceNameOf(workspaceDevice) })}
          </p>
        ))}
    </div>
  );
}
