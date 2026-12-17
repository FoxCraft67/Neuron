/** Operating system of the webview (labels that differ between Windows and Linux). */
const ua = typeof navigator !== "undefined" ? navigator.userAgent.toLowerCase() : "";

export const IS_WINDOWS = ua.includes("windows");
/** Android's user agent also says « Linux »: never the desktop Linux (WebKitGTK) workarounds there. */
export const IS_ANDROID = ua.includes("android");
/** The phone app (mobile/): no agent and no folder of its own, everything runs on a paired computer. */
export const IS_PHONE_APP =
  IS_ANDROID ||
  ua.includes("iphone") ||
  ua.includes("ipad") ||
  (typeof document !== "undefined" && document.documentElement.classList.contains("platform-phone"));
export const IS_LINUX = !IS_WINDOWS && !IS_ANDROID && ua.includes("linux");
export const PLATFORM_OS: "windows" | "linux" | "macos" = IS_WINDOWS ? "windows" : IS_LINUX ? "linux" : "macos";
