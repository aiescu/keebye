// The top bar's search: find a page, a setting or an integration by name and go to it.
// It searches what the page already shows (labels and their one-line
// descriptions), so there is no index to keep in step with the markup.

import { preventHeldActivation } from "./activation";
import { openPage } from "./dashboard";
import { isWindows } from "./custom-hotkey";

interface Entry { title: string; alias?: string; text: string; page: string; pageLabel: string; target: HTMLElement; category?: string }

const PAGES: Record<string, string> = { "panel-settings": "settings", "panel-integrations": "integrations", "panel-dictionary": "dictionary" };
const fold = (text: string) => text.normalize("NFD").replace(/\p{Diacritic}/gu, "").toLowerCase();

function entries(): Entry[] {
  const list: Entry[] = [];
  // The pages as the sidebar names them. They come first, before a setting of the same name.
  for (const node of document.querySelectorAll<HTMLElement>('.sidebar [role="tab"], #open-factory')) {
    const title = node.getAttribute("aria-label")!;
    // The Factory has a window of its own. Its entry stands in the sidebar of this one.
    if (node.id === "open-factory") list.push({ title, alias: "kee chat coding tasks agents review", text: "terminals claude code codex", page: "", pageLabel: "Own window", target: node });
    else if (node.id === "tab-invite") list.push({ title, text: "share recommend link message mail", page: "invite", pageLabel: "Page", target: document.getElementById("invite-text")! });
    else list.push({ title, text: "", page: node.id.slice(4), pageLabel: "Page", target: node });
  }
  // Only public destination names. Never index a draft, job or project.
  for (const label of document.querySelectorAll<HTMLLabelElement>("#draft-modes label")) {
    const radio = label.querySelector("input");
    const name = label.querySelector("strong")?.textContent;
    if (!radio || !name || label.hidden) continue;
    label.id ||= `search-destination-${radio.value}`;
    const title = name + " desktop draft";
    list.push({ title, text: fold(title + " assistant"), page: "factory", pageLabel: "Drafts", target: label });
  }
  const keys = isWindows() ? "right shift right ctrl" : "right option right command";
  list.push({ title: "Draft shortcut", alias: "factory shortcut", text: keys, page: "factory", pageLabel: "Drafts", target: document.getElementById("draft-quick")! });
  list.push({ title: "Your plan", text: "account billing payment price upgrade pro free offline", page: "account", pageLabel: "Account", target: document.getElementById("account-pass")! });
  const leave = document.getElementById("sign-out-ask")!;
  if (!leave.hidden) list.push({ title: "Sign out", alias: "log out", text: "", page: "account", pageLabel: "Account", target: leave });
  let counter = 0;
  for (const row of document.querySelectorAll<HTMLElement>(".set-row, .int-row, .group")) {
    const panel = row.closest<HTMLElement>("[role='tabpanel']");
    const page = panel ? PAGES[panel.id] : undefined;
    if (!page || !panel || row.hidden) continue;
    const titleNode = row.matches(".group") ? row.querySelector(".group-title") : row.querySelector("label, .set-label, .int-title");
    const title = titleNode?.textContent?.trim();
    if (!title) continue;
    if (!row.id) row.id = `search-target-${++counter}`;
    const section = row.closest<HTMLElement>(".int-section");
    const tab = document.querySelector<HTMLElement>(`[aria-controls="${panel.id}"]`);
    const alias = row.matches(".engine-row") ? "canary december 2026 canary dec 2026" : row.matches(".canary-source") ? "fixed language"
      : titleNode?.getAttribute("for") === "translate-english" ? "translation" : "";
    list.push({ title, alias, text: fold(row.querySelector(".hint")?.textContent ?? ""), page, pageLabel: tab?.getAttribute("aria-label") ?? page, target: row, category: section?.id });
  }
  return list;
}

// Recheck at activation. A tray change can hide a result while search is open.
function destination(target: HTMLElement): HTMLElement {
  if (target.id === "draft-quick" && target.hidden) return document.getElementById("draft-enabled")!;
  const panel = target.closest<HTMLElement>("#canary-options");
  if (!panel) return target;
  const source = document.getElementById("stt-language") as HTMLSelectElement;
  if (panel.hidden || source.disabled) return document.querySelector<HTMLElement>(".engine-row")!;
  return target.querySelector("#translate-english:disabled") ? source.closest<HTMLElement>(".set-row")! : target;
}

/** A short light on what was looked for. */
export function lightUp(target: HTMLElement): void {
  target.dataset.found = "true";
  setTimeout(() => { delete target.dataset.found; }, 1600);
}

export function wireSearch(): void {
  const input = document.getElementById("dashboard-search") as HTMLInputElement;
  const results = document.getElementById("search-results")!;
  let matches: Entry[] = [];
  let active = 0;

  const close = () => { results.hidden = true; input.setAttribute("aria-expanded", "false"); input.removeAttribute("aria-activedescendant"); };
  const go = (entry: Entry) => {
    input.value = "";
    close();
    if (!entry.page) return entry.target.click();
    if (entry.category) document.querySelector<HTMLButtonElement>(`.int-cat[aria-controls="${entry.category}"]`)?.click();
    const target = destination(entry.target);
    openPage(entry.page, target.id);
    // An open page is marked in the sidebar already.
    if (!target.matches('[role="tab"]')) lightUp(target);
  };
  const render = () => {
    results.replaceChildren(...matches.map((entry, index) => {
      const option = document.createElement("li");
      option.id = `search-option-${index}`;
      option.setAttribute("role", "option");
      option.setAttribute("aria-selected", String(index === active));
      const title = document.createElement("span"); title.textContent = entry.title;
      const where = document.createElement("span"); where.className = "search-where"; where.textContent = entry.pageLabel;
      option.append(title, where);
      option.addEventListener("mousedown", event => { event.preventDefault(); go(entry); });
      return option;
    }));
    if (matches.length === 0 && input.value.trim()) {
      const none = document.createElement("li"); none.className = "search-none"; none.textContent = "No setting by that name.";
      results.append(none);
    }
    results.hidden = !input.value.trim();
    input.setAttribute("aria-expanded", String(!results.hidden));
    if (matches.length) input.setAttribute("aria-activedescendant", `search-option-${active}`);
    else input.removeAttribute("aria-activedescendant");
  };
  input.addEventListener("input", () => {
    const query = fold(input.value.trim());
    const all = query ? entries() : [];
    // A named setting or its alias comes before a mention in another setting's hint.
    const named: Entry[] = [];
    const mentioned: Entry[] = [];
    for (const entry of all) {
      if (fold(entry.title).includes(query) || entry.alias?.includes(query)) named.push(entry);
      else if (entry.text.includes(query)) mentioned.push(entry);
    }
    matches = [...named, ...mentioned].slice(0, 7);
    active = 0;
    render();
  });
  input.addEventListener("keydown", event => {
    if (event.key === "Escape") { input.value = ""; close(); return; }
    if (results.hidden || !matches.length) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      active = (active + (event.key === "ArrowDown" ? 1 : matches.length - 1)) % matches.length;
      render();
    } else if (event.key === "Enter") {
      event.preventDefault();
      go(matches[active]);
      // The keyboard is on a button now, which Return would press while it is still down.
      document.addEventListener("keydown", preventHeldActivation, true);
      document.addEventListener("keyup", () => document.removeEventListener("keydown", preventHeldActivation, true), { capture: true, once: true });
    }
  });
  input.addEventListener("blur", close);
}
