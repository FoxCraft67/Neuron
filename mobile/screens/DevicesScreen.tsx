import { useEffect, useState } from "react";
import { Loader2, QrCode, Trash2 } from "lucide-react";
import type { NearbyDevice } from "@/bindings/NearbyDevice";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t } from "@/i18n";
import { ipcErrorMessage, remote } from "@/lib/ipc";
import { IS_ANDROID } from "@/lib/platform";
import { useDevices } from "@/stores/devices";
import { toast } from "@/stores/toast";

const EMPTY: never[] = [];

/** QR code of the computer's pairing window (Settings → Devices, or `neuron remote pair`). Phone only.
 *  `"denied"` when the camera permission is refused (the plugin doesn't ask for it by itself). */
async function scanInvite(): Promise<string | null | "denied"> {
  const scanner = await import("@tauri-apps/plugin-barcode-scanner");
  let permission = await scanner.checkPermissions();
  if (permission !== "granted") permission = await scanner.requestPermissions();
  if (permission !== "granted") return "denied";
  const result = await scanner.scan({ formats: [scanner.Format.QRCode], windowed: false });
  return result.content || null;
}

function openAppSettings() {
  void import("@tauri-apps/plugin-barcode-scanner")
    .then((scanner) => scanner.openAppSettings())
    .catch(() => undefined);
}

/** Paired computers, and pairing a new one: QR code, pasted invitation, or a computer of this network + its code. */
export function DevicesScreen() {
  const hosts = useDevices((s) => s.devices?.hosts ?? EMPTY);
  const [invite, setInvite] = useState("");
  const [busy, setBusy] = useState(false);
  const [nearby, setNearby] = useState<NearbyDevice[] | null>(null);
  const [codes, setCodes] = useState<Record<string, string>>({});

  useEffect(() => {
    let alive = true;
    const refresh = () =>
      void remote
        .nearby()
        .then((list) => {
          if (alive) setNearby(list);
        })
        .catch(() => undefined);
    refresh();
    const timer = window.setInterval(refresh, 4000);
    return () => {
      alive = false;
      window.clearInterval(timer);
      void remote.stopScanning().catch(() => undefined);
    };
  }, []);

  const pair = async (run: () => Promise<string>) => {
    setBusy(true);
    try {
      const name = await run();
      toast({ tone: "ok", title: t("mobile.paired", { name }) });
      setInvite("");
      await useDevices.getState().load();
    } catch (err) {
      toast({ tone: "danger", title: t("mobile.pairFailed"), description: ipcErrorMessage(err) });
    } finally {
      setBusy(false);
    }
  };

  const onScan = async () => {
    if (!IS_ANDROID) {
      toast({ tone: "info", title: t("mobile.scanUnavailable") });
      return;
    }
    let content: string | null | "denied";
    try {
      content = await scanInvite();
    } catch (err) {
      toast({ tone: "danger", title: t("mobile.scanFailed"), description: ipcErrorMessage(err) });
      return;
    }
    if (content === "denied") {
      toast({
        tone: "warn",
        title: t("mobile.cameraDenied"),
        description: t("mobile.cameraDeniedHint"),
        actionLabel: t("mobile.openAppSettings"),
        onClick: openAppSettings,
      });
      return;
    }
    if (content) await pair(() => remote.pairInvite(content));
  };

  const forget = async (nodeId: string, name: string) => {
    if (!window.confirm(t("mobile.forgetConfirm", { name }))) return;
    await remote.forget(nodeId).catch(() => undefined);
    await useDevices.getState().load();
  };

  const paired = new Set(hosts.map((h) => h.nodeId));
  const candidates = (nearby ?? []).filter((d) => !paired.has(d.nodeId));

  return (
    <div className="flex flex-col gap-6 p-4">
      <section className="flex flex-col gap-2">
        <h2 className="text-xs font-medium text-muted-foreground uppercase">{t("mobile.computers")}</h2>
        {hosts.length === 0 && <p className="text-sm text-muted-foreground">{t("mobile.noComputers")}</p>}
        <ul className="flex flex-col divide-y divide-border rounded-lg border border-border">
          {hosts.map((host) => (
            <li key={host.nodeId} className="flex min-h-14 items-center gap-3 px-3">
              <span
                className={host.connected ? "size-2 rounded-full bg-ok" : "size-2 rounded-full bg-muted-foreground/40"}
                aria-hidden
              />
              <span className="flex min-w-0 flex-1 flex-col">
                <span className="truncate text-sm">{host.name}</span>
                <span className="text-xs text-muted-foreground">
                  {host.connected ? t("mobile.connected") : t("mobile.offline")}
                </span>
              </span>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                aria-label={t("mobile.forget")}
                onClick={() => void forget(host.nodeId, host.name)}
              >
                <Trash2 className="size-4" aria-hidden />
              </Button>
            </li>
          ))}
        </ul>
      </section>

      <section className="flex flex-col gap-3">
        <h2 className="text-xs font-medium text-muted-foreground uppercase">{t("mobile.addComputer")}</h2>
        <p className="text-xs text-muted-foreground">{t("mobile.addComputerHint")}</p>
        <Button type="button" size="lg" disabled={busy} onClick={() => void onScan()}>
          {busy ? <Loader2 className="size-4 animate-spin" aria-hidden /> : <QrCode className="size-4" aria-hidden />}
          <span>{t("mobile.scan")}</span>
        </Button>
        <form
          className="flex gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            if (invite.trim()) void pair(() => remote.pairInvite(invite.trim()));
          }}
        >
          <Input
            value={invite}
            onChange={(e) => setInvite(e.target.value)}
            placeholder={t("mobile.invitePlaceholder")}
            autoCapitalize="off"
            autoCorrect="off"
            spellCheck={false}
            className="h-11 font-mono text-xs"
          />
          <Button type="submit" variant="outline" className="h-11" disabled={busy || !invite.trim()}>
            {t("mobile.pairWithInvite")}
          </Button>
        </form>
      </section>

      <section className="flex flex-col gap-2">
        <h2 className="text-xs font-medium text-muted-foreground uppercase">{t("mobile.nearby")}</h2>
        {nearby !== null && candidates.length === 0 && (
          <p className="text-sm text-muted-foreground">{t("mobile.nearbyEmpty")}</p>
        )}
        {candidates.map((device) => (
          <form
            key={device.nodeId}
            className="flex items-center gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              const code = codes[device.nodeId] ?? "";
              if (code.trim()) void pair(() => remote.pair(device.nodeId, code));
            }}
          >
            <span className="min-w-0 flex-1 truncate text-sm">{device.name}</span>
            <Input
              value={codes[device.nodeId] ?? ""}
              onChange={(e) => setCodes((c) => ({ ...c, [device.nodeId]: e.target.value }))}
              inputMode="numeric"
              placeholder={t("mobile.codePlaceholder")}
              className="h-11 w-36"
            />
            <Button type="submit" variant="outline" className="h-11" disabled={busy}>
              {t("mobile.pairWithInvite")}
            </Button>
          </form>
        ))}
      </section>
    </div>
  );
}
