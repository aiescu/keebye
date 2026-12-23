// The Terminals window: up to nine terminals side by side. The programs run in
// the app and outlive this window. This page shows them and passes on keys.

import { emit, listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { openUrl } from "@tauri-apps/plugin-opener";
import { calls, type Agents } from "./terminal-calls";
import { describe, el, hover, keys, make, popover, showDialog, symbol, wireDialog, write } from "./terminal-dom";
import { gridFor, layoutChoices, MOST, neighbour, roomFor, visibleRange, type Direction, type Place } from "./terminal-layout";
import { installed, usual, wireNewSheet, type Offer, type Wish } from "./terminal-new";
import { agentIcon, Pane, type PaneOwner } from "./terminal-pane";
import { openPlanPanel, type PlanPanel } from "./terminal-plan";
import { wireQuitDialog } from "./terminal-quit";
import { wireSendSheet } from "./terminal-send";
import { AGENTS, clock, handover, NO_PLAN, placeName, planned, summary, type Agent, type Status, type Terminal } from "./terminal-state";
import { inTurn, type Output } from "./terminal-view";
import { isWindows } from "./platform";
import { uiError } from "./ui-error";
import { preventHeldActivation } from "./activation";
import { afterPress, released } from "./press";
import { wireHover } from "./hover";
import { wireThemeChange } from "./motion";
import { wireVoiceLine } from "./voice-line";

const READER = "keebye.terminals.screen-reader", TOLD = "keebye.terminals.told";
const remember = (key: string, value: string) => { try { localStorage.setItem(key, value); } catch { /* Asked again next time. */ } };
const recall = (key: string) => { try { return localStorage.getItem(key); } catch { return null; } };

const panes: Pane[] = [];
/** The pane that has, or last had, the keyboard. */
let current: Pane | null = null;
/** The pane whose terminal has the keyboard now. Dictated words go there. */
let typing: Pane | null = null;
/** How many panes the person wants to see at once. 0 means all. */
let shown = 0;
let before = 0;
let range: [start: number, end: number] = [0, 0];
let places: Place[] = [];
let opening = 0;
let listed = false;
let offer: Offer | null = null;
let plan: { pane: Pane; panel: PlanPanel } | null = null;
let closeMenu: (() => void) | null = null;
const nobody: Agents = { claude: false, codex: false, blocked: null };
const offered = (): Offer => offer ?? { agents: nobody, projects: [] };
/** A phone-sized window shows one terminal whatever was chosen. */
const atOnce = () => Math.min(shown || MOST, roomFor(window.innerWidth, window.innerHeight));

/** Said once. After that a click on a link is only a click. */
let hinted = false;

// --- What the panes ask of the window ----------------------------------------

const tellFocus = inTurn<string | null>(id => calls.focus(id), (_, last) => last);

const owner: PaneOwner = {
  entered(pane) { if (current !== pane) { current = pane; layout(); } },
  keyboard(pane, on) {
    typing = on ? pane : null;
    voice.refresh();
    tellFocus(on ? pane.terminal?.id ?? null : null);
  },
  enlarge: pane => enlarge(pane),
  openPlan: pane => togglePlan(pane),
  openMenu: (pane, anchor) => openMenu(pane, anchor),
  close: pane => void close(pane),
  restart: pane => void restart(pane),
  openLink(url) { void openUrl(url).catch(() => notice("Could not open the link.")); },
  hintLink() {
    if (!hinted) notice(`To open a link, hold ${isWindows() ? "Ctrl" : "⌘"} and click it.`, true);
    hinted = true;
  },
  failed(error) { notice(uiError(error)); },
};

function addPane(agent: Agent, name: string): Pane {
  const pane = new Pane(agent, name, { fontSize: 13, screenReader: recall(READER) === "on" }, owner);
  panes.push(pane);
  el("term-grid").append(pane.root);
  return pane;
}

function removePane(pane: Pane): void {
  const index = panes.indexOf(pane);
  if (index < 0) return;
  if (plan?.pane === pane) plan.panel.close();
  closeMenu?.();
  const held = pane.root.contains(document.activeElement);
  panes.splice(index, 1);
  pane.dispose();
  tabs.get(pane)?.remove();
  tabs.delete(pane);
  if (current === pane) current = panes[Math.min(index, panes.length - 1)] ?? null;
  if (shown >= panes.length) shown = 0;
  layout();
  if (held) (current ? current.focus() : el(el("term-empty").hidden ? "new-open" : "empty-open").focus());
}

// --- The grid ----------------------------------------------------------------

function layout(): void {
  const limit = atOnce(), index = current ? panes.indexOf(current) : 0;
  range = visibleRange(panes.length, limit, index);
  const grid = gridFor(range[1] - range[0]), box = el("term-grid");
  places = grid.places;
  box.style.gridTemplateColumns = `repeat(${grid.cols}, minmax(0, 1fr))`;
  box.style.gridTemplateRows = `repeat(${grid.rows}, minmax(0, 1fr))`;
  const visible = range[1] - range[0];
  panes.forEach((pane, i) => {
    const on = i >= range[0] && i < range[1];
    pane.place(on ? places[i - range[0]] : null);
    pane.setCurrent(pane === current && visible > 1);
    pane.setEnlarged(shown === 1);
    pane.enlargeButton.hidden = panes.length < 2 || roomFor(window.innerWidth, window.innerHeight) === 1;
    if (on) pane.view.setFontSize(visible > 4 ? 12 : 13);
  });
  spareCell(grid.cols, visible);
  drawStrip(visible < panes.length);
  drawChoices();
  drawBar();
}

const spare = make("button", "pane-spare");
spare.type = "button";
spare.append(symbol("add"), make("span", "", "New terminal"));
describe(spare, "New terminal", `Open Claude Code, Codex or a shell (${keys("T")})`);
spare.onclick = () => sheet.show();

/** Five panes in a grid of six leave a hole, which offers the next one. */
function spareCell(cols: number, visible: number): void {
  const free = places.length - visible;
  if (free <= 0 || visible < 1 || panes.length >= MOST) return spare.remove();
  const first = places[visible];
  spare.style.gridArea = `${first.row + 1} / ${first.col + 1} / span 1 / span ${Math.min(free, cols - first.col)}`;
  if (!spare.isConnected) el("term-grid").append(spare);
}

/** Show one pane alone, or all as before. */
function enlarge(pane: Pane): void {
  if (panes.length < 2) return;
  if (shown === 1) shown = before;
  else { before = shown; shown = 1; }
  current = pane;
  layout();
  pane.focus();
}

function show(pane: Pane): void {
  current = pane;
  layout();
  pane.focus();
}

const tabs = new Map<Pane, HTMLButtonElement>();
/** The terminal whose tab was last brought into view. */
let followed: Pane | null = null;

/** With some terminals out of sight, a strip leads to each of them. */
function drawStrip(on: boolean): void {
  const strip = el("term-strip");
  strip.hidden = !on;
  if (!on) return;
  panes.forEach((pane, i) => {
    let tab = tabs.get(pane);
    if (!tab) {
      tab = make("button", "term-tab");
      tab.type = "button";
      tab.append(agentIcon(pane.agent), make("span", "term-tab-name"), make("span", "term-dot"));
      tab.onclick = () => show(pane);
      tabs.set(pane, tab);
    }
    if (strip.children[i] !== tab) strip.insertBefore(tab, strip.children[i] ?? null);
    const name = pane.terminal ? placeName(pane.terminal) : "Starting";
    write(tab.querySelector<HTMLElement>(".term-tab-name")!, name);
    tab.querySelector<HTMLElement>(".term-dot")!.dataset.status = pane.status;
    const label = pane.root.getAttribute("aria-label")!, work = pane.work;
    describe(tab, label, `${label}${work && ". " + work} (${keys(String(i + 1))})`);
    if (pane === current) tab.setAttribute("aria-current", "true");
    else tab.removeAttribute("aria-current");
    tab.toggleAttribute("data-visible", i >= range[0] && i < range[1]);
  });
  // Only when it changes: someone may have scrolled the strip to press another tab.
  if (followed !== current) tabs.get((followed = current)!)?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
}

/** Small pictures of the layouts that would change something. */
function drawChoices(): void {
  const box = el("term-layout"), room = Math.min(panes.length, roomFor(window.innerWidth, window.innerHeight));
  const choices = room > 1 ? [...layoutChoices(room), 0] : [];
  box.hidden = choices.length < 2;
  const drawn = choices.join() + "/" + room;
  if (box.dataset.drawn !== drawn) {
    box.dataset.drawn = drawn;
    box.replaceChildren(...choices.map(n => choice(n, room)));
  }
  const chosen = choices.includes(shown) ? shown : 0;
  for (const button of box.children as Iterable<HTMLElement> & HTMLCollection) {
    const on = Number((button as HTMLElement).dataset.shown) === chosen;
    button.setAttribute("aria-checked", String(on));
    (button as HTMLElement).tabIndex = on ? 0 : -1;
  }
}

function choice(n: number, room: number): HTMLButtonElement {
  const button = make("button", "layout-choice"), grid = gridFor(n || room), picture = make("span", "layout-picture");
  button.type = "button";
  button.dataset.shown = String(n);
  button.setAttribute("role", "radio");
  describe(button, n ? `Show ${n} at once` : room === panes.length ? "Show all" : "Show as many as fit");
  picture.style.gridTemplateColumns = `repeat(${grid.cols}, 1fr)`;
  for (const place of grid.places.slice(0, n || room)) {
    const cell = make("i");
    cell.style.gridArea = `${place.row + 1} / ${place.col + 1} / span ${place.rows}`;
    picture.append(cell);
  }
  button.append(picture);
  button.onclick = () => { shown = n; layout(); };
  return button;
}

el("term-layout").addEventListener("keydown", event => {
  const step = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[event.key];
  if (!step) return;
  event.preventDefault();
  const buttons = [...el("term-layout").querySelectorAll("button")];
  const next = buttons[(buttons.indexOf(document.activeElement as HTMLButtonElement) + step + buttons.length) % buttons.length];
  next.click();
  next.focus();
});

// --- The bar -----------------------------------------------------------------

const statuses = (): Status[] => panes.filter(p => p.agent !== "shell" || p.status === "ended").map(p => p.status).filter((s): s is Status => s !== "starting");
const needy = () => panes.filter(pane => pane.status === "needs");

function drawBar(): void {
  const waiting = needy(), button = el<HTMLButtonElement>("term-needs");
  write(el("term-summary"), summary(statuses(), panes.length));
  const held = document.activeElement === button;
  button.hidden = !waiting.length;
  write(button, waiting.length === 1 ? "1 needs you" : waiting.length + " need you");
  voice.refresh();
  el("send-open").hidden = panes.filter(pane => pane.agent !== "shell").length < 2;
  const full = panes.length >= MOST;
  el<HTMLButtonElement>("new-open").disabled = full;
  el("new-open").hidden = !panes.length && !!offered().agents.blocked;
  hover(el("new-open"), full ? `${MOST} terminals are open, which is the most at once` : `Open Claude Code, Codex or a shell (${keys("T")})`);
  // Not into the terminal: a Return meant for the button would send what stands in its prompt.
  if (held && button.hidden) barStart().focus();
  drawEmpty();
}

/** Where the keyboard enters the bar. With nine terminals open there is no new one to open. */
const barStart = () => ["new-open", "send-open", "window-close"].map(id => el<HTMLButtonElement>(id)).find(button => !button.disabled && !button.hidden)!;

/** From one pane that waits for an answer to the next. */
function nextNeedy(): void {
  const waiting = needy();
  const next = waiting.find(pane => panes.indexOf(pane) > (current ? panes.indexOf(current) : -1)) ?? waiting[0];
  if (next) show(next);
}

/** What `factory_terminals.rs` answers a free account. */
const NEEDS_PRO = "Terminals need Keebye Pro.";
const ABOUT = "Open up to nine terminals, each in its own project. They keep running when you close this window.";

function drawEmpty(): void {
  const empty = listed && offer !== null && !panes.length;
  el("term-empty").hidden = !empty;
  el("term-grid").hidden = !panes.length;
  if (!empty) return;
  const { agents } = offered(), first = usual(offered()), none = !agents.claude && !agents.codex, pro = agents.blocked === NEEDS_PRO;
  const start = el<HTMLButtonElement>("empty-open"), more = el<HTMLButtonElement>("empty-more");
  write(el("empty-title"), pro ? "Terminals are part of Pro" : agents.blocked ? "Terminals are not ready yet" : none ? "No coding agent found" : "Put your agents side by side");
  write(el("empty-text"), pro ? ABOUT : agents.blocked ?? (none
    ? "Keebye found neither Claude Code nor Codex on this computer. Install one and check again, or open a plain shell."
    : ABOUT));
  const agent = AGENTS[first.agent];
  write(start, pro ? "See plans" : agents.blocked ? "Open Keebye" : none ? "Check again" : first.project ? `Open ${agent} in ${first.project.name}` : `Choose a folder for ${agent}`);
  write(more, agents.blocked ? "Check again" : none ? "Open a shell" : "Choose agent and project");
}

const openKeebye = () => void emit("open-settings").catch(() => notice("Open Keebye from the menu bar or tray."));

async function emptyStart(): Promise<void> {
  const { agents } = offered();
  if (agents.blocked === NEEDS_PRO) return calls.plans().catch(error => notice(`Could not open Pro: ${uiError(error)}`));
  if (agents.blocked) return openKeebye();
  if (!agents.claude && !agents.codex) return loadOffer();
  const { agent, project } = usual(offered());
  const picked = agent === "shell" || project ? project : await calls.chooseProject().catch(error => { notice(uiError(error)); return null; });
  if (agent !== "shell" && !picked) return;
  // One click never gives more access than the agent's own default.
  await openOne({ agent, project: picked?.id ?? "", projectName: picked?.name ?? "", access: "ask", prompt: "", plan: NO_PLAN });
}

async function emptyMore(): Promise<void> {
  const { agents } = offered();
  if (agents.blocked) return loadOffer();
  if (agents.claude || agents.codex) return sheet.show();
  await openOne({ agent: "shell", project: "", projectName: "", access: "ask", prompt: "", plan: NO_PLAN });
}

async function openOne(wish: Wish): Promise<void> {
  const problem = await open(wish, 1);
  if (problem) notice(problem);
}

let noticeTimer: ReturnType<typeof setTimeout> | undefined;
/** A sentence at the bottom. It stays until it is read when it asks for something, and leaves by itself when it only confirms. */
function notice(text: string, brief = false): void {
  clearTimeout(noticeTimer);
  write(el("term-notice-text"), text);
  el("term-notice").hidden = false;
  if (brief) noticeTimer = setTimeout(() => { el("term-notice").hidden = true; }, 4000);
}

// --- Opening, starting again, closing ----------------------------------------

/**
 * Open `count` terminals and answer with a sentence if that did not work. All
 * panes take their place first, so each program starts with its final size.
 */
async function open(wish: Wish, count: number): Promise<string> {
  opening++;
  const made = Array.from({ length: count }, () => addPane(wish.agent, wish.projectName || "Home folder"));
  current = made[0];
  layout();
  for (const pane of made) pane.view.fit();
  let done = 0, problem = "", quiet = "";
  try {
    for (const pane of made) {
      const gone = () => !panes.includes(pane);
      if (gone()) { done++; continue; }
      // A pane on another page has no size yet. It takes the one beside it.
      const size = pane.root.hidden ? current!.view.size : pane.view.size;
      const terminal = await calls.open({ agent: wish.agent, project: wish.project, access: wish.access, ...(wish.prompt ? { prompt: wish.prompt } : {}), ...size });
      // Someone closed it while it was starting.
      if (gone()) { await calls.close(terminal.id); done++; continue; }
      pane.view.started(size);
      pane.update(terminal);
      done++;
      await pane.attach(true);
      if (planned(wish.plan)) await calls.plan(terminal.id, wish.plan).then(answer => pane.update(answer))
        .catch(() => { quiet = "The terminal is open, but autonomous mode could not be switched on. Try it from the terminal."; });
    }
  } catch (error) {
    problem = (done ? `${done} of ${count} opened. ` : "") + uiError(error);
    for (const pane of made.slice(done)) removePane(pane);
  }
  opening--;
  if (quiet) notice(quiet);
  layout();
  // The sheet gives the focus back to the button that opened it, so this waits until it has closed.
  if (!problem) requestAnimationFrame(() => { if (made[0].root.isConnected) made[0].focus(); });
  void refreshList();
  return problem;
}

async function restart(pane: Pane): Promise<void> {
  const { id } = pane.terminal!;
  try {
    pane.order.pause();
    const size = pane.view.size;
    const terminal = await calls.restart(id, size);
    pane.view.started(size);
    pane.view.clear();
    pane.update(terminal);
    await pane.attach(true);
    pane.view.fit();
    pane.focus();
  } catch (error) { notice(uiError(error)); }
}

async function close(pane: Pane): Promise<void> {
  pane.closing = true;
  try {
    if (pane.terminal) await calls.close(pane.terminal.id);
    removePane(pane);
  } catch (error) { pane.closing = false; notice(uiError(error)); }
}

// --- Panels that hang from a pane ---------------------------------------------

function togglePlan(pane: Pane): void {
  if (plan) {
    const same = plan.pane === pane;
    plan.panel.close();
    if (same) return;
  }
  if (!pane.terminal) return;
  const other = pane.agent === "claude" ? "codex" : "claude";
  plan = { pane, panel: openPlanPanel(pane, {
    saved: terminal => pane.update(terminal),
    closed: () => { plan = null; },
    notSaved: () => notice("Could not change autonomous mode. Try again."),
    other: installed(offered(), other) && panes.length < MOST ? other : null,
    handOver: from => {
      const { id, project, access, prompt } = from.terminal!;
      plan?.panel.close();
      // Once the other agent is at it, this one must not go on with the same work at its reset.
      sheet.show({ agent: other, folder: project, access, prompt: handover(prompt) }, () => {
        if (panes.includes(from)) void calls.plan(id, NO_PLAN).then(answer => from.update(answer), error => notice(uiError(error)));
      });
    },
  }) };
}

function openMenu(pane: Pane, anchor: HTMLElement): void {
  if (closeMenu) return closeMenu();
  const { terminal } = pane;
  if (!terminal) return;
  const menu = make("div", "term-popover pane-menu"), items = make("div");
  items.setAttribute("role", "menu");
  items.setAttribute("aria-label", "More for this terminal");
  const add = (label: string, run: () => void, checked?: boolean) => {
    const item = make("button", "menu-item", label);
    item.type = "button";
    item.setAttribute("role", checked === undefined ? "menuitem" : "menuitemcheckbox");
    if (checked !== undefined) { item.setAttribute("aria-checked", String(checked)); if (checked) item.append(symbol("check")); }
    item.onclick = () => { closeMenu?.(); run(); };
    items.append(item);
    return item;
  };
  const again = add("Open another like this", () => {
    const project = offered().projects.find(p => p.detail === terminal.project);
    if (terminal.project && !project) return sheet.show({ agent: terminal.agent, folder: terminal.project, access: terminal.access, prompt: "" });
    void openOne({ agent: terminal.agent, project: project?.id ?? "", projectName: terminal.projectName, access: terminal.access, prompt: "", plan: NO_PLAN });
  });
  hover(again, "Same agent, project and access");
  (again as HTMLButtonElement).disabled = panes.length >= MOST;
  // Off unless asked for: it makes every line of output slower, and a page cannot tell whether a screen reader runs.
  const reads = recall(READER) === "on";
  hover(add("Read output to a screen reader", () => {
    remember(READER, reads ? "off" : "on");
    for (const each of panes) each.view.setScreenReader(!reads);
  }, reads), "For all terminals. Makes long output a little slower.");
  menu.append(items, make("p", "menu-path", terminal.project || "Your home folder"), make("p", "menu-path", "F6 moves the keyboard out of the terminal."));
  menu.addEventListener("keydown", event => {
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    if (!step) return;
    event.preventDefault();
    const all = [...items.querySelectorAll<HTMLButtonElement>("button:not(:disabled)")];
    all[(all.indexOf(document.activeElement as HTMLButtonElement) + step + all.length) % all.length].focus();
  });
  closeMenu = popover(anchor, menu, () => { closeMenu = null; });
  items.querySelector<HTMLButtonElement>("button:not(:disabled)")?.focus();
}

// --- What the app says --------------------------------------------------------

/** WebKit can run this file before the style sheet is there. A terminal made then would keep black, grey and the wrong font. */
const styled = document.readyState === "complete" ? Promise.resolve() : new Promise(done => window.addEventListener("load", done, { once: true }));

let asked = false, reading = false;
/** Read the list again. Several asks while one is under way become one more. */
async function refreshList(): Promise<void> {
  asked = true;
  // A terminal that is being opened would appear twice.
  if (reading || opening) return;
  reading = true;
  await styled;
  while (asked) {
    asked = false;
    try {
      let list = await calls.list();
      // The click that ended may have opened or closed one.
      if (await released()) list = await calls.list();
      if (opening) { asked = true; break; }
      take(list);
    } catch (error) { notice(uiError(error)); }
    listed = true;
  }
  reading = false;
  drawBar();
}

function take(list: Terminal[]): void {
  const ids = new Set(list.map(terminal => terminal.id));
  for (const pane of panes.filter(p => p.terminal && !ids.has(p.terminal.id))) removePane(pane);
  const added: Pane[] = [];
  for (const terminal of list) {
    const known = panes.find(pane => pane.terminal?.id === terminal.id);
    if (known) { known.update(terminal); continue; }
    const pane = addPane(terminal.agent, placeName(terminal));
    pane.update(terminal);
    current ??= pane;
    added.push(pane);
  }
  if (added.length) layout();
  for (const pane of added) {
    // Old output is drawn at the width it was made for, or an agent's frames fall apart.
    pane.view.fit();
    void pane.attach(false).then(() => { calls.resize(pane.terminal!.id, pane.view.size).catch(() => {}); });
  }
  tick();
}

async function loadOffer(): Promise<void> {
  const [agents, projects] = await Promise.all([
    calls.agents().catch(error => ({ ...nobody, blocked: uiError(error) })),
    calls.projects().catch(() => offered().projects),
  ]);
  offer = { agents, projects };
  drawBar();
  sheet.refresh();
}

const said = new Map<Pane, string>();
/** Once a second: times, chips and the words above. Everything writes only what changed. */
function tick(): void {
  const now = Date.now();
  for (const pane of panes) {
    pane.refresh(now);
    const status = pane.status, last = said.get(pane);
    said.set(pane, status);
    if (last && last !== status && ["needs", "ended", "finished"].includes(status)) write(el("term-announce"), pane.root.getAttribute("aria-label")!);
  }
  for (const pane of said.keys()) if (!panes.includes(pane)) said.delete(pane);
  if (!el("term-strip").hidden) drawStrip(true);
  drawBar();
  plan?.panel.update();
  sender.refresh();
}

// --- Keys --------------------------------------------------------------------

const ARROWS: Record<string, Direction> = { ArrowLeft: "left", ArrowRight: "right", ArrowUp: "up", ArrowDown: "down" };

function move(direction: Direction): void {
  if (!current) return;
  const index = panes.indexOf(current), next = range[0] + neighbour(places.slice(0, range[1] - range[0]), index - range[0], direction);
  // At the edge of a page the neighbour is on the next one.
  const target = next !== index ? next : range[1] - range[0] < panes.length ? index + (direction === "left" || direction === "up" ? -1 : 1) : index;
  if (panes[target]) show(panes[target]);
}

/** Terminal, its header, the bar, and back: the way out for someone without a mouse, since Tab belongs to the program. */
function cycle(back: boolean): void {
  const stops = [() => current?.focus(), () => current?.focusHeader(), () => barStart().focus()];
  const at = el("term-bar").contains(document.activeElement) ? 2 : current?.view.focused ? 0 : current?.root.contains(document.activeElement) ? 1 : 2;
  stops[(at + (back ? 2 : 1)) % 3]();
}

function shortcut(event: KeyboardEvent): (() => void) | null {
  if (event.key === "F6" && !event.ctrlKey && !event.metaKey && !event.altKey) return () => cycle(event.shiftKey);
  if (!(isWindows() ? event.ctrlKey && !event.metaKey : event.metaKey && !event.ctrlKey) || event.altKey) return null;
  if (event.shiftKey) {
    if (event.key === "Enter") return () => { if (current) enlarge(current); };
    return ARROWS[event.key] ? () => move(ARROWS[event.key]) : null;
  }
  if (event.key.toLowerCase() === "t") return () => { if (!el<HTMLButtonElement>("new-open").disabled && !el("new-open").hidden) sheet.show(); };
  // The key, not the character: on a French keyboard the digits need Shift.
  const digit = /^Digit([1-9])$/.exec(event.code)?.[1];
  return digit ? () => { const pane = panes[Number(digit) - 1]; if (pane) show(pane); } : null;
}

window.addEventListener("keydown", event => {
  if (document.querySelector("dialog[open]")) return;
  const run = shortcut(event);
  if (!run) return;
  event.preventDefault();
  event.stopPropagation();
  if (!event.repeat || ARROWS[event.key]) run();
}, true);

// --- The window ---------------------------------------------------------------

function wireWindow(): void {
  const maximize = el("window-maximize");
  const sync = async () => {
    try {
      const on = await getCurrentWindow().isMaximized();
      document.body.dataset.maximized = String(on);
      describe(maximize, on ? "Restore window size" : "Maximize window", on ? "Make this window smaller again" : "Make this window fill the screen");
    } catch { /* The frame keeps its corners. */ }
  };
  const leave = () => {
    if (recall(TOLD) || !panes.some(pane => pane.terminal?.running)) return void getCurrentWindow().close().catch(() => notice("Could not close the window. Try again."));
    showDialog(el<HTMLDialogElement>("leave-dialog"));
  };
  const actions = { "window-close": leave, "window-minimize": () => void getCurrentWindow().minimize().catch(() => {}), "window-maximize": () => void getCurrentWindow().toggleMaximize().then(sync).catch(() => {}) };
  for (const [id, run] of Object.entries(actions)) {
    el(id).addEventListener("mousedown", event => event.preventDefault());
    el(id).addEventListener("click", run);
  }
  wireDialog(el<HTMLDialogElement>("leave-dialog"));
  el("leave-form").addEventListener("submit", event => { event.preventDefault(); remember(TOLD, "yes"); void getCurrentWindow().close().catch(() => {}); });
  const focused = (on: boolean) => { document.body.dataset.windowFocused = String(on); };
  focused(document.hasFocus());
  window.addEventListener("focus", () => { focused(true); void loadOffer(); void refreshList(); });
  window.addEventListener("blur", () => focused(false));
  try { void getCurrentWindow().onResized(() => void sync()).catch(() => {}); } catch { /* Not in a Tauri window. */ }
  void sync();
}

let resizing = 0;
window.addEventListener("resize", () => { cancelAnimationFrame(resizing); followed = null; resizing = requestAnimationFrame(layout); });
matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => requestAnimationFrame(() => { for (const pane of panes) pane.view.restyle(); }));

