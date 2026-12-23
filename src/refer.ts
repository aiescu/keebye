// The invite dialog: "Get a free month" once the programme is live, and
// "Invite friends · Preview" while `referral_info` says it is a preview.
// `referral_info` may be missing on an older backend; then the sidebar entry is hidden, quietly. Nothing here
// sends invitations: the user copies the link and shares it themselves.

import { invoke } from "@tauri-apps/api/core";
import { confirmCopied, copyShortcut, copyText } from "./copy";

export interface ReferralInfo { link: string; invited: number; poc: boolean }

const byId = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;

function readInfo(value: unknown): ReferralInfo | null {
  const info = value as Partial<ReferralInfo> | null;
  if (!info || typeof info.link !== "string" || !/^https?:\/\//.test(info.link)) return null;
  return { link: info.link, invited: typeof info.invited === "number" && info.invited > 0 ? Math.floor(info.invited) : 0, poc: info.poc !== false };
}

export function wireRefer(): void {
  const open = byId<HTMLButtonElement>("refer-open");
  const dialog = byId("refer-dialog");
  const copy = byId<HTMLButtonElement>("refer-copy");
  const link = byId<HTMLInputElement>("refer-link");
  const main = document.querySelector<HTMLElement>("main.page")!;
  let info: ReferralInfo | null = null;
  let generation = 0;

  const render = () => {
    link.value = info?.link ?? "";
    copy.disabled = !info;
    byId("refer-preview").hidden = !info?.poc;
    // Preview links can be copied, but only a live program advertises rewards.
    const live = info !== null && !info.poc;
    const badge = document.createElement("span"); badge.className = "nav-preview"; badge.textContent = " · Preview";
    const label = live ? "Get a free month" : "Invite friends";
    // Written again only when it changes: a label that is pressed must stay in place.
    if (byId("refer-label").textContent !== label + (live ? "" : badge.textContent)) byId("refer-label").replaceChildren(...(live ? [label] : [label, badge]));
    byId("refer-title").textContent = live ? "Refer and earn" : "Invite friends";
    byId("refer-terms").hidden = !live;
    dialog.querySelector<HTMLElement>(".refer-steps")!.hidden = !live;
    if (live) dialog.setAttribute("aria-describedby", "refer-terms"); else dialog.removeAttribute("aria-describedby");
    byId("refer-invited").textContent = !info || info.invited === 0 ? ""
      : `${info.invited.toLocaleString()} ${info.invited === 1 ? "person has" : "people have"} joined with your link.`;
  };
  const refresh = async (): Promise<void> => {
    const request = ++generation;
    let next: ReferralInfo | null = null;
    try { next = readInfo(await invoke<unknown>("referral_info")); } catch { next = null; }
    if (request !== generation) return;
    info = next;
    open.hidden = info === null;
    render();
  };

  const focusables = () => [...dialog.querySelectorAll<HTMLElement>("button:not([disabled]), input")].filter(node => !node.hidden);
  const close = () => {
    if (dialog.hidden) return;
    dialog.hidden = true;
    document.body.dataset.modal = "false";
    main.inert = false;
    open.focus();
  };
  open.addEventListener("click", () => {
    dialog.hidden = false;
    document.body.dataset.modal = "true";
    // Everything behind the dialog is out of reach until it closes.
    main.inert = true;
    byId("refer-status").textContent = "";
    render();
    copy.focus();
    void refresh();
  });
  for (const node of dialog.querySelectorAll<HTMLElement>("[data-close]")) node.addEventListener("click", close);
  document.addEventListener("keydown", event => {
    if (dialog.hidden) return;
    if (event.key === "Escape") { event.preventDefault(); close(); return; }
    if (event.key !== "Tab") return;
    const nodes = focusables();
    if (nodes.length === 0) return;
    const first = nodes[0], last = nodes[nodes.length - 1];
    if (event.shiftKey && document.activeElement === first) { event.preventDefault(); last.focus(); }
    else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first.focus(); }
  });
  link.addEventListener("focus", () => link.select());
  copy.addEventListener("click", async () => {
    if (!info) return;
    const ok = await copyText(info.link);
    if (!ok) { link.focus(); link.select(); }
    byId("refer-status").textContent = ok ? "" : "Select the link and press " + copyShortcut() + " to copy it.";
    confirmCopied(copy, ok);
  });
  window.addEventListener("focus", () => { if (info === null) void refresh(); });
  void refresh();
}
