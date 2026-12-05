import { ExtensionsBrowser } from "@/components/extensions/ExtensionsBrowser";

/** Global MCP servers & skills across Claude Code, Antigravity, and Codex. */
export function ExtensionsSection() {
  return <ExtensionsBrowser mode="global" />;
}
