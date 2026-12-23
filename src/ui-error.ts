/** Keep technical bridge failures out of user-facing recovery copy. */
export function uiError(error: unknown): string {
  console.error("Keebye operation failed", error);
  const message = String(error).replace(/^Error:\s*/, "");
  if (message.startsWith("Settings conflict:")) return "Settings changed elsewhere. Try again.";
  return /TypeError|ReferenceError|transformCallback|__TAURI|undefined|null.*properties|Unexpected IPC/.test(message)
    ? "Keebye could not connect to the app. Reopen this window to retry."
    : message;
}
