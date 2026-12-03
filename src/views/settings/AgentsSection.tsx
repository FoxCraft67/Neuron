import { useEffect } from "react";
import { useMemory } from "@/stores/memory";
import { AgentsMcpCard } from "./AgentsMcpCard";
import { InterChatCard } from "./InterChatCard";
import { ProvidersCard } from "./ProvidersCard";

/** Agents & MCP: install / sign in to each provider, inter-chat access, and how agents reach Neuron's MCP server. */
export function AgentsSection() {
  useEffect(() => {
    const memory = useMemory.getState();
    if (!memory.loaded) void memory.load();
  }, []);
  return (
    <div className="flex flex-col gap-4">
      <ProvidersCard />
      <InterChatCard />
      <AgentsMcpCard />
    </div>
  );
}
