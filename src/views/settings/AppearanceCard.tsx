import { useEffect, useState } from "react";
import { Palette } from "lucide-react";
import type { AppSettings } from "@/bindings/AppSettings";
import type { AppearanceSettings } from "@/bindings/AppearanceSettings";
import type { Theme } from "@/bindings/Theme";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { BackdropPicker, type BackdropChoice } from "@/components/theme/BackdropPicker";
import { ThemePicker } from "@/components/theme/ThemePicker";
import { t } from "@/i18n";
import { assetUrl, ipc, ipcErrorMessage } from "@/lib/ipc";
import { useSettings } from "@/stores/settings";
import { syncDesktopLook } from "@/stores/theme";
import { toast } from "@/stores/toast";
import { useSettingsPatch } from "./useSettingsPatch";

interface AppearanceCardProps {
  settings: AppSettings;
}

/** Theme and, for the glass, its backdrop: saved in the settings (the backend sets the window backdrop), then painted. */
export function AppearanceCard({ settings }: AppearanceCardProps) {
  const patch = useSettingsPatch();
  const look = settings.appearance;
  const [support, setSupport] = useState({ blur: false, clear: false });

  useEffect(() => {
    void ipc
      .windowBackdrop()
      .then((b) => setSupport({ blur: b.blur, clear: b.clear }))
      .catch(() => undefined);
  }, []);

  const choices: BackdropChoice[] = [
    ...(support.blur ? (["blur"] as const) : (["painted"] as const)),
    ...(support.clear ? (["clear"] as const) : []),
    "image",
  ];
  const fallback: BackdropChoice = support.blur ? "blur" : "painted";
  const current: BackdropChoice =
    look.useWallpaper && look.wallpaper !== null ? "image" : look.seeThrough && support.clear ? "clear" : fallback;

  const choose = (choice: BackdropChoice) => {
    if (choice === "image") void update({ useWallpaper: true });
    else void update({ useWallpaper: false, seeThrough: choice === "clear" });
  };

  const update = async (change: Partial<AppearanceSettings>) => {
    const ok = await patch((s) => ({ ...s, appearance: { ...s.appearance, ...change } }));
    const stored = useSettings.getState().settings?.appearance;
    if (ok && stored) await syncDesktopLook(stored);
  };

  const pickImage = async () => {
    try {
      const path = await ipc.pickWallpaper();
      if (path) await update({ wallpaper: path, useWallpaper: true });
    } catch (err: unknown) {
      toast({ tone: "danger", title: t("settings.wallpaperImportFailed"), description: ipcErrorMessage(err) });
    }
  };

  return (
    <Card size="sm" className="min-w-0">
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <Palette className="size-4 shrink-0 text-muted-foreground" aria-hidden />
          <span>{t("settings.theme")}</span>
        </CardTitle>
        <CardDescription className="text-xs">{t("settings.themeDescription")}</CardDescription>
      </CardHeader>
      <CardContent className="flex min-w-0 flex-col gap-4">
        <ThemePicker
          value={look.theme}
          onChange={(theme: Theme) => void (theme !== look.theme && update({ theme }))}
          className="max-w-md"
        />
        {look.theme === "glass" && (
          <div className="flex min-w-0 flex-col gap-3">
            <div className="flex flex-col gap-1">
              <span className="text-sm font-medium">{t("settings.backdrop")}</span>
              <span className="text-xs text-muted-foreground">
                {support.blur || support.clear
                  ? t("settings.backdropDescription")
                  : t("settings.backdropDescriptionPainted")}
              </span>
            </div>
            <BackdropPicker
              value={current}
              choices={choices}
              imageUrl={look.wallpaper ? assetUrl(look.wallpaper) : null}
              onChange={choose}
              onPickImage={() => void pickImage()}
            />
          </div>
        )}
      </CardContent>
    </Card>
  );
}
