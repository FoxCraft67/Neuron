import type { Translation } from "../catalog";
import type fr from "../fr/extensions";

/** Namespace « extensions » — English (same keys as French). */
const extensions: Translation<typeof fr> = {
  // Section & headers
  title: "MCP & Skills",
  settingsDescription:
    "Global MCP servers and skills detected across Claude Code, Antigravity, and Codex. Secret values (env vars and headers) are never shown.",
  projectDescription:
    "MCP servers and skills defined in this project, alongside those inherited from your global configuration.",
  tabLabel: "MCP & Skills",
  tabMcp: "MCP Servers",
  tabSkills: "Skills",

  // Filters & actions
  allAgents: "All",
  searchPlaceholder: "Filter by name, command, URL, variable…",
  refresh: "Refresh",
  openConfig: "Open file",
  openFolder: "Open folder",
  preview: "Preview",
  copyCommand: "Copy command",
  copyUrl: "Copy URL",
  copied: "Copied",
  openFailed: "Couldn't open this location",
  loadFailed: "Couldn't read MCP servers and skills",

  // Groups
  groupProject: "Defined in this project",
  groupGlobal: "Inherited (global)",
  groupBuiltin: (v) => `Built into CLIs (${v.n})`,
  locationsTitle: "Inspected files & folders",
  locationsDescription: "Paths scanned on this device to discover MCP servers and skills.",
  locationMissing: "Missing",
  locationKindMcp: "MCP",
  locationKindSkills: "Skills",

  // Scopes
  scopeProject: "Project",
  scopeLocal: "Local (project)",
  scopePlugin: "Plugin",
  scopeUser: "User",
  scopeBuiltin: "Built-in",
  scopeNeuron: "Neuron",

  // Status & badges
  statusEnabled: "Enabled",
  statusDisabled: "Disabled",
  statusPending: "Pending approval",
  managedByNeuron: "Managed by Neuron",
  managedByNeuronHint: "Automatically injected by Neuron into each session (memory, project context, chats).",
  overriddenBy: "Overridden by {scope}",
  sharedWith: "Shared with {agents}",
  envKeysTitle: "Environment variables (names only, values hidden)",
  headerKeysTitle: "HTTP headers (names only, values hidden)",
  pluginLabel: "Plugin: {name}",

  // Empty states
  emptyMcpGlobal: "No MCP servers configured for this filter.",
  emptyMcpProject: "No MCP servers defined directly in this project.",
  emptySkillsGlobal: "No user skills found for this filter.",
  emptySkillsProject: "No skills defined directly in this project.",
  emptySearch: "No results for “{query}”.",
  noDescription: "No description.",

  // Skill preview dialog
  previewLoading: "Loading skill…",
  previewFailed: "Couldn't read this skill file",
  previewRendered: "Rendered",
  previewRaw: "Raw",
  previewTruncated: "Large file: preview truncated to the first 256 KB.",
  previewExtras: "Included subfolders",
  previewEmpty: "This file is empty.",

  // Chat header popover (ExtensionsIndicator)
  indicatorButton: "MCP & Skills",
  indicatorTooltip: "MCP servers and skills available for this agent",
  indicatorAria: (v) => `MCP and skills (${v.mcp} MCP, ${v.skills} skills)`,
  indicatorTitle: "Active MCP & Skills",
  indicatorSubtitle: "Available for {agent} in this chat",
  indicatorMcpHeading: (v) => `MCP Servers (${v.n})`,
  indicatorSkillsHeading: (v) => `Skills (${v.n})`,
  indicatorBuiltinNote: (v) =>
    Number(v.n) === 1 ? "+ 1 CLI built-in skill" : `+ ${v.n} CLI built-in skills`,
  indicatorNoneMcp: "No active MCP servers.",
  indicatorNoneSkills: "No custom skills.",
  indicatorOpenProject: "View in project",
  indicatorOpenSettings: "All MCP & Skills",
  indicatorRemoteNote: "Inspected on the device hosting the agent.",

  // Lot 2 — Management actions & badges
  addMcpButton: "Add MCP",
  createSkillButton: "New skill",
  checkHealth: "Check",
  checkingHealth: "Checking…",
  toggleEnable: "Enable {name}",
  toggleDisable: "Disable {name}",
  toggleFailed: "Couldn't change MCP server state",
  toggledEnabled: "MCP server “{name}” enabled",
  toggledDisabled: "MCP server “{name}” disabled",
  symlinkBadge: "Link",
  symlinkHint: "Folder installed via symbolic link or junction",

  // Health check statuses
  healthOk: "OK",
  healthPending: "Pending",
  healthDisabled: "Disabled",
  healthError: "Error",
  healthUnknown: "Unknown",
  healthFailed: "Health check failed",

  // Add MCP dialog
  addMcpTitle: "Add an MCP server",
  addMcpDescription: "Runs the selected agent CLI's official command to register the server.",
  addMcpAgent: "Agent",
  addMcpScope: "Scope",
  addMcpScopeUser: "User (global)",
  addMcpScopeProject: "Project (.mcp.json)",
  addMcpScopeLocal: "Project local (~/.claude.json)",
  addMcpScopeGlobalOnly: "{agent} registers MCP servers at global user scope.",
  addMcpName: "Server name",
  addMcpNamePlaceholder: "e.g. github, postgres, linear",
  addMcpTransport: "Transport",
  addMcpTransportStdio: "Local command (stdio)",
  addMcpTransportHttp: "Remote server (HTTP)",
  addMcpTransportSse: "SSE (legacy)",
  addMcpCommand: "Command",
  addMcpCommandPlaceholder: "e.g. npx, uvx, node, python",
  addMcpArgs: "Arguments",
  addMcpArgsPlaceholder: "e.g. -y @modelcontextprotocol/server-filesystem /path",
  addMcpArgsHint: "Space-separated; use quotes around paths containing spaces.",
  addMcpUrl: "Server URL",
  addMcpUrlPlaceholder: "https://mcp.example.com/mcp",
  addMcpBearerEnv: "Bearer token env var (optional)",
  addMcpBearerEnvPlaceholder: "e.g. LINEAR_API_KEY",
  addMcpEnvTitle: "Environment variables",
  addMcpHeadersTitle: "HTTP headers",
  addMcpAddPair: "Add",
  addMcpKeyPlaceholder: "Name",
  addMcpValuePlaceholder: "Value",
  addMcpHeaderKeyPlaceholder: "e.g. Authorization",
  addMcpHeaderValuePlaceholder: "e.g. Bearer …",
  addMcpShowSecret: "Show value",
  addMcpHideSecret: "Hide value",
  addMcpSubmit: "Add server",
  addMcpAdding: "Adding…",
  addMcpSuccess: "MCP server “{name}” added",
  addMcpFailed: "Couldn't add MCP server",

  // Remove MCP dialog
  removeMcpAria: "Remove {name}",
  removeMcpTitle: "Remove MCP server “{name}”?",
  removeMcpDescription: "The server will be removed from {agent} ({scope}) via its official CLI.",
  removeMcpConfirm: "Remove",
  removeMcpRemoving: "Removing…",
  removeMcpSuccess: "MCP server “{name}” removed",
  removeMcpFailed: "Couldn't remove MCP server",

  // Create Skill dialog
  createSkillTitle: "New skill",
  createSkillDescription: "Creates a folder containing a SKILL.md ready to be discovered by agents.",
  createSkillTarget: "Location",
  createSkillTargetShared: "Shared (.agents/skills)",
  createSkillScope: "Scope",
  createSkillDestination: "Destination",
  createSkillName: "Name (slug)",
  createSkillNamePlaceholder: "e.g. deploy-checklist, rust-review",
  createSkillDesc: "Description (when to activate)",
  createSkillDescPlaceholder: "Clearly describe what this skill does and when the agent should use it.",
  createSkillBody: "Markdown instructions",
  createSkillBodyPlaceholder: "# My skill\n\n## Steps\n1. …",
  createSkillSubmit: "Create skill",
  createSkillCreating: "Creating…",
  createSkillSuccess: "Skill “{name}” created",
  createSkillFailed: "Couldn't create skill",

  // Delete Skill dialog
  deleteSkillAria: "Delete {name}",
  deleteSkillTitle: "Delete skill “{name}”?",
  deleteSkillTitleSymlink: "Unlink skill “{name}”?",
  deleteSkillDescription: "This skill folder and its files at “{path}” will be permanently deleted.",
  deleteSkillDescriptionSymlink:
    "This skill is a symbolic link / junction: only the shortcut at “{path}” will be removed; the external target folder remains untouched.",
  deleteSkillConfirm: "Delete",
  deleteSkillConfirmSymlink: "Unlink",
  deleteSkillDeleting: "Deleting…",
  deleteSkillSuccess: "Skill “{name}” deleted",
  deleteSkillFailed: "Couldn't delete skill",
};

export default extensions;
