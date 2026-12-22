import { create } from "zustand";
import type { AgentLiveQuotas } from "@/bindings/AgentLiveQuotas";
import { ipc } from "@/lib/ipc";
import { keepIfSame } from "@/lib/sameValue";

interface DeviceQuotasState {
  /** Subscription windows per paired computer (node id): its accounts, not this device's. */
  byDevice: Record<string, AgentLiveQuotas[]>;
  /** Keeps the last known values when the computer does not answer. */
  load: (device: string) => Promise<void>;
  forget: (device: string) => void;
}

export const useDeviceQuotas = create<DeviceQuotasState>((set) => ({
  byDevice: {},

  load: async (device) => {
    try {
      const quotas = await ipc.deviceQuotas(device);
      set((s) => {
        const next = keepIfSame(s.byDevice[device], quotas);
        return next === s.byDevice[device] ? s : { byDevice: { ...s.byDevice, [device]: next } };
      });
    } catch {
      // Unreachable for now: loaded again at the next event, reconnection or opening.
    }
  },

  forget: (device) =>
    set((s) => {
      const { [device]: _removed, ...byDevice } = s.byDevice;
      return { byDevice };
    }),
}));
