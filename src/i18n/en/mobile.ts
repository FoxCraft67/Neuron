import type { Translation } from "../catalog";
import type fr from "../fr/mobile";

/** Namespace « mobile » (phone app, mobile/) — English. */
const mobile: Translation<typeof fr> = {
  tabChats: "Chats",
  tabDevices: "Computers",
  tabSettings: "Settings",
  back: "Back",
  newChat: "New chat",

  filterAll: "All",
  filterAttention: "To handle",
  filterRunning: "Running",
  noChats: "No chats yet.",
  noChatsFiltered: "Nothing here.",
  noComputer: "First pair a computer running Neuron.",
  pairComputer: "Pair a computer",
  pickProject: "New chat",
  noProject: "Without a project",
  chatOn: "Chat on {name}",
  chatOnHint: "The computer's default folder",
  projects: "Projects",
  noProjects: "No projects on the connected computers.",
  offline: "offline",

  computers: "Paired computers",
  noComputers: "No paired computer.",
  connected: "connected",
  forget: "Forget",
  forgetConfirm: "Stop controlling {name} from this phone?",
  addComputer: "Add a computer",
  addComputerHint:
    "On the computer: Settings → Devices → Share this device → Show code / QR code (or `neuron remote code` on a server), then scan the QR code.",
  scan: "Scan the QR code",
  scanUnavailable: "The scanner is only available on the phone: paste the invitation.",
  scanFailed: "Scan failed",
  cameraDenied: "Camera access denied",
  cameraDeniedHint: "Allow the camera in the app's settings, or paste the invitation.",
  openAppSettings: "Settings",
  invitePlaceholder: "neuron-pair:…",
  pairWithInvite: "Pair",
  nearby: "On this network",
  nearbyEmpty: "No computer visible on this network.",
  codePlaceholder: "6-digit code",
  paired: "Paired with {name}",
  pairFailed: "Pairing failed",

  deviceName: "Name of this phone",
  deviceNameHint: "Shown on the paired computers.",
  save: "Save",
  internet: "Outside the local network",
  internetHint: "Reach the paired computers from anywhere (public relays, end-to-end encrypted).",
  notificationsHint:
    "Notifications: while the app runs, a chat waiting for your approval, done or failed is reported to you.",
  version: "Version {version}",
  updates: "Updates",
  updateCheck: "Check for updates",
  updateAvailable: "Neuron {version} is available",
  updateInstall: "Update",
  updateRetry: "Try again",
  updateInBrowser: "Download in the browser",
  updateDownloading: "Downloading the update…",
  updateDownloadingPct: "Downloading… {pct}%",
  updateInstalling:
    "Android is installing the update: Neuron will close (a notification lets you reopen it), or Android asks you to confirm.",
  updateInstallFailed: "Couldn't update",
  updatePermissionTitle: "Allow Neuron to install its updates",
  updatePermissionHint:
    "Only once: turn on “Allow from this source” for Neuron, then come back here, the update resumes by itself.",
  updatePermissionAllow: "Open the setting",
  updateUpToDate: "You have the latest version",
  updateDownloadFailed: "Couldn't open the download",
};

export default mobile;
