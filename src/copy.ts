import { isWindows } from "./custom-hotkey";

export const copyShortcut = () => isWindows() ? "Ctrl+C" : "⌘C";

/** Put text on the clipboard. False when the webview refuses. */
export async function copyText(text: string): Promise<boolean> {
  try {
    if (!navigator.clipboard?.writeText) return false;
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

/** Show "Copied" on a button for a moment, then its own label again. */
export function confirmCopied(button: HTMLButtonElement, ok: boolean): void {
  const label = button.dataset.label ?? button.textContent ?? "Copy";
  button.dataset.label = label;
  button.textContent = ok ? "Copied" : "Press " + copyShortcut();
  const timer = Number(button.dataset.timer);
  if (timer) clearTimeout(timer);
  button.dataset.timer = String(setTimeout(() => { button.textContent = label; delete button.dataset.timer; }, 1800));
}