const sheet = wireNewSheet(offered, () => MOST - panes.length, open);
const sender = wireSendSheet(() => panes, text => notice(text, true));
const voice = wireVoiceLine(el("voice-line"), () => typing && panes.includes(typing) && typing.terminal?.running ? AGENTS[typing.agent] : null, openKeebye);
const askToQuit = wireQuitDialog(() => notice("Could not quit Keebye. Choose Quit Keebye again."));
el("new-open").onclick = () => { sheet.show(); void loadOffer(); };
el("new-open").addEventListener("keydown", preventHeldActivation);
el("send-open").onclick = () => sender.show();
el("term-needs").onclick = nextNeedy;
el("empty-open").onclick = () => void emptyStart();
el("empty-more").onclick = () => void emptyMore();
el("term-notice-close").onclick = () => { el("term-notice").hidden = true; };
write(el("empty-waiting"), "Waiting until " + clock(new Date(2026, 0, 1, 3, 45).getTime(), new Date(2026, 0, 1).getTime()));
wireWindow();
wireHover();
wireThemeChange();

async function start(): Promise<void> {
  // Listen before the first list, so nothing falls between them.
  await Promise.all([
    listen<Output>("terminal-output", ({ payload }) => panes.find(pane => pane.terminal?.id === payload.id)?.order.take(payload)),
    listen("terminals-changed", () => void refreshList()),
    listen("terminals-quit", () => void askToQuit()),
  ]).catch(() => notice("Keebye could not connect to the app. Reopen this window to retry."));
  void askToQuit();
  // The page before this one may have closed with the keyboard in a terminal.
  tellFocus(null);
  await Promise.all([refreshList(), loadOffer()]);
  // Someone who closed the window with a key was not told that the terminals go on.
  if (panes.some(pane => pane.terminal?.running) && !recall(TOLD)) {
    remember(TOLD, "yes");
    notice("These terminals kept running while the window was closed. Quitting Keebye ends them.");
  }
  current?.focus();
  setInterval(() => afterPress(tick), 1000);
}
void start();
