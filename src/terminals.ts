// The Factory: a list of every run and its panes side by side, up to nine
// terminals and the tasks in the background. The programs run in the app and
// outlive this window. This page shows them and passes on keys.

import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { openUrl } from "@tauri-apps/plugin-opener";
import { calls, type Agents, type Size } from "./terminal-calls";
import { describe, el, hover, keys, make, popover, showDialog, symbol, wireDialog, write } from "./terminal-dom";
import { besides, gridFor, layoutChoices, MOST, neighbour, roomFor, visibleRange, type Direction, type Place } from "./terminal-layout";
import { wireEmpty } from "./terminal-empty";
import { installed, wireNewSheet, type Offer, type Wish } from "./terminal-new";
import { Pane, type PaneOwner } from "./terminal-pane";
import { openPlanPanel, type PlanPanel } from "./terminal-plan";
import { wireQuitDialog } from "./terminal-quit";
import { crewFrom, doers, type Member } from "./crew";
import { openReport, wireShelf } from "./shelf";
import { wireOpenRuns } from "./open-runs";
import { wireSendSheet } from "./terminal-send";
import { AGENTS, handover, NO_PLAN, placeName, planned, workerName, type Agent, type Terminal } from "./terminal-state";
import { inTurn, type Output } from "./terminal-view";
import { isWindows } from "./platform";
import { uiError } from "./ui-error";
import { preventHeldActivation } from "./activation";
import { afterPress, released } from "./press";
import { wireHover } from "./hover";
import { wireThemeChange } from "./motion";
import { wireList } from "./room-list";
import { crewStates, needing, overview, report, terminalRun, type News, type Run, type RunState } from "./room-state";
import { wireAccount } from "./room-account";
import { TaskPane } from "./task-pane";
import { createTasks, DRAFT, type Job } from "./tasks";
import { enter, leave as goBack, stay } from "./stage";
import { readTalk } from "./talk-key";
import { wireVoiceLine } from "./voice-line";

const READER = "keebye.terminals.screen-reader", TOLD = "keebye.terminals.told";
/** The pane in use, `shown` and `before`, for the next page. Ids are never used twice, so an old one matches nothing. */
const VIEW = "keebye.terminals.view";
/** The tasks that have a pane, and the finished ones whose pane was closed. */
const OPEN = "keebye.factory.tasks", SEEN = "keebye.factory.seen";
const remember = (key: string, value: string) => { try { localStorage.setItem(key, value); } catch { /* Asked again next time. */ } };
const recall = (key: string) => { try { return localStorage.getItem(key); } catch { return null; } };

type Tile = Pane | TaskPane;
const panes: Pane[] = [], taskPanes: TaskPane[] = [];
/** Everything in the grid, in its order. */
const tiles = (): Tile[] => [...panes, ...taskPanes];
/** The key of its row in the list. */
const keyOf = (tile: Tile | null): string | null => tile instanceof TaskPane ? tile.key : tile?.terminal ? "terminal:" + tile.terminal.id : null;
/** What the list shows now. */
let runs: Run[] = [];
/** The pane that has, or last had, the keyboard. */
let current: Tile | null = null;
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
const offered = (): Offer => offer ?? { agents: nobody, projects: [], crew: crewFrom(null), limits: false, talk: null };
/** A phone-sized window shows one terminal whatever was chosen. */
const room = () => roomFor(window.innerWidth - besides(window.innerWidth), window.innerHeight);
const atOnce = () => Math.min(shown || MOST, room());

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
  stands: id => news.get("terminal:" + id)?.state,
};

function addPane(agent: Agent, place: string, name: string | null): Pane {
  const pane = new Pane(agent, { name, place }, { fontSize: 13, screenReader: recall(READER) === "on" }, owner);
  panes.push(pane);
  el("term-grid").append(pane.root);
  return pane;
}

function removePane(pane: Pane): void {
  if (!panes.includes(pane)) return;
  if (plan?.pane === pane) plan.panel.close();
  closeMenu?.();
  news.delete(keyOf(pane) ?? "");
  removeTile(pane, () => { panes.splice(panes.indexOf(pane), 1); });
}

function removeTile(tile: Tile, take: () => void): void {
  const index = tiles().indexOf(tile), held = tile.root.contains(document.activeElement);
  take();
  tile.dispose();
  const left = tiles();
  if (current === tile) current = left[Math.min(index, left.length - 1)] ?? null;
  if (shown >= left.length) shown = 0;
  layout();
  if (held) (current ?? (el("term-empty").hidden ? el("new-open") : empty)).focus();
}

