import { Palette } from "lucide-react";
import type { AppSettings } from "@/bindings/AppSettings";
import type { Theme } from "@/bindings/Theme";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { ThemePicker } from "@/components/theme/ThemePicker";
import { t } from "@/i18n";
import { syncDesktopTheme, useTheme } from "@/stores/theme";
import { useSettingsPatch } from "./useSettingsPatch";

interface AppearanceCardProps {
  settings: AppSettings;
}

/** Theme of the interface: saved in the settings (the backend sets the window backdrop), then painted. */
export function AppearanceCard({ settings }: AppearanceCardProps) {
  const patch = useSettingsPatch();
  const current = settings.appearance.theme;
  const nativeBackdrop = useTheme((s) => s.nativeBackdrop);

  const handleChange = async (next: Theme) => {
    if (next === current) return;
    const ok = await patch((s) => ({ ...s, appearance: { ...s.appearance, theme: next } }));
    if (ok) await syncDesktopTheme(next);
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
      <CardContent className="flex min-w-0 flex-col gap-3">
        <ThemePicker value={current} onChange={(next) => void handleChange(next)} className="max-w-md" />
        {current === "glass" && (
          <p className="text-xs text-muted-foreground">
            {nativeBackdrop ? t("settings.themeGlassNative") : t("settings.themeGlassPainted")}
          </p>
        )}
      </CardContent>
    </Card>
  );
}
