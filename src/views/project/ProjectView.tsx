import { useCallback, useEffect, useMemo, useState } from "react";
import { AlertCircle } from "lucide-react";
import { cn } from "cn";
import { Alert, AlertAction, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { ExtensionsBrowser } from "@/components/extensions/ExtensionsBrowser";
import { isProjectScope } from "@/components/extensions/extensionMeta";
import { Button } from "@/components/ui/button";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { t } from "@/i18n";
import { deviceOfProject } from "@/lib/deviceRouting";
import { extensionsCacheKey, useExtensions } from "@/stores/extensions";
import { useNav } from "@/stores/nav";
import { type ProjectTab, useUi } from "@/stores/ui";
import { ContextEditor } from "./ContextEditor";
import { GitCard } from "./GitCard";
import { ProjectChats } from "./ProjectChats";
import { ProjectHeader } from "./ProjectHeader";
import { RecentFilesCard } from "./RecentFilesCard";
import { useProjectData } from "./useProjectData";

interface ProjectViewProps {
  projectId: string;
  tab?: ProjectTab;
}

export function ProjectView({ projectId, tab }: ProjectViewProps) {
  const {
    file,
    overview,
    loadingFile,
    loadingOverview,
    refreshing,
    errorFile,
    errorOverview,
    reloadFile,
    reloadOverview,
  } = useProjectData(projectId);

  const projects = useNav((s) => s.projects);
  const chats = useNav((s) => s.chats);
  const navLoaded = useNav((s) => s.loaded);

  const project = useMemo(
    () => projects.find((item) => item.id === projectId),
    [projects, projectId],
  );

  const localChatCount = useMemo(
    () => chats.filter((chat) => chat.projectId === projectId).length,
    [chats, projectId],
  );

  const [activeTab, setActiveTab] = useState<ProjectTab>(tab ?? "context");
  const projectDevice = deviceOfProject(projectId);
  const extCacheKey = extensionsCacheKey({ projectId, device: projectDevice });
  const extSnapshot = useExtensions((s) => s.entries[extCacheKey]?.snapshot ?? null);

  useEffect(() => {
    setActiveTab(tab ?? "context");
  }, [projectId, tab]);

  useEffect(() => {
    void useExtensions.getState().load({ projectId, device: projectDevice });
  }, [projectId, projectDevice]);

  const projectExtensionCount = useMemo(() => {
    if (!extSnapshot) return 0;
    const mcpCount = extSnapshot.mcps.filter((m) => isProjectScope(m.scope)).length;
    const skillCount = extSnapshot.skills.filter((s) => isProjectScope(s.scope)).length;
    return mcpCount + skillCount;
  }, [extSnapshot]);

  const handleRefresh = useCallback(() => {
    reloadOverview();
    void useNav.getState().load();
    void useExtensions.getState().load({ projectId, device: projectDevice }, true);
  }, [reloadOverview, projectId, projectDevice]);

  const handleTabChange = (value: string) => {
    if (value === "context" || value === "chats" || value === "extensions") {
      setActiveTab(value);
    }
  };

  const notFound = navLoaded && !project && !loadingFile && errorFile !== null;

  if (notFound) {
    return (
      <div className="flex min-w-0 flex-col gap-4 p-4 md:gap-6 md:p-6">
        <Alert
          variant="destructive"
          className="animate-in fade-in-0 slide-in-from-bottom-1 duration-200 has-data-[slot=alert-action]:pr-40"
        >
          <AlertCircle aria-hidden />
          <AlertTitle>{t("project.notFound")}</AlertTitle>
          <AlertDescription>{errorFile}</AlertDescription>
          <AlertAction>
            <Button size="xs" variant="outline" onClick={() => useUi.getState().focusThread(null)}>
              {t("project.backHome")}
            </Button>
          </AlertAction>
        </Alert>
      </div>
    );
  }

  const chatCount = project?.threadCount ?? localChatCount;

  // The Context tab never scrolls as a page: it takes the height left, its editor, preview and cards scroll inside.
  const fitsWindow = activeTab === "context";

  return (
    <div
      className={cn(
        "flex min-w-0 flex-col gap-4 p-4 md:gap-6 md:p-6 [@media(max-height:800px)]:gap-3 [@media(max-height:800px)]:p-4",
        fitsWindow && "min-h-0",
      )}
    >
      <ProjectHeader
        projectId={projectId}
        project={project}
        fallbackName={file?.projectName}
        overview={overview}
        loadingIdentity={!project && (!navLoaded || loadingFile)}
        loadingOverview={loadingOverview}
        refreshing={refreshing}
        onRefresh={handleRefresh}
      />

      <Tabs value={activeTab} onValueChange={handleTabChange} className="min-h-0 flex-1">
        <TabsList>
          <TabsTrigger value="context">{t("project.ctxButton")}</TabsTrigger>
          <TabsTrigger value="chats">
            <span>{t("shell.chats")}</span>
            <span className="rounded-full bg-muted px-1.5 font-mono text-[10px] tabular-nums text-muted-foreground">
              {chatCount}
            </span>
          </TabsTrigger>
          <TabsTrigger value="extensions">
            <span>{t("extensions.tabLabel")}</span>
            {projectExtensionCount > 0 && (
              <span className="rounded-full bg-muted px-1.5 font-mono text-[10px] tabular-nums text-muted-foreground">
                {projectExtensionCount}
              </span>
            )}
          </TabsTrigger>
        </TabsList>

        {/* Kept mounted: an unsaved draft must survive a detour through the Chats tab. */}
        <TabsContent value="context" forceMount className="@container/context mt-2 [@media(max-height:800px)]:mt-0 min-h-0 data-[state=inactive]:hidden">
          {/* Too narrow for two columns (sidebar + live dock open): the two cards side by side under the editor, or
              no cards when the window is low too (the header still shows the branch and the change count). */}
          <div className="grid h-full grid-rows-[minmax(0,1fr)_minmax(0,36%)] gap-4 [@media(max-height:800px)]:gap-3 @max-[560px]/context:[@media(max-height:700px)]:grid-rows-1 @[560px]/context:grid-cols-[minmax(0,1fr)_240px] @[560px]/context:grid-rows-1 @[760px]/context:grid-cols-[minmax(0,1fr)_300px] @[1000px]/context:grid-cols-[minmax(0,1fr)_340px]">
            <ContextEditor
              projectId={projectId}
              file={file}
              loading={loadingFile}
              error={errorFile}
              onRetry={reloadFile}
              preview={overview?.preview}
              previewLoading={loadingOverview}
              onSaved={reloadOverview}
            />
            {/* Rows: equal shares of the height, what a short card doesn't use goes to the other one. */}
            <div className="grid min-h-0 min-w-0 grid-cols-2 grid-rows-1 gap-4 [@media(max-height:800px)]:gap-3 @max-[560px]/context:[@media(max-height:700px)]:hidden @[560px]/context:grid-cols-1 @[560px]/context:grid-rows-[repeat(2,minmax(0,max-content))]">
              <GitCard git={overview?.git ?? null} loading={loadingOverview} error={errorOverview} />
              <RecentFilesCard
                files={overview?.recentFiles ?? []}
                loading={loadingOverview}
                error={errorOverview}
              />
            </div>
          </div>
        </TabsContent>

        <TabsContent value="chats" className="mt-2">
          <ProjectChats projectId={projectId} />
        </TabsContent>

        <TabsContent value="extensions" className="mt-2">
          <ExtensionsBrowser mode="project" projectId={projectId} device={projectDevice} />
        </TabsContent>
      </Tabs>
    </div>
  );
}
