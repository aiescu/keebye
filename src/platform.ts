// Shared by the always-on voice bar and settings. Keep the platform check
// independent of shortcut recording, IPC handlers and the settings UI.
export const isWindows = () => typeof navigator !== "undefined" && /Windows|Win32|Win64/.test(navigator.userAgent);
