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

/** The text that appears when one points at `node` (hover.ts). A long path keeps its end, which tells folders apart. */
export function hover(node: HTMLElement, text: string): void {
  const short = text.length <= 90 ? text : /^(\/|\w:\\)/.test(text) ? "…" + text.slice(-89) : text.slice(0, 89) + "…";
  if (node.dataset.hover !== short) node.dataset.hover = short;
}

/** What a control is called, and what its hover text says. */
export function describe(node: HTMLElement, label: string, text = label): void {
  if (node.getAttribute("aria-label") !== label) node.setAttribute("aria-label", label);
  hover(node, text);
}

export function iconButton(name: string, label: string, text = label): HTMLButtonElement {
  const button = make("button", "icon-button");
  button.type = "button";
  button.append(symbol(name));
  describe(button, label, text);
  return button;
}

export function textButton(label: string, className = "quiet"): HTMLButtonElement {
  const button = make("button", className, label);
  button.type = "button";
  return button;
}

export { write } from "./activation";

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
export function popover(anchor: HTMLElement, panel: HTMLElement, closed: () => void, above = false): () => void {
  const place = () => {
    const from = anchor.getBoundingClientRect(), gap = 8;
    const width = panel.offsetWidth, height = panel.offsetHeight;
    // It ends where its button ends, unless that would put it over what is beside its own part of the window.
    const start = anchor.closest("section")?.getBoundingClientRect().left ?? 0;
    const left = Math.max(gap, Math.min(from.right - width < start ? from.left : from.right - width, window.innerWidth - width - gap));
    const top = above ? Math.max(gap, from.top - height - gap) : Math.max(gap, Math.min(from.bottom + 4, window.innerHeight - height - gap));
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

/** `checked` makes it a choice that is on or off. */
export interface MenuItem { label: string; hover: string; run(): void; checked?: boolean; disabled?: boolean }

/** A menu that hangs from a button, with sentences under its lines. A choice closes it. */
export function popMenu(anchor: HTMLElement, label: string, items: MenuItem[], foot: string[], closed: () => void): () => void {
  const menu = make("div", "term-popover pane-menu"), box = make("div");
  box.setAttribute("role", "menu");
  box.setAttribute("aria-label", label);
  for (const { label, hover: text, run, checked, disabled = false } of items) {
    const item = textButton(label, "menu-item");
    item.setAttribute("role", checked === undefined ? "menuitem" : "menuitemcheckbox");
    if (checked !== undefined) item.setAttribute("aria-checked", String(checked));
    if (checked) item.append(symbol("check"));
    hover(item, text);
    item.disabled = disabled;
    item.onclick = () => { close(); run(); };
    box.append(item);
  }
  menu.append(box, ...foot.map(text => make("p", "menu-path", text)));
  const able = () => [...box.querySelectorAll<HTMLButtonElement>("button:not(:disabled)")];
  menu.addEventListener("keydown", event => {
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    if (!step) return;
    event.preventDefault();
    const all = able();
    all[(all.indexOf(document.activeElement as HTMLButtonElement) + step + all.length) % all.length].focus();
  });
  const close = popover(anchor, menu, closed);
  able()[0]?.focus();
  return close;
}
