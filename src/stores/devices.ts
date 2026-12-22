/**
 * Paired devices (remote control over local network): this device's hosting status,
 * paired clients & hosts, and nearby devices discovered via mDNS.
 */
import { create } from "zustand";
import type { AccessLevel } from "@/bindings/AccessLevel";
import type { NearbyDevice } from "@/bindings/NearbyDevice";
import type { PairingCode } from "@/bindings/PairingCode";
import type { RemoteCapabilities } from "@/bindings/RemoteCapabilities";
import type { RemoteDevices } from "@/bindings/RemoteDevices";
import type { RemoteStatus } from "@/bindings/RemoteStatus";
import type { WorkspaceGrant } from "@/bindings/WorkspaceGrant";
import type { WorkspaceScope } from "@/bindings/WorkspaceScope";
import { deviceOfThread, forgetDeviceRouting, setConnectedHosts } from "@/lib/deviceRouting";
import { clearRemoteDeviceCache, isTauri, remote } from "@/lib/ipc";
import { useDeviceQuotas } from "@/stores/deviceQuotas";
import { keepIfSame, sameValue } from "@/lib/sameValue";
import { useActivity } from "@/stores/activity";
import { useAgentGraph } from "@/stores/agentGraph";
import { useChat } from "@/stores/chat";
import { useDashboard } from "@/stores/dashboard";
import { useLive } from "@/stores/live";
import { useModels } from "@/stores/models";
import { useNav } from "@/stores/nav";

interface DevicesState {
  status: RemoteStatus | null;
  devices: RemoteDevices | null;
  grants: WorkspaceGrant[];
  /** Connected host nodeId → advertised capabilities (`null` = older Neuron build without cross-device support). */
  capabilities: Record<string, RemoteCapabilities | null>;
  nearby: NearbyDevice[];
  loaded: boolean;
  load: () => Promise<void>;
  /** Re-reads one connected host's capabilities (keeps the known ones if it does not answer). */
  refreshCapabilities: (nodeId: string) => Promise<void>;
  scanNearby: () => Promise<NearbyDevice[]>;
  setEnabled: (enabled: boolean) => Promise<RemoteStatus>;
  setInternet: (enabled: boolean) => Promise<RemoteStatus>;
  setTools: (enabled: boolean, scope: WorkspaceScope, allowShell?: boolean | null) => Promise<RemoteStatus>;
  setDeviceName: (name: string) => Promise<RemoteStatus>;
  startPairing: (level?: AccessLevel | null) => Promise<PairingCode>;
  cancelPairing: () => Promise<void>;
  pair: (nodeId: string, code: string) => Promise<string>;
  pairInvite: (invite: string) => Promise<string>;
  setLevel: (nodeId: string, level: AccessLevel) => Promise<void>;
  revokeGrant: (grantId: string) => Promise<void>;
  revoke: (nodeId: string) => Promise<void>;
  forget: (nodeId: string) => Promise<void>;
}

let prevConnectedHosts: readonly string[] = [];
let loadSeq = 0;

