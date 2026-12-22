import { useEffect } from "react";
import { events, ipc } from "@/lib/ipc";
import { useDeviceQuotas } from "@/stores/deviceQuotas";
import { useDevices } from "@/stores/devices";

/** Changes of a working computer come in bursts: one reload at most per period. */
const RELOAD_DELAY_MS = 2500;

/**
 * Keeps the quotas of the open chat's computer up to date (`device` null: a chat of this device, nothing to do).
 * Opening the details (`open`) also asks that computer for fresh values (throttled there).
 */
export function useDeviceQuotasSync(device: string | null, open: boolean): void {
  const connected = useDevices((s) => s.devices?.hosts.some((h) => h.nodeId === device && h.connected) ?? false);

  useEffect(() => {
    if (!device || !connected) return;
    const load = () => void useDeviceQuotas.getState().load(device);
    let timer: number | null = null;
    let disposed = false;
    let unlisten: (() => void) | null = null;
    load();
    events
      .onDeviceQuotasChanged((changed) => {
        if (disposed || changed !== device || timer !== null) return;
        timer = window.setTimeout(() => {
          timer = null;
          load();
        }, RELOAD_DELAY_MS);
      })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => undefined);
    return () => {
      disposed = true;
      if (timer !== null) window.clearTimeout(timer);
      unlisten?.();
    };
  }, [device, connected]);

  useEffect(() => {
    if (!device || !connected || !open) return;
    void useDeviceQuotas.getState().load(device);
    void ipc.refreshDeviceQuotas(device).catch(() => undefined);
  }, [device, connected, open]);
}
