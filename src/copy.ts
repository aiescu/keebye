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

/** The first words of a dictation, enough to tell it from the others by ear. */
export function firstWords(text: string): string {
  const all = text.trim().replace(/\s+/g, " ");
  // Whole words, or as much as fits of one that is longer.
  const start = /^.{1,60}(?!\S)|^.{1,60}/u.exec(all)?.[0] ?? "";
  return start === all ? all : `${start}…`;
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