// --- The grid ----------------------------------------------------------------

function layout(): void {
  const all = tiles(), limit = atOnce(), index = current ? all.indexOf(current) : 0;
  range = visibleRange(all.length, limit, index);
  const grid = gridFor(range[1] - range[0]), box = el("term-grid");
  places = grid.places;
  box.style.gridTemplateColumns = `repeat(${grid.cols}, minmax(0, 1fr))`;
  box.style.gridTemplateRows = `repeat(${grid.rows}, minmax(0, 1fr))`;
  const visible = range[1] - range[0];
  all.forEach((tile, i) => {
    const on = i >= range[0] && i < range[1];
    tile.place(on ? places[i - range[0]] : null);
    tile.setCurrent(tile === current && visible > 1);
    tile.setEnlarged(shown === 1);
    tile.enlargeButton.hidden = all.length < 2 || room() === 1;
    if (on && tile instanceof Pane) tile.view.setFontSize(visible > 4 ? 12 : 13);
  });
  const used = current instanceof TaskPane ? current.key : current?.terminal?.id;
  if (used) remember(VIEW, [used, shown, before].join(" "));
  remember(OPEN, [...taskPanes.map(pane => pane.key), ...expected].join(" "));
  spareCell(grid.cols, visible);
  drawList();
  drawChoices();
  drawBar();
}

const NEW_HINT = `A terminal, a task or help from the crew (${keys("T")})`;
const spare = make("button", "pane-spare");
spare.type = "button";
spare.append(symbol("add"), make("span", "", "New"));
describe(spare, "New", NEW_HINT);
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
function enlarge(pane: Tile): void {
  if (tiles().length < 2) return;
  if (shown === 1) shown = before;
  else { before = shown; shown = 1; }
  current = pane;
  layout();
  pane.focus();
}

function show(pane: Tile): void {
  current = pane;
  layout();
  pane.focus();
}

/** The keyboard was on the last row, and nothing is left in the list. */
const list = wireList(el("runs-list"), { open: run => { showList(false); openRun(run); }, lost: () => barStart().focus() });

/** How the app says each run stands, by the key of its row. The notices beside the pill say the same. */
const news = new Map<string, News>();

function hear(one: News): void {
  news.set(`${one.kind}:${one.id}`, one);
  panes.find(pane => pane.terminal?.id === one.id)?.refresh();
}

/** What was said before this page listened, or before this person came. */
async function loadNews(): Promise<void> {
  const who = person, all = await calls.states().catch(() => []);
  await released();
  if (who !== person) return;
  for (const one of all) if (!news.has(`${one.kind}:${one.id}`)) hear(one);
  tasksChanged();
}

function drawList(): void {
  const now = Date.now(), order = tiles().map(keyOf), draft = tasks.draftRun();
  runs = [
    ...panes.flatMap(pane => pane.terminal && pane.status !== "starting" ? [terminalRun(pane.terminal, now, news.get(keyOf(pane)!))] : []),
    ...(draft ? [draft] : []),
    ...tasks.runs(now, news, seenBefore),
  ].map(run => { const at = order.indexOf(run.key); return at < 0 || at >= 9 ? run : { ...run, keys: keys(String(at + 1)) }; });
  el("runs").hidden = el("list-open").hidden = !runs.length && el("tasks-message").hidden && el("open-runs").hidden;
  list.draw(runs, keyOf(current));
  for (const pane of panes) {
    const run = runs.find(one => one.key === keyOf(pane));
    if (run) pane.stand(run.crew, run.state);
  }
  drawShelf();
}

// --- The crew ----------------------------------------------------------------

/** Why this one cannot help now, or "". */
function refuses(member: Member): string {
  const { agents } = offered();
  if (agents.blocked) return member.id === "lookout" && runs.length ? "" : agents.blocked;
  // The Lookout is Keebye itself. Nothing has to be started for it.
  if (member.id === "lookout") return "";
  if (!member.agents.length) return "Cannot be started yet.";
  if (!doers(member, agents).length) return `Needs ${member.agents.map(agent => AGENTS[agent]).join(" or ")} on this computer.`;
  return panes.length >= MOST ? `${MOST} terminals are open, which is the most at once.` : "";
}

