import { useEffect } from "react";
import { useDevices } from "@/stores/devices";

const BLOCKED_RETRY_MS = 5000;

/**
 * Keeps the capabilities of the picked workspace device up to date: a host never announces a settings change
 * (e.g. `neuron remote tools on` typed on a server), so they are re-read when the device is picked, when the
 * window regains focus, and every few seconds while its remote tools are reported as disabled.
 */
export function useFreshCapabilities(device: string | null): void {
  const blocked = useDevices((s) => device !== null && s.capabilities[device]?.workspaceTools === false);

  useEffect(() => {
    if (device === null) return;
    const refresh = () => void useDevices.getState().refreshCapabilities(device);
    refresh();
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [device]);

  useEffect(() => {
    if (device === null || !blocked) return;
    const timer = setInterval(() => {
      if (!document.hidden) void useDevices.getState().refreshCapabilities(device);
    }, BLOCKED_RETRY_MS);
    return () => clearInterval(timer);
  }, [device, blocked]);
}
