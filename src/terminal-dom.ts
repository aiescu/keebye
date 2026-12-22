// Small builders shared by the parts of the Terminals window.

import { isWindows } from "./platform";

export const el = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;

export function make<K extends keyof HTMLElementTagNameMap>(tag: K, className = "", text = ""): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text) node.textContent = text;
  return node;
}

export function symbol(name: string): HTMLSpanElement {
  const icon = make("span", "glyph g-" + name);
  icon.setAttribute("aria-hidden", "true");
  return icon;
}

/** What a control is called, and the longer text that appears when one points at it. */
export function describe(node: HTMLElement, label: string, tip = label): void {
  if (node.getAttribute("aria-label") !== label) node.setAttribute("aria-label", label);
  if (node.dataset.tip !== tip) node.dataset.tip = tip;
}

export function iconButton(name: string, label: string, tip = label): HTMLButtonElement {
  const button = make("button", "icon-button");
  button.type = "button";
  button.append(symbol(name));
  describe(button, label, tip);
  return button;
}

export function textButton(label: string, className = "quiet"): HTMLButtonElement {
  const button = make("button", className, label);
  button.type = "button";
  return button;
}

/** Write only what changed, so a screen reader does not repeat itself. */
export function write(node: HTMLElement, text: string): void {
  if (node.textContent !== text) node.textContent = text;
}

/** "⌘⇧↩" on a Mac, "Ctrl+Shift+Enter" on Windows. */
export function keys(key: string, shift = false): string {
  return isWindows() ? "Ctrl+" + (shift ? "Shift+" : "") + key : (shift ? "⇧" : "") + "⌘" + (key === "Enter" ? "↩" : key);
}

/** Open a dialog. Its buttons marked `data-dismiss` and Escape close it. */
export function showDialog(dialog: HTMLDialogElement): void {
  if (!dialog.open) dialog.showModal();
}

export function wireDialog(dialog: HTMLDialogElement): void {
  for (const button of dialog.querySelectorAll<HTMLElement>("[data-dismiss]")) button.addEventListener("click", () => dialog.close());
  // A press that starts and ends beside the card closes it. A selection that ends there does not.
  let outside = false;
  dialog.addEventListener("pointerdown", event => { outside = event.target === dialog; });
  dialog.addEventListener("click", event => { if (outside && event.target === dialog) dialog.close(); });
}

/** A panel that hangs from a button. A click elsewhere or Escape closes it. */
export function popover(anchor: HTMLElement, panel: HTMLElement, closed: () => void): () => void {
  const place = () => {
    const from = anchor.getBoundingClientRect(), gap = 8;
    const width = panel.offsetWidth, height = panel.offsetHeight;
    const left = Math.max(gap, Math.min(from.right - width, window.innerWidth - width - gap));
    const top = Math.max(gap, Math.min(from.bottom + 4, window.innerHeight - height - gap));
    panel.style.left = left + "px";
    panel.style.top = top + "px";
  };
  const inside = (target: EventTarget | null) => target instanceof Node && (panel.contains(target) || anchor.contains(target));
  const outside = (event: Event) => { if (!inside(event.target)) close(false); };
  const key = (event: KeyboardEvent) => {
    if (event.key !== "Escape") return;
    event.preventDefault();
    event.stopPropagation();
    close(true);
  };
  const resized = new ResizeObserver(place);
  function close(back: boolean): void {
    if (!panel.isConnected) return;
    document.removeEventListener("pointerdown", outside, true);
    document.removeEventListener("focusin", outside, true);
    document.removeEventListener("keydown", key, true);
    window.removeEventListener("resize", place);
    resized.disconnect();
    panel.remove();
    anchor.setAttribute("aria-expanded", "false");
    closed();
    if (back) anchor.focus();
  }
  document.querySelector(".dashboard-shell")!.append(panel);
  anchor.setAttribute("aria-expanded", "true");
  place();
  resized.observe(panel);
  document.addEventListener("pointerdown", outside, true);
  document.addEventListener("focusin", outside, true);
  document.addEventListener("keydown", key, true);
  window.addEventListener("resize", place);
  return () => close(true);
}
