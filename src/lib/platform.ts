/** Operating system of the webview (labels that differ between Windows and Linux). */
const ua = typeof navigator !== "undefined" ? navigator.userAgent.toLowerCase() : "";

export const IS_WINDOWS = ua.includes("windows");
/** Android's user agent also says « Linux »: never the desktop Linux (WebKitGTK) workarounds there. */
export const IS_ANDROID = ua.includes("android");
export const IS_LINUX = !IS_WINDOWS && !IS_ANDROID && ua.includes("linux");
export const PLATFORM_OS: "windows" | "linux" | "macos" = IS_WINDOWS ? "windows" : IS_LINUX ? "linux" : "macos";
