// The top bar's search: find a setting or integration by name and go to it.
// It searches what the page already shows (labels and their one-line
// descriptions), so there is no index to keep in step with the markup.

import { openPage } from "./dashboard";

interface Entry { title: string; text: string; page: string; pageLabel: string; target: HTMLElement; category?: string }

const PAGES: Record<string, string> = { "panel-settings": "settings", "panel-integrations": "integrations", "panel-account": "account", "panel-dictionary": "dictionary" };
const fold = (text: string) => text.normalize("NFD").replace(/\p{Diacritic}/gu, "").toLowerCase();

function entries(): Entry[] {
  const list: Entry[] = [];
  let counter = 0;
  for (const row of document.querySelectorAll<HTMLElement>(".set-row, .int-row, .group")) {
    const panel = row.closest<HTMLElement>("[role='tabpanel']");
    const page = panel ? PAGES[panel.id] : undefined;
    if (!page || !panel) continue;
    const titleNode = row.matches(".group") ? row.querySelector(".group-title") : row.querySelector("label, .set-label, .int-title");
    const title = titleNode?.textContent?.trim();
    if (!title) continue;
    if (!row.id) row.id = `search-target-${++counter}`;
    const section = row.closest<HTMLElement>(".int-section");
    const tab = document.querySelector<HTMLElement>(`[aria-controls="${panel.id}"]`);
    list.push({ title, text: fold(`${title} ${row.querySelector(".hint")?.textContent ?? ""}`), page, pageLabel: tab?.getAttribute("aria-label") ?? page, target: row, category: section?.id });
  }
  return list;
}

export function wireSearch(): void {
  const input = document.getElementById("dashboard-search") as HTMLInputElement;
  const results = document.getElementById("search-results")!;
  let matches: Entry[] = [];
  let active = 0;

  const close = () => { results.hidden = true; input.setAttribute("aria-expanded", "false"); input.removeAttribute("aria-activedescendant"); };
  const go = (entry: Entry) => {
    if (entry.category) document.querySelector<HTMLButtonElement>(`.int-cat[aria-controls="${entry.category}"]`)?.click();
    openPage(entry.page, entry.target.id);
    entry.target.dataset.found = "true";
    setTimeout(() => { delete entry.target.dataset.found; }, 1600);
    input.value = ""; close();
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
    // Titles that match come before rows that only mention the words.
    matches = [...all.filter(entry => fold(entry.title).includes(query)), ...all.filter(entry => !fold(entry.title).includes(query) && entry.text.includes(query))].slice(0, 7);
    active = 0;
    render();
  });
  input.addEventListener("keydown", event => {
    if (event.key === "Escape") { input.value = ""; close(); return; }
    if (!matches.length) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      active = (active + (event.key === "ArrowDown" ? 1 : matches.length - 1)) % matches.length;
      render();
    } else if (event.key === "Enter") { event.preventDefault(); go(matches[active]); }
  });
  input.addEventListener("blur", close);
}
