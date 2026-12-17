import type { AgentEventEnvelope } from "../bindings/AgentEventEnvelope.ts";

/** Runtime validator for `agent://event` envelopes received over remote RPC / iroh channels. */
export function isAgentEnvelope(value: unknown): value is AgentEventEnvelope {
  if (typeof value !== "object" || value === null) return false;
  const v = value as { threadId?: unknown; event?: unknown };
  if (typeof v.threadId !== "string") return false;
  return (
    typeof v.event === "object" &&
    v.event !== null &&
    typeof (v.event as { kind?: unknown }).kind === "string"
  );
}