export const useDevices = create<DevicesState>((set, get) => ({
  status: null,
  devices: null,
  grants: [],
  capabilities: {},
  nearby: [],
  loaded: false,

  load: async () => {
    if (!isTauri()) {
      set({ loaded: true });
      return;
    }
    const seq = ++loadSeq;
    const [status, devices, grants] = await Promise.all([
      remote.status(),
      remote.devices(),
      remote.listGrants().catch(() => [] as WorkspaceGrant[]),
    ]);
    if (seq !== loadSeq) return;

    const prev = get();
    set({
      status: keepIfSame(prev.status, status),
      devices: keepIfSame(prev.devices, devices),
      grants: keepIfSame(prev.grants, grants),
      loaded: true,
    });

    const nextConnected = devices.hosts
      .filter((host) => host.connected)
      .map((host) => host.nodeId)
      .sort();

    setConnectedHosts(nextConnected);

    // Fetch capabilities of every connected host (non-blocking for initial load).
    if (nextConnected.length > 0) {
      void Promise.all(
        nextConnected.map(async (id): Promise<[string, RemoteCapabilities | null]> => {
          try {
            return [id, await remote.hostCapabilities(id)];
          } catch {
            return [id, null];
          }
        }),
      ).then((entries) => {
        if (seq !== loadSeq) return;
        const nextCaps: Record<string, RemoteCapabilities | null> = {};
        for (const [id, caps] of entries) nextCaps[id] = caps;
        set((cur) => ({ capabilities: keepIfSame(cur.capabilities, nextCaps) }));
      });
    } else if (Object.keys(prev.capabilities).length > 0) {
      set({ capabilities: {} });
    }

    if (!sameValue(prevConnectedHosts, nextConnected)) {
      prevConnectedHosts = nextConnected;
      void useNav.getState().load();
      void useDashboard.getState().load();
    }
  },

  refreshCapabilities: async (nodeId) => {
    if (!isTauri()) return;
    const connected = () => get().devices?.hosts.some((host) => host.nodeId === nodeId && host.connected) ?? false;
    if (!connected()) return;
    const caps = await remote.hostCapabilities(nodeId).catch(() => null);
    // `null` also means "call failed": never downgrade a known host to "older build" here.
    if (!caps || !connected()) return;
    set((cur) => ({ capabilities: keepIfSame(cur.capabilities, { ...cur.capabilities, [nodeId]: caps }) }));
  },

  scanNearby: async () => {
    if (!isTauri()) return [];
    const list = await remote.nearby();
    set((prev) => ({ nearby: keepIfSame(prev.nearby, list) }));
    return list;
  },

  setEnabled: async (enabled) => {
    const next = await remote.setEnabled(enabled);
    await get().load();
    return next;
  },

  setInternet: async (enabled) => {
    const next = await remote.setInternet(enabled);
    await get().load();
    return next;
  },

  setTools: async (enabled, scope, allowShell = null) => {
    const next = await remote.setTools(enabled, scope, allowShell);
    await get().load();
    return next;
  },

  setDeviceName: async (name) => {
    const next = await remote.setDeviceName(name);
    await get().load();
    return next;
  },

  startPairing: async (level = null) => {
    const code = await remote.startPairing(level);
    await get().load();
    return code;
  },

  cancelPairing: async () => {
    await remote.cancelPairing();
    await get().load();
  },

  pair: async (nodeId, code) => {
    const name = await remote.pair(nodeId, code);
    await get().load();
    return name;
  },

  pairInvite: async (invite) => {
    const name = await remote.pairInvite(invite);
    await get().load();
    return name;
  },

  setLevel: async (nodeId, level) => {
    await remote.setLevel(nodeId, level);
    await get().load();
  },

  revokeGrant: async (grantId) => {
    await remote.revokeGrant(grantId);
    await get().load();
  },

  revoke: async (nodeId) => {
    await remote.revoke(nodeId);
    await get().load();
  },

  forget: async (nodeId) => {
    await remote.forget(nodeId);
    // Purge cached timelines, live dock rows, models, and routing entries belonging to the forgotten host.
    const liveIds = Object.keys(useLive.getState().threads).filter((id) => deviceOfThread(id) === nodeId);
    const chatIds = Object.keys(useChat.getState().threads).filter((id) => deviceOfThread(id) === nodeId);
    const graphIds = Object.keys(useAgentGraph.getState().threads).filter((id) => deviceOfThread(id) === nodeId);
    useLive.getState().removeByDevice(nodeId);
    useActivity.getState().clearDevice(nodeId);
    for (const id of new Set([...liveIds, ...chatIds])) useChat.getState().forget(id);
    for (const id of new Set([...liveIds, ...graphIds])) useAgentGraph.getState().forget(id);
    useModels.getState().forgetDevice(nodeId);
    useDeviceQuotas.getState().forget(nodeId);
    clearRemoteDeviceCache(nodeId);
    forgetDeviceRouting(nodeId);
    await get().load();
  },
}));
