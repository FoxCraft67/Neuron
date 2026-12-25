import type { Translation } from "../catalog";
import type fr from "../fr/settings";

/** Namespace « settings » — English (same keys as French). */
const settings: Translation<typeof fr> = {
  // SettingsView
  title: "Settings",
  subtitle: "Neuron preferences, saved automatically.",
  unavailable: "Settings unavailable",

  // SettingsNav
  navLabel: "Settings sections",
  navGeneral: "General",
  navAgents: "Agents & CLIs",
  navContext: "Chats & context",
  navDevices: "Devices",
  navNotifications: "Notifications & shortcuts",
  navUpdates: "Updates & pricing",

  // SettingsSkeleton
  loadingLabel: "Loading settings",

  // useSettingsPatch
  saveFailed: "Couldn't save settings",

  // Shared by several sections
  inAppOnly: "Available in the app",
  test: "Test",
  minUnit: "min",

  // LanguageCard
  language: "Language",
  languageDescription: "Language of Neuron's interface.",

  // AppearanceCard / ThemePicker
  theme: "Theme",
  themeDescription: "Look of the interface; the layout stays the same.",
  themeDefault: "Default",
  themeGlass: "Liquid glass",
  backdrop: "Backdrop",
  backdropDescription:
    "What is behind the window (blurred by Windows or as is), or your own image, bent by the glass. Windows drops its blur while the window is inactive.",
  backdropDescriptionPainted: "Color lights painted by Neuron, or your own image, bent by the glass.",
  backdropWindow: "Windows blur",
  backdropClear: "See-through",
  backdropPainted: "Color lights",
  wallpaperCustom: "Your image",
  wallpaperPick: "Choose an image…",
  wallpaperChange: "Change image…",
  wallpaperImportFailed: "Image not imported",

  // GeneralSection
  idleTitle: "Stop idle agents",
  idleDescription: "Idle processes are stopped to free memory; the chat resumes automatically on the next message.",
  idleGroupLabel: "Delay before stopping idle agents",
  idleNever: "Never",
  idlePreset: "{n} min",
  idleCustom: "Custom",
  idleNeverHint: "Agents stay active as long as Neuron is open.",
  idleAfterPrefix: "Stopped after",
  idleAfterSuffix: "min of inactivity.",

  // PricingCard
  pricingUpdated: "Prices up to date",
  pricingModels: "{n} models",
  pricingFailed: "Update failed",
  pricingTitle: "Model prices",
  pricingDescription:
    "Codex and Antigravity only report tokens: the cost of each request is estimated at the model's public API price. LiteLLM list (official OpenAI, Anthropic and Google prices), downloaded at most once a day; a new model is priced as soon as it shows up there.",
  pricingModelsUpdated: "models · updated",
  pricingBuiltin: "Built-in table (online list not downloaded yet)",
  pricingLastError: "Last attempt: {error}",
  refresh: "Refresh",

  // BackgroundSection
  keyShift: "Shift",
  keySpace: "Space",
  shortcutAria: "Quick prompt shortcut",
  shortcutRecording: "Press the key combination…",
  shortcutNeedModifier: "Add Ctrl, Alt or Win (or an F1–F12 key).",
  bgTitle: "Background",
  bgDescription:
    "Neuron stays in the notification area (near the clock): agents keep running, notifications still arrive and the quick prompt stays available.",
  closeToTray: "Keep running in the background when closed",
  closeToTrayDescription:
    "The close button hides the window instead of quitting. “Quit Neuron” in the tray icon menu stops everything.",
  launchWithWindows: "Launch with Windows",
  launchAtLogin: "Launch at login",
  launchDescriptionDev:
    "Starts Neuron quietly in the notification area when you log in (no effect in dev mode: only the installed app registers at startup).",
  launchDescription: "Starts Neuron quietly in the notification area when you log in.",
  quickTitle: "Quick prompt",
  quickDescription:
    "From any app (even in a game, in windowed fullscreen), a shortcut opens a small window to write your prompt and send it to a new chat or a recent one.",
  quickEnable: "Enable quick prompt",
  quickShortcut: "Global shortcut",
  quickShortcutLinux:
    "Click, then press the key combination. Wayland has no global shortcuts: bind the “neuron --quick” command to a shortcut of your desktop (Hyprland, KDE, GNOME…).",
  quickShortcutHint: "Click, then press the key combination (with Ctrl, Alt or Win). Esc to cancel.",
  shortcutReset: "Default shortcut",
  shortcutDefault: "Default: {shortcut}",

  // NotificationsSection
  notifTitle: "Notifications",
  notifDescription: "Only when the Neuron window isn't in the foreground.",
  notifEnable: "Enable notifications",
  notifEnableDescription: "System alerts to follow agent activity in the background",
  notifBlocked: "Notifications blocked",
  notifBlockedWindows:
    "Windows blocked Neuron's notifications. Allow them in Windows Settings › System › Notifications.",
  notifBlockedOther: "The system blocked Neuron's notifications. Allow them in your desktop's notification settings.",
  notifPermission: "Permission request",
  notifPermissionDescription: "An agent is waiting for your approval to use a tool",
  notifFinished: "Response finished",
  notifFinishedDescription: "An agent finished its response",
  notifErrorDescription: "A chat stopped on an error",
  notifRemoteDevices: "Other devices",
  notifRemoteDevicesDescription: "Also alert for chats running on other connected devices",
  notifTestBody: "Notifications are working.",
  notifSent: "Notification sent",

  // ContextSection
  contextTitle: "Injected context",
  contextDescription: "What is sent automatically when a new chat starts.",
  ctxMemory: "Global memory",
  ctxMemoryDescription: "Your preferences and rules saved in memory.md",
  ctxGit: "Git snapshot",
  ctxGitDescription: "Branch, status and latest commits of the project",
  ctxRecent: "Recent files",
  ctxRecentDescription: "Project files changed recently",
  ctxNewChatsOnly: "Applies to new chats only: the context is frozen when the chat is created.",
  openMemory: "Open memory",

  // ShortcutsSection
  shortcutsTitle: "Keyboard shortcuts",
  shortcutsDescription: "Ctrl stands for ⌘ on macOS.",

  // AgentsMcpCard
  toolMemory: "Reads, searches, saves, fixes or removes memories.",
  toolContext: "Reads or updates the chat project's .neuron/context.md.",
  toolChats: "List, read and search your other chats.",
  toolChatsSend: "Send a message to another chat, start a new one and wait for its answer.",
  copyCommandFailed: "Couldn't copy the command",
  mcpTitle: "Agents & MCP",
  mcpDescription:
    "Agents read and enrich the memory live through Neuron's MCP server (status per agent in “AI providers”).",
  mcpDisabled: "MCP server disabled",
  mcpTools: "Exposed tools",
  mcpServerCommand: "Server command",
  copyCommand: "Copy command",

  // InterChatCard
  interChatTitle: "Between chats",
  interChatDescription:
    "Control whether an agent can read your other chats, message them or start a new chat.",
  interChatModeLabel: "Access to other chats",
  interChatModeDescription:
    "In “Read and send” mode, Claude Code and Antigravity ask for your approval on each send.",
  interChatModeOff: "Disabled",
  interChatModeRead: "Read only",
  interChatModeSend: "Read and send",
  interChatScopeLabel: "Visible chats",
  interChatScopeDescription: "Limit which chats an agent can list, read or message.",
  interChatScopeAll: "All chats",
  interChatScopeProject: "Agent's project only",
  interChatAutoSendCli: "Codex can send without asking",
  interChatAutoSendCliDesc: "Expose the send tool to agents that cannot ask for approval in Neuron.",
  interChatAutoSendCliWarning:
    "Warning: Codex won't ask for confirmation before messaging or starting another chat.",
  interChatRestartNote: "Changes apply to new or restarted chats.",
  interChatDevicesNote:
    "Agents also reach the chats of the devices this computer controls (Devices), within the access level each one granted you: read to read and wait, chat to write.",

  // GroupChatCard
  groupChatTitle: "Group chats",
  groupChatDescription: "Several AIs in one conversation: they answer each other and split the work.",
  groupTurnsLabel: "AI autonomy",
  groupTurnsDescription: "Turns each AI can take after your message before waiting for you. No limit: they work until they are done or you stop them. Applies to new groups.",

  // AgyMemoryLine
  agyConnected: "Antigravity connected to memory",
  agyDisconnected: "Antigravity disconnected from memory",
  agyConnectFailed: "Couldn't connect Antigravity",
  agyDisconnectFailed: "Couldn't disconnect Antigravity",
  memoryLinked: "Neuron memory connected",
  unplug: "Disconnect",
  memoryOutdated: "Memory needs reconnecting (Neuron's path changed)",
  agyMcpHint:
    "Antigravity doesn't accept an MCP server per session: Neuron registers it once in its configuration (agy mcp add neuron).",
  agyLegacyGlobalHint:
    "Neuron now injects its memory per session via ACP: you can remove the legacy global entry to avoid duplicate tools.",
  agyRemoveLegacyMcp: "Remove legacy global config",
  memoryNotLinked: "Neuron memory not connected",
  replug: "Reconnect",
  plugMemory: "Connect memory",

  // ProvidersCard
  providersTitle: "AI providers",
  providersDescription:
    "The CLIs Neuron drives. Install, sign-in and updates open in a terminal; Neuron detects when they're done on its own.",
  recheck: "Check again",
  unknownState: "Unknown status",
  ready: "Ready",
  memoryEverySession: "Neuron memory connected in every session",
  officialCommand: "Official command: ",
  commandLabel: "Command: ",
  notInstalled: "Not installed",
  installedNotSignedIn: "Installed · not signed in",
  installedUnverifiable: "Installed · sign-in can't be checked",
  signedIn: "Signed in",
  signedInAs: "Signed in · {account}",
  cliUpdateAvailable: "Update available: {version}",
  cliUpToDate: "Up to date ({version})",
  cliLatestUnknown: "Latest version unknown",
  cliUpdateAction: "Update",
  cliUpdating: "Updating…",
  cliUpdateFailed: "{agent} update failed",
  cliAlreadyUpToDate: "{agent} is already up to date",
  cliUpdated: "{agent} updated ({version})",
  cliUpdatesCheck: "Check",
  cliUpdatesCheckFailed: "Could not check the CLI updates",
  cliUpdatesCheckedAt: "CLI updates checked {when}",
  cliUpdatesNeverChecked: "CLI updates never checked",
  cliUpdateAvailableTitle: "{agent} update available",
  cliUpdateAvailableBody: "{from} → {to} · Settings → Agents & CLIs",
  cliUpdateSee: "View",

  // GenericClisSection
  cliDeleted: "CLI deleted",
  cliDeleteFailed: "Couldn't delete the CLI",
  genericTitle: "Generic CLIs",
  genericDescription:
    "One process per message, with no memory between messages and no permission prompts. Usable as a model in “New chat”.",
  addCli: "Add a CLI",
  genericEmpty: "No generic CLI yet. Add Ollama, Aider, Gemini CLI… to use them as a model.",

  // GenericCliEditor
  cliSaved: "CLI saved",
  cliSaveFailed: "Couldn't save the CLI",
  editCli: "Edit “{name}”",
  newCli: "New CLI",
  presets: "Presets",
  cliName: "Name",
  cliCommand: "Command",
  cliArgs: "Arguments",
  cliArgsHint: "(one per line)",
  promptReplaced: "is replaced by your message; without",
  promptStdin: ", the message is sent on standard input.",
  pty: "Pseudo-terminal",
  ptyDescription: "For tools that require a real terminal; color codes are stripped.",
  preview: "Preview",

  // GenericCliCommandPreview
  commandPlaceholder: "command…",
  stdinHint: "← message on stdin",

  // GenericCliDeleteDialog
  deleteCliTitle: "Delete this CLI?",
  deleteCliDescription: "Existing chats that use it won't be able to send messages anymore.",

  // GenericCliTestResult
  testReceivedIn: "Response received in",
  testFailed: "Test failed",
  closeTestResult: "Close test result",
  noOutput: "(no output)",

  // AgentAccessButton
  installing: "Installing…",
  signingIn: "Signing in…",
  stopWaiting: "Stop waiting",
  installAgent: "Install {agent}",
  signInAgent: "Sign in to {agent}",
  install: "Install",
  signIn: "Sign in",

  // stores/access
  installFailed: "Install failed",
  signInFailed: "Sign-in failed",
  agentInstalled: "{agent} is installed",
  signInRemaining: "You still need to sign in to your account.",
  agentSignedIn: "{agent} is signed in",

  // DevicesSection
  devicesUnavailable: "Devices unavailable",
  devicesUpdateFailed: "Couldn't update device settings",
  devicesThisDeviceTitle: "This device",
  devicesNetworkDetails: "Network details",
  devicesAccessTitle: "Share this device",
  devicesAllowControl: "Allow other devices to control this one",
  devicesAllowControlLocalDesc:
    "Paired devices can access your chats according to the level you grant. Local network only.",
  devicesAllowControlInternetDesc:
    "Paired devices can access your chats according to the level you grant, on the local network or remotely.",
  devicesAllowControlDescription:
    "Paired devices can access your chats according to the level you grant.",
  devicesAllowInternet: "Reachable outside the local network",
  devicesAllowInternetDescription:
    "Control your devices and let them reach this one from anywhere (4G, another Wi-Fi). End-to-end encrypted, direct or via a public relay.",
  devicesNameLabel: "Name of this device",
  devicesNameDescription: "Shown to other devices when pairing and in the sidebar.",
  devicesNamePlaceholder: "My computer",
  devicesIdLabel: "Device ID",
  devicesPortLabel: "Local network port (UDP)",
  devicesPortHint: "Allow in your firewall on Linux (e.g. ufw allow {port}/udp).",
  devicesPairTitle: "Pair a device",
  devicesPairDescription:
    "Choose the access level, then generate a temporary code (2 minutes) or QR code to authorize another device.",
  devicesPairLevelLabel: "Granted access level",
  devicesPairAction: "Show code / QR code",
  devicesPairCancelFailed: "Couldn't cancel pairing",
  devicesPairInstructions:
    "On the other computer: Settings → Devices → Connect a computer, then enter this code.",
  devicesPairDesktopCol: "Another computer",
  devicesPairPhoneCol: "Phone (QR code)",
  devicesPairGrantedLevel: "Level: {level}",
  devicesCodeExpiresIn: "Expires in {time}",
  devicesPairedClient: "{name} can now control this device",
  devicesClientsTitle: "Authorized devices",
  devicesClientsDescription: "Choose what each paired device is allowed to do here.",
  devicesClientsEmpty: "No device controls this one.",
  devicesConnected: "Connected",
  devicesLastSeen: "Seen {time}",
  devicesNeverConnected: "Never connected",
  devicesPathDirect: "Direct",
  devicesPathRelay: "Via relay",
  devicesLevelAria: "Access level for {name}",
  devicesLevelRead: "Read",
  devicesLevelReadDesc: "Sees chats and Home",
  devicesLevelChat: "Chat",
  devicesLevelChatDesc: "Writes, stops, approves",
  devicesLevelFull: "Full",
  devicesLevelFullDesc: "Everything, including Allow all and projects",
  devicesLevelFailed: "Couldn't change access level",
  devicesRevokeTitle: "Remove this device?",
  devicesRevokeDescription: "{name} will no longer be able to control this device.",
  devicesHostsTitle: "Computers I control",
  devicesHostsDescription: "Chats and projects from connected computers appear directly in Neuron.",
  devicesHostsEmpty: "No computer connected yet. Connect one to view and control its chats here.",
  devicesAddAction: "Connect a computer",
  devicesForget: "Forget",
  devicesForgetTitle: "Forget this device?",
  devicesForgetDescription: "You will stop controlling {name} and its chats will no longer appear here.",
  devicesAddDialogTitle: "Connect a computer",
  devicesAddDialogDescription: "Connect another Neuron computer on your local network or remotely.",
  devicesAddTabLocal: "Local network",
  devicesAddTabRemote: "Remote (invitation)",
  devicesScanning: "Searching for computers on the local network…",
  devicesScanHelpTitle: "No computer found?",
  devicesScanHelpBody:
    "Make sure both machines are on the same network, “Share this device” is enabled on the other PC, and the firewall allows the UDP port.",
  devicesAddHint: "The other computer must have “Share this device” enabled.",
  devicesEnterCode: "Code shown on {name}",
  devicesEnterCodeHint:
    "Enter the 6-digit code shown in Settings → Devices on the other computer.",
  devicesPairSubmit: "Connect",
  devicesPairedHost: "{name} is connected: its chats appear in the sidebar.",
  devicesInviteLabel: "Invitation link (outside local network)",
  devicesPhoneQrLabel: "Scan this QR code from the Neuron mobile app.",
  devicesInviteQrAlt: "Pairing invitation QR code",
  devicesInviteHint:
    "Outside your network: Connect a computer → Remote (invitation), then paste this link.",
  devicesInviteTitle: "Connect with an invitation",
  devicesInviteDescription:
    "Computer outside your network (server, VPS): paste the invitation shown by “neuron remote code” or in its Settings → Devices.",
  devicesInvitePlaceholder: "neuron-pair:…",
  devicesInviteNeedsInternet: "First turn on “Reachable outside the local network” on this device.",
  devicesInviteEnableInternet: "Turn on",
  devicesAllowTools: "Allow remote workspace tools",
  devicesAllowToolsDescription:
    "Lets paired devices (Full level) use their AI to read/edit files on this device.",
  devicesAllowShell: "Allow shell commands",
  devicesAllowShellDescription:
    "Also allows running remote terminal commands (PowerShell/sh). Leave off if you only need file read/edit.",
  devicesAllowShellWarning:
    "Warning: shell commands are not confined to the project folder (unlike file read/edit).",
  devicesToolsScopeLabel: "Folders accessible to remote tools",
  devicesToolsScopeProjects: "Neuron projects only",
  devicesToolsScopeProjectsDesc: "Confined to project folders registered on this device",
  devicesToolsScopeFull: "Entire disk",
  devicesToolsScopeFullDesc: "Any folder accessible to your user account",
  devicesToolsNote:
    "Designed to drive your own devices together. You remain responsible for complying with your AI providers' terms of service.",
  devicesGrantsTitle: "Temporary folder grants",
  devicesGrantsDescription: "Folders on this device currently accessible by another device's AI (sliding 24 h expiry).",
  devicesGrantsEmpty: "No active grants right now.",
  devicesGrantRevoke: "Revoke",
  devicesGrantRevoked: "Grant revoked",
  devicesGrantRevokeFailed: "Couldn't revoke grant",
  devicesGrantReadOnly: "Read-only",
  devicesGrantExpiresIn: "Expires in {time}",
  devicesGrantOpenChat: "Open chat",
  devicesHostToolsReady: "Remote tools ready",
  devicesHostToolsTooltipFiles: "Remote file read/edit enabled on this computer (shell disabled).",
  devicesHostToolsTooltipShell: "Remote file read/edit and shell commands enabled on this computer.",
  updatesTitle: "Updates",
  updatesDescription: "New versions of Neuron published on GitHub.",
  updatesNeverChecked: "Not checked yet",
  updatesUpToDate: "Neuron {version} is up to date",
  updatesAvailableTitle: "Neuron {version} is available",
  updatesAvailableBody: "Install it from Settings → Updates & pricing.",
  updatesInstalled: "Installed: {version}",
  updatesCheckedAgo: "checked {time}",
  updatesCheck: "Check",
  updatesInstall: "Install {version}",
  updatesDownloading: "Downloading… {percent}",
  updatesInstallingStep: "Installing…",
  updatesSucceededToast: "Neuron is up to date (v{version})",
  updatesFailedToast: "The update to v{version} didn't complete",
  updatesHowWindows:
    "Neuron closes, accept the Windows prompt, the update installs in the background and Neuron restarts by itself.",
  updatesHowLinuxInApp:
    "Neuron downloads the new version, installs it (administrator password asked) and restarts by itself. Running chats are interrupted.",
  updatesHowLinux:
    "The update runs in a terminal (install.sh): Neuron closes while it is installed (a few seconds), start it again afterwards.",
  updatesAuto: "Check automatically",
  updatesAutoDescription: "At startup then every 12 h; one notification per new version.",
  webkitBugTitle: "WebKitGTK {version}: known crash when pasting",
  webkitBugBody:
    "This version of the display engine crashes Neuron when pasting with an empty clipboard (fixed in 2.54.2). Meanwhile, Neuron reads the clipboard itself. Update the system, then restart Neuron:",
  webkitBugToast: "Update the system (WebKitGTK 2.54.2 or newer), then restart Neuron.",
  crashToastTitle: "Neuron closed unexpectedly",
  crashToastBody: "The session started {time} did not end normally. Its log is in the logs folder.",
  crashToastWebkit: "Likely cause: the WebKitGTK {version} paste bug. Update the system.",
};

export default settings;
