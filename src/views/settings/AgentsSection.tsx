import { useEffect } from "react";
import type { AppSettings } from "@/bindings/AppSettings";
import { useMemory } from "@/stores/memory";
import { AgentsMcpCard } from "./AgentsMcpCard";
import { GenericClisSection } from "./GenericClisSection";
import { ProvidersCard } from "./ProvidersCard";

interface AgentsSectionProps {
  settings: AppSettings | null;
}

/** Agents & CLIs: install / sign in to each provider, custom generic CLIs, and Neuron's MCP server. */
export function AgentsSection({ settings }: AgentsSectionProps) {
  useEffect(() => {
    const memory = useMemory.getState();
    if (!memory.loaded) void memory.load();
  }, []);
  return (
    <div className="flex flex-col gap-4">
      <ProvidersCard />
      {settings !== null && <GenericClisSection settings={settings} />}
      <AgentsMcpCard />
    </div>
  );
}