let closeReport: (() => void) | null = null;
const crewOwner = {
  refuses,
  press(member: Member, button: HTMLElement) {
    if (member.id !== "lookout") return sheet.show(undefined, undefined, member.id);
    if (closeReport) return closeReport();
    closeReport = openReport(button, member.name, report(runs), key => { showList(false); openRun({ key }); }, () => { closeReport = null; });
  },
};
const shelves = [wireShelf(el("shelf-row"), crewOwner), wireShelf(el("empty-crew"), crewOwner)];

function drawShelf(): void {
  const { crew } = offered(), states = crewStates(runs);
  for (const shelf of shelves) shelf.draw(crew, states);
  // While nothing is open, the crew stands large in the middle.
  el("shelf").hidden = !tiles().length;
  write(el("shelf-line"), crew.some(member => member.id !== "lookout" && !refuses(member)) ? "Who should help you?" : "Ask the Lookout what happened");
}

/** In a small window the list lies over the panes while it is asked for. */
function showList(on: boolean): void {
  if (on === el("runs").hasAttribute("data-open")) return;
  el("runs").toggleAttribute("data-open", on);
  el("list-open").setAttribute("aria-expanded", String(on));
  if (on) list.focus();
}

/** Small pictures of the layouts that would change something. */
function drawChoices(): void {
  const box = el("term-layout"), most = Math.min(tiles().length, room());
  const choices = most > 1 ? [...layoutChoices(most), 0] : [];
  box.hidden = choices.length < 2;
  const drawn = choices.join() + "/" + most;
  if (box.dataset.drawn !== drawn) {
    box.dataset.drawn = drawn;
    box.replaceChildren(...choices.map(n => choice(n, most)));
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
  describe(button, n ? `Show ${n} at once` : room === tiles().length ? "Show all" : "Show as many as fit");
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

function drawBar(): void {
  const waiting = needing(runs), button = el<HTMLButtonElement>("term-needs");
  describe(el("list-open"), "Show the list", overview(runs) || "Everything that goes on");
  const held = document.activeElement === button;
  button.hidden = !waiting;
  write(button, waiting === 1 ? "1 needs you" : waiting + " need you");
  voice.refresh();
  el("send-open").hidden = panes.filter(pane => pane.agent !== "shell").length < 2;
  const full = panes.length >= MOST && !tasks.allowed();
  el<HTMLButtonElement>("new-open").disabled = full;
  el("new-open").hidden = !tiles().length && !!offered().agents.blocked;
  hover(el("new-open"), full ? `${MOST} terminals are open, which is the most at once` : NEW_HINT);
  // Not into the terminal: a Return meant for the button would send what stands in its prompt.
  if (held && button.hidden) barStart().focus();
  drawEmpty();
}

/** Where the keyboard enters the bar. With nine terminals open there may be nothing new to open. */
const barStart = () => ["new-open", "send-open", "window-close"].map(id => el<HTMLButtonElement>(id)).find(button => !button.disabled && !button.hidden)!;

/** From one run that waits for the person to the next. */
function nextNeedy(): void {
  const waiting = runs.filter(run => run.state === "needs_you"), at = waiting.findIndex(run => run.key === keyOf(current));
  const next = waiting[(at + 1) % waiting.length];
  if (next) openRun(next);
}

function drawEmpty(): void {
  const none = !tiles().length, on = listed && offer !== null && none;
  el("term-empty").hidden = !on;
  el("term-grid").hidden = none;
  if (on) empty.draw();
  // Beside panes, the runs that were open are the first row of the list. Without a pane they stand in the middle.
  const were = left.title(), button = el("empty-open");
  button.hidden = !were || !!offered().agents.blocked;
  write(button, were);
  write(el("open-runs-title"), were);
  el("open-runs").hidden = !were || none;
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

// --- Tasks in the background --------------------------------------------------

/** Panes of the page before this one, until their tasks are known. */
const expected = new Set((recall(OPEN) ?? "").split(" ").filter(Boolean));
const [lastUsed = "", ...lastLooks] = (recall(VIEW) ?? "").split(" ");
/** Nobody is moved to a pane that comes late once they have started to work. */
let touched = false;
for (const event of ["pointerdown", "keydown"]) window.addEventListener(event, () => { touched = true; }, { once: true, capture: true });

const seen = new Set((recall(SEEN) ?? "").split(" ").filter(Boolean));
const stamp = (job: Job) => job.id + "@" + job.updated_at;
const DAY = 24 * 60 * 60_000;
/** Whether a finished task has nothing new to say: its pane was closed since, or it is a day old. */
const seenBefore = (job: Job): boolean => seen.has(stamp(job)) || Date.now() - Date.parse(job.updated_at) > DAY;

const taskOwner = {
  entered(pane: TaskPane) { if (current !== pane) { current = pane; layout(); } },
  enlarge: (pane: TaskPane) => enlarge(pane),
  close(pane: TaskPane) {
    const job = tasks.job(pane.key.slice("task:".length));
    if (job && (job.state === "done" || job.state === "failed")) {
      seen.add(stamp(job));
      remember(SEEN, [...seen].slice(-100).join(" "));
    }
    removeTask(pane);
  },
};

function addTask(key: string, at = taskPanes.length): TaskPane {
  const known = taskPanes.find(pane => pane.key === key);
  if (known) return known;
  const pane = new TaskPane(key, taskOwner);
  expected.delete(key);
  taskPanes.splice(at, 0, pane);
  el("term-grid").append(pane.root);
  if (key === DRAFT) { pane.body.replaceChildren(el("start-tasks")); pane.update(tasks.draftRun()); }
  else tasks.draw();
  return pane;
}

function removeTask(pane: TaskPane): void {
  if (!taskPanes.includes(pane)) return;
  removeTile(pane, () => {
    taskPanes.splice(taskPanes.indexOf(pane), 1);
    // The page has one draft. Out of sight it keeps every word.
    if (pane.key === DRAFT) { el("task-desk").append(el("start-tasks")); tasks.keepNow(); }
  });
}

function openRun(run: Pick<Run, "key">): void {
  show(tiles().find(tile => keyOf(tile) === run.key) ?? addTask(run.key));
}

/** The tasks or the draft are not what they were. */
function tasksChanged(): void {
  drawList();
  for (const run of runs) if (expected.has(run.key)) {
    const pane = addTask(run.key);
    if (run.key === lastUsed && !touched) { restoreLooks(); show(pane); }
    else layout();
  }
  for (const pane of [...taskPanes]) {
    const run = runs.find(one => one.key === pane.key);
    if (run || pane.key === DRAFT && tasks.allowed()) pane.update(run ?? null);
    else if (pane.known || !tasks.allowed()) removeTask(pane);
  }
  drawBar();
}

const heard = new Map<string, RunState>();
/** Say it when a task wants something or is done. A terminal says so itself. */
function announceTasks(): void {
  for (const { key, id, kind, name, project, state } of runs) {
    if (kind !== "task" || id === "draft") continue;
    const last = heard.get(key);
    heard.set(key, state);
    if (last && last !== state && (state === "needs_you" || state === "ready")) write(el("term-announce"), `${name}${project && " in " + project} ${state === "ready" ? "is ready" : "needs you"}`);
  }
}

// --- Opening, starting again, closing ----------------------------------------

const fresh = (wish: Wish) => (size: Size): Promise<Terminal> => calls.open({ agent: wish.agent, project: wish.project, access: wish.access, ...(wish.prompt ? { prompt: wish.prompt } : {}), ...(wish.crew ? { crew: wish.crew } : {}), ...size });

/**
 * Open `count` terminals and answer with a sentence if that did not work. All
 * panes take their place first, so each program starts with its final size.
 */
async function open(wish: Wish, count: number, begin = fresh(wish)): Promise<string> {
  opening++;
  const member = offered().crew.find(one => one.id === wish.crew);
  const made = Array.from({ length: count }, () => addPane(wish.agent, wish.projectName || "Home folder", member?.name ?? null));
  for (const pane of made) pane.stand(member?.id ?? null, "resting");
  current = made[0];
  layout();
  for (const pane of made) pane.view.fit();
  let done = 0, problem = "", quiet = "";
  try {
    for (const pane of made) {
      const gone = () => !panes.includes(pane);
      if (gone()) { done++; continue; }
      // A pane on another page has no size yet. It takes the one beside it.
      const size = (pane.root.hidden && made.find(one => !one.root.hidden) || pane).view.size;
      const terminal = await begin(size);
      // Someone closed it while it was starting.
      if (gone()) { await calls.close(terminal.id); done++; continue; }
      pane.view.started(size);
      pane.update(terminal);
      done++;
      await pane.attach(true);
      if (planned(wish.plan)) await calls.plan(terminal.id, wish.plan).then(answer => pane.update(answer))
        .catch(() => { quiet = "The terminal is open, but autonomous mode could not be switched on. Try it from the terminal."; });
      if (wish.limits) await calls.limits(terminal.id, wish.limits).then(answer => pane.update(answer)).catch(error => { quiet = uiError(error); });
    }
  } catch (error) {
    problem = (done ? `${done} of ${count} opened. ` : "") + uiError(error);
    for (const pane of made.slice(done)) removePane(pane);
  }
  opening--;
  if (quiet) notice(quiet);
  layout();
  // The sheet gives the focus back to the button that opened it, so this waits until it has closed.
  if (!problem) requestAnimationFrame(() => { if (made[0].root.isConnected && !document.querySelector("dialog[open]")) made[0].focus(); });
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
  const other = pane.agent === "claude" ? "codex" : "claude", { crew } = pane.terminal, member = offered().crew.find(one => one.id === crew);
  // Whoever of the crew is at it goes on in the same role.
  const able = crew ? !!member && doers(member, offered().agents).includes(other) : installed(offered(), other);
  plan = { pane, panel: openPlanPanel(pane, {
    saved: terminal => pane.update(terminal),
    closed: () => { plan = null; },
    limits: offered().limits,
    notSaved: () => notice("Could not change autonomous mode. Try again."),
    other: able && panes.length < MOST ? other : null,
    handOver: from => {
      const { id, project, access, prompt, limits } = from.terminal!;
      plan?.panel.close();
      // Once the other agent is at it, this one must not go on with the same work at its reset.
      sheet.show({ agent: other, folder: project, access, prompt: handover(prompt), limits }, () => {
        if (panes.includes(from)) void calls.plan(id, NO_PLAN).then(answer => from.update(answer), error => notice(uiError(error)));
      }, member?.id);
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
    if (terminal.project && !project) return sheet.show({ agent: terminal.agent, folder: terminal.project, access: terminal.access, prompt: "" }, undefined, terminal.crew ?? undefined);
    void openOne({ agent: terminal.agent, project: project?.id ?? "", projectName: terminal.projectName, access: terminal.access, prompt: "", plan: NO_PLAN, ...(terminal.crew ? { crew: terminal.crew } : {}) });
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
    const pane = addPane(terminal.agent, placeName(terminal), terminal.name);
    pane.update(terminal);
    added.push(pane);
  }
  if (!current && added.length) {
    const last = added.find(pane => pane.terminal!.id === lastUsed);
    if (last) restoreLooks();
    current = last ?? panes[0];
  }
  if (added.length) layout();
  for (const pane of added) {
    // Old output is drawn at the width it was made for, or an agent's frames fall apart.
    pane.view.fit();
    void pane.attach(false).then(() => { calls.resize(pane.terminal!.id, pane.view.size).catch(() => {}); });
  }
  tick();
}

function restoreLooks(): void { [shown = 0, before = 0] = lastLooks.map(n => Number(n) < tiles().length ? Number(n) : 0); }

async function loadOffer(): Promise<void> {
  const [agents, projects, crew, talk] = await Promise.all([
    calls.agents().catch(error => ({ ...nobody, blocked: uiError(error) })),
    calls.projects().catch(() => offered().projects),
    calls.crew().catch(() => null),
    readTalk(),
  ]);
  offer = { agents, projects, crew: crewFrom(crew), limits: crew !== null, talk };
  drawShelf();
  drawBar();
  sheet.refresh();
}

const said = new Map<Pane, { status: string; draft: number }>();
/** Once a second: times, chips and the words above. Everything writes only what changed. */
function tick(): void {
  const now = Date.now();
  for (const pane of panes) {
    pane.refresh(now);
    const status = pane.status, draft = pane.draft?.id ?? 0, last = said.get(pane);
    said.set(pane, { status, draft });
    if (last && (last.status !== status && ["needs", "ended", "finished"].includes(status) || draft && last.draft !== draft)) write(el("term-announce"), pane.root.getAttribute("aria-label")!);
  }
  for (const pane of said.keys()) if (!panes.includes(pane)) said.delete(pane);
  tasksChanged();
  announceTasks();
  plan?.panel.update();
  sender.refresh();
}

// --- Keys --------------------------------------------------------------------

const ARROWS: Record<string, Direction> = { ArrowLeft: "left", ArrowRight: "right", ArrowUp: "up", ArrowDown: "down" };

function move(direction: Direction): void {
  if (!current) return;
  const all = tiles(), index = all.indexOf(current), next = range[0] + neighbour(places.slice(0, range[1] - range[0]), index - range[0], direction);
  // At the edge of a page the neighbour is on the next one.
  const target = next !== index ? next : range[1] - range[0] < all.length ? index + (direction === "left" || direction === "up" ? -1 : 1) : index;
  if (all[target]) show(all[target]);
}

/** Pane, its header, the bar, and back: the way out for someone without a mouse, since Tab belongs to the program. */
function cycle(back: boolean): void {
  const stops = [() => current?.focus(), () => current?.focusHeader(), () => barStart().focus()];
  const at = el("term-bar").contains(document.activeElement) ? 2 : current?.body.contains(document.activeElement) ? 0 : current?.root.contains(document.activeElement) ? 1 : 2;
  stops[(at + (back ? 2 : 1)) % 3]();
}

/** The key that types this, or the one in its place where no key does so. A key that types another letter is left alone. */
const isKey = (event: KeyboardEvent, typed: string, place: string) =>
  event.key.toLowerCase() === typed || event.code === place && !/^[a-z]$/i.test(event.key);

function shortcut(event: KeyboardEvent): (() => void) | null {
  if (event.key === "F6" && !event.ctrlKey && !event.metaKey && !event.altKey) return () => cycle(event.shiftKey);
  if (!(isWindows() ? event.ctrlKey && !event.metaKey : event.metaKey && !event.ctrlKey) || event.altKey) return null;
  // The usual key, or the one without a use in a terminal: on Windows Alt+Left and Ctrl+[ belong to the programs.
  if (isWindows() ? event.shiftKey && isKey(event, "b", "KeyB") : !event.shiftKey && isKey(event, "[", "BracketLeft")) return back;
  if (event.shiftKey) {
    if (event.key === "Enter") return () => { if (current) enlarge(current); };
    // In a text field these keys select. A terminal has no use for them.
    const writes = event.target instanceof Element && event.target.closest("textarea, input") && !event.target.closest(".term-host");
    return ARROWS[event.key] && !writes ? () => move(ARROWS[event.key]) : null;
  }
  if (event.key.toLowerCase() === "t") return () => { if (!el<HTMLButtonElement>("new-open").disabled && !el("new-open").hidden) sheet.show(); };
  // The key, not the character: on a French keyboard the digits need Shift.
  const digit = /^Digit([1-9])$/.exec(event.code)?.[1];
  return digit ? () => { const tile = tiles()[Number(digit) - 1]; if (tile) show(tile); } : null;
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

function back(): void {
  // Closing it saves the prompt someone is writing there. The key does not take the focus from it, as a click does.
  plan?.panel.close();
  void goBack().catch(() => notice("Could not go back to Keebye. Try again."));
}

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
window.addEventListener("resize", () => { cancelAnimationFrame(resizing); list.follow(); resizing = requestAnimationFrame(layout); });
matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => requestAnimationFrame(() => { for (const pane of panes) pane.view.restyle(); }));

const tasks = createTasks(mutate => save(mutate), {
  host: id => taskPanes.find(pane => pane.key === "task:" + id)?.body ?? null,
  review: () => { const pane = addTask(DRAFT); current = pane; layout(); },
  started(id) {
    const draft = taskPanes.find(pane => pane.key === DRAFT), held = document.activeElement;
    const pane = addTask("task:" + id, draft ? taskPanes.indexOf(draft) : undefined);
    if (current === draft) current = pane;
    // Another draft that waits is checked next, in the same place.
    if (draft && !tasks.draftRun()) removeTask(draft); else layout();
    if (held === document.body || !held?.isConnected || held.closest("[hidden]")) pane.focus();
  },
  show: id => openRun({ key: "task:" + id }),
  changed: tasksChanged,
});
tasks.wire();
let person: string | null = null;
const save = wireAccount({
  render: tasks.render, notice: text => notice(text),
  setAccount(owner, coding) {
    tasks.setAccount(owner, coding);
    // Each account has its own. The app looks at every folder for the answer, so it is asked no more often than this.
    if (owner === person) return;
    person = owner;
    news.clear();
    void loadNews();
    void left.load();
  },
});
const newTask = () => show(addTask(DRAFT));
const sheet = wireNewSheet({
  offer: offered, room: () => MOST - panes.length, open, tasks: tasks.allowed,
  own: (id, name, note) => calls.saveCrew(id, name, note).then(loadOffer).then(() => "", uiError),
  draft(text, agent, project, access) {
    const problem = tasks.hand(text, agent, project, access);
    if (!problem) newTask();
    return problem;
  },
});
const empty = wireEmpty({ offer: offered, load: loadOffer, open: wish => open(wish, 1), more: () => sheet.show(), task: newTask, tasks: tasks.allowed, back, notice: text => notice(text) });
const left = wireOpenRuns({
  full: () => offered().agents.blocked ?? (panes.length >= MOST ? `${MOST} terminals are open, which is the most at once.` : ""),
  goOn: run => open({ agent: run.agent, project: "", projectName: run.projectName, access: run.access, prompt: "", plan: NO_PLAN, ...(run.crew ? { crew: run.crew } : {}) }, 1, size => calls.goOn(run.id, size)),
  changed: () => { drawBar(); drawList(); },
  // What opened the dialog may be gone by now.
  closed: () => requestAnimationFrame(() => {
    if (document.activeElement?.closest("[hidden]") || document.activeElement === document.body) (current ?? el("term-empty")).focus();
  }),
});
const sender = wireSendSheet(() => panes, text => notice(text, true));
const voice = wireVoiceLine(el("voice-line"), () => typing?.terminal && panes.includes(typing) ? typing.terminal.running && workerName(typing.terminal) : null, back);
const askToQuit = wireQuitDialog(() => notice("Could not quit Keebye. Choose Quit Keebye again."));
el("new-open").onclick = () => { sheet.show(); void loadOffer(); };
el("new-open").addEventListener("keydown", preventHeldActivation);
el("send-open").onclick = () => sender.show();
el("term-needs").onclick = nextNeedy;
el("list-open").onclick = () => showList(!el("runs").hasAttribute("data-open"));
el("runs").addEventListener("keydown", event => {
  if (event.key !== "Escape" || !el("runs").hasAttribute("data-open")) return;
  event.stopPropagation();
  showList(false);
  el("list-open").focus();
});
document.addEventListener("pointerdown", event => { if (!el("runs").contains(event.target as Node) && !el("list-open").contains(event.target as Node)) showList(false); });
el("term-notice-close").onclick = () => { el("term-notice").hidden = true; };
hover(el("term-back"), `Go back to the main window. Your terminals keep running. (${isWindows() ? keys("B", true) : keys("[")})`);
el("term-back").onclick = back;
wireWindow();
wireHover();
wireThemeChange();

/** "Open" on a notice leads to one terminal or task. */
async function goToTarget(): Promise<void> {
  const id = await calls.target().catch(() => null);
  if (!id) return;
  const pane = panes.find(pane => pane.terminal?.id === id);
  if (pane) show(pane); else tasks.find(id);
}

async function start(): Promise<void> {
  // Listen before the first list, so nothing falls between them.
  await Promise.all([
    listen<Output>("terminal-output", ({ payload }) => panes.find(pane => pane.terminal?.id === payload.id)?.order.take(payload)),
    listen("terminals-changed", () => void refreshList()),
    listen<News>("factory-state", ({ payload }) => afterPress(() => { hear(payload); tasksChanged(); })),
    listen("terminals-quit", () => { stay(); void askToQuit(); }),
    listen("notice-open", () => void goToTarget()),
  ]).catch(() => notice("Keebye could not connect to the app. Reopen this window to retry."));
  void askToQuit();
  // The page before this one may have closed with the keyboard in a terminal.
  tellFocus(null);
  void enter(styled);
  await Promise.all([refreshList(), loadOffer(), loadNews()]);
  // Someone who closed the window with a key was not told that the terminals go on.
  if (panes.some(pane => pane.terminal?.running) && !recall(TOLD)) {
    remember(TOLD, "yes");
    notice("These terminals kept running while the window was closed. Quitting Keebye ends them.");
  }
  if (current) current.focus();
  else if (!el("term-empty").hidden) el("term-empty").focus();
  void goToTarget();
  setInterval(() => afterPress(tick), 1000);
}
void start();
