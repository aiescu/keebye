// The app's side of the Terminals window, as src-tauri/src/factory_terminals.rs
// answers it, without a single program. For tests and for pictures of the page.

import type { Agents, AtWork, OpenRequest, OpenRun, Project } from "../src/terminal-calls";
import type { CrewAnswer } from "../src/crew";
import type { Draft, Job } from "../src/tasks";
import type { News, RunState } from "../src/room-state";
import { AGENTS, NO_PLAN, unsettled, type LogEntry, type Phase, type Plan, type Terminal } from "../src/terminal-state";

const KEPT = 256 * 1024;

export class FakeTerminals {
  agents: Agents = { claude: true, codex: true, blocked: null };
  projects: Project[] = [
    { id: "p1", name: "keebye", detail: "/Users/ada/work/keebye" },
    { id: "p2", name: "website", detail: "/Users/ada/work/website" },
  ];
  /** What the folder dialog answers. Null is Cancel. */
  picked: Project | null = null;
  /** Who can be asked for help. Null: this version of the app has nobody yet. */
  crew: CrewAnswer[] | null = null;
  /** What was open when Keebye ended. Null: this version of the app keeps nothing. */
  left: OpenRun[] | null = null;
  terminals: Terminal[] = [];
  /** Terminals in which the person has typed something and not sent it. */
  drafting = new Set<string>();
  /** What "Quit Keebye" would end, while the app waits for an answer. */
  quitQuestion: AtWork | null = null;
  /** Where the page opens from and closes down to. Without one it is simply there. */
  entrance: { from: { left: number; top: number; width: number; height: number }; nova: boolean } | null = null;
  wayBack: { to: { left: number; top: number; width: number; height: number } } | null = { to: { left: 140, top: 30, width: 1000, height: 740 } };
  /** The terminal or task that "Open" on a notice leads to, until the page has taken it. */
  target: string | null = null;
  /** Who is signed in. Coding tasks need Pro. */
  auth: Record<string, unknown> = { authenticated: true, session_revision: 1, capabilities: { aiFactory: true } };
  settings: Record<string, unknown> = { factory_target: false, factory_destination: "tasks", task_autonomy_cap: "edit", easy_start_tasks: [], hotkey: "RightCmd", factory_modifier: "RightOption" };
  jobs: Job[] = [];
  /** Tasks that were spoken and wait to be checked. */
  spoken: Draft[] = [];
  /** What the page told the app to keep of the open draft. */
  review: string | null = null;
  /** Commands that fail, with the sentence the app would answer. */
  refuse: Record<string, string> = {};
  called: Array<{ command: string; args: any }> = [];
  private kept = new Map<string, { seq: number; data: string }>();
  private next = 1;

  constructor(private readonly emit: (event: string, payload?: unknown) => void, private readonly now = () => Date.now()) {}

  /** A terminal that runs already, as after the window was closed and opened again. */
  add(more: Partial<Terminal> = {}, screen = ""): Terminal {
    const id = "t" + this.next++;
    const terminal: Terminal = {
      id, agent: "claude", title: "", project: this.projects[0]?.detail ?? "", projectName: this.projects[0]?.name ?? "", access: "ask",
      running: true, exitCode: null, plan: NO_PLAN, phase: { state: "off" }, repeats: 0, prompt: null, draft: null, log: [], crew: null, name: null, limits: null, endsAt: null, result: null, checking: false, problem: null, ...more,
    };
    this.terminals.push(terminal);
    this.kept.set(id, { seq: screen ? 1 : 0, data: screen });
    return terminal;
  }

  invoke(command: string, args: any = {}): unknown {
    this.called.push({ command, args });
    if (this.refuse[command]) throw this.refuse[command];
    const answer = structuredClone;
    switch (command) {
      case "terminals_list": return answer(this.terminals);
      case "terminals_agents": return answer(this.agents);
      case "terminals_projects": return answer(this.projects);
      case "crew_list": if (this.crew) return answer(this.crew); break;
      case "crew_save": {
        const member = this.crew!.find(one => one.id === args.id)!;
        this.crew = this.crew!.map(one => one === member ? { ...one, ownName: args.name && args.name !== one.name ? args.name : null, note: args.note } : one);
        return answer(this.crew.find(one => one.id === args.id));
      }
      case "runs_open": if (this.left) return answer(this.left); break;
      case "runs_continue": return answer(this.goOn(args.id));
      case "runs_remove": this.left = this.left!.filter(run => run.id !== args.id); return this.changed();
      case "runs_remove_all": this.left = []; return this.changed();
      case "terminals_choose_project": return answer(this.picked);
      case "terminals_open": return answer(this.open(args.request));
      case "terminals_attach": return answer(this.kept.get(this.get(args.id).id)!);
      case "terminals_plan": return answer(this.plan(args.id, args.plan));
      case "runs_limits": Object.assign(this.get(args.id), { limits: args.limits }); return answer(this.get(args.id));
      case "terminals_send": return this.send(args.ids, args.text);
      case "terminals_draft": return answer(this.draft(args.id, args.draft, args.text));
      case "terminals_restart": {
        const terminal = this.get(args.id);
        Object.assign(terminal, { running: true, exitCode: null, phase: { state: "off" } });
        this.changed();
        return answer(terminal);
      }
      case "terminals_close":
        this.get(args.id);
        this.terminals = this.terminals.filter(t => t.id !== args.id);
        return this.changed();
      case "terminals_input": case "terminals_resize": this.get(args.id); return;
      case "terminals_focus": case "auth_open_site": return;
      case "terminals_entrance": return answer(this.entrance);
      case "terminals_leave": return answer(this.wayBack);
      case "terminals_show": case "terminals_settled": case "terminals_left": return;
      case "factory_states": return this.terminals.map(terminal => this.stands(terminal));
      case "notice_target": { const target = this.target; this.target = null; return target; }
      case "terminals_quit_question": return answer(this.quitQuestion);
      case "terminals_quit": this.quitQuestion = null; return;
    }
    if (command.startsWith("tasks_")) return this.task(command, args);
    switch (command) {
      case "auth_get_state": return answer(this.auth);
      case "get_settings": return answer(this.settings);
      case "set_settings": this.settings = args.new; return this.emit("settings-changed");
    }
    throw new Error("Unknown command " + command);
  }

  private task(command: string, args: any): unknown {
    const answer = structuredClone;
    switch (command) {
      case "tasks_status": return { available: true, name: "Claude Code" };
      case "tasks_projects": return answer(this.projects.map(({ id, name }) => ({ id, name })));
      case "tasks_list": return answer(this.jobs);
      case "tasks_activity": return { lines: [], next: 0, running: true };
      case "tasks_pending_draft": return answer(this.spoken.shift() ?? null);
      case "tasks_kept_review": return this.review;
      case "tasks_keep_review": this.review = args.review; return;
      case "tasks_compose": return this.taskDraft(args.text);
      case "tasks_start": {
        this.jobs.unshift(this.job({ id: "j" + (this.jobs.length + 1), state: "running" }));
        return { job_id: this.jobs[0].id, label: "keebye" };
      }
    }
    throw new Error("Unknown command " + command);
  }

  taskDraft(task: string): Draft {
    return { draft_id: "d1", project: { id: "p1", name: "keebye" }, task, label: "keebye", autonomy: "read", question: null, hint: null, specialist: "Claude Code" };
  }

  job(more: Partial<Job> = {}): Job {
    return { id: "j1", label: "keebye", project: "keebye", task: "Explain the failing test", state: "running", agent: "claude", question: null, summary: null, updated_at: new Date(this.now()).toISOString(), ...more };
  }

  /** What the agents did, told to the page. */
  tasksAre(...jobs: Job[]): void { this.jobs = jobs; this.emit("tasks-changed"); }

  private open(request: OpenRequest): Terminal {
    if (this.agents.blocked) throw this.agents.blocked;
    if (this.terminals.length >= 9) throw "Nine terminals are open. Close one first.";
    const project = this.projects.find(p => p.id === request.project);
    if (!project && (request.project || request.agent !== "shell")) throw "Choose a project first.";
    const terminal = this.add({ agent: request.agent, access: request.access, project: project?.detail ?? "", projectName: project?.name ?? "", prompt: request.prompt ?? null });
    if (request.crew) Object.assign(terminal, { crew: request.crew, name: this.crew!.find(one => one.id === request.crew)!.name });
    this.changed();
    return terminal;
  }

  private goOn(id: string): Terminal {
    const run = this.left!.find(one => one.id === id)!, { agent, access, project, projectName, prompt } = run;
    this.left = this.left!.filter(one => one !== run);
    const terminal = this.add({ agent, access, project, projectName, prompt });
    this.changed();
    return terminal;
  }

  private send(ids: string[], text: string): { sent: string[]; skipped: string[] } {
    const able = (id: string) => { const t = this.terminals.find(each => each.id === id); return !!t?.running && t.phase.state !== "needsYou" && !this.drafting.has(id); };
    const sent = ids.filter(able);
    for (const id of sent) this.get(id).prompt = text;
    return { sent, skipped: ids.filter(id => !able(id)) };
  }

  /** A draft is sent as the person has it now, or discarded. */
  private draft(id: string, draft: number, text: string | null): Terminal {
    const terminal = this.get(id);
    if (terminal.draft?.id !== draft) throw "This prompt is not waiting any more.";
    if (text !== null && this.send([id], text).skipped.length) throw terminal.running ? "The terminal cannot take a prompt right now." : "This terminal has ended. Start it again first.";
    terminal.draft = null;
    this.changed();
    return terminal;
  }

  private plan(id: string, plan: Plan): Terminal {
    const terminal = this.get(id);
    terminal.plan = plan;
    if (!plan.keepGoing && !plan.repeat) Object.assign(terminal, { limits: null });
    if (terminal.phase.state === "off" && (plan.keepGoing || plan.repeat)) terminal.phase = { state: "watching" };
    return terminal;
  }

  get(id: string): Terminal {
    const found = this.terminals.find(t => t.id === id);
    if (!found) throw "This terminal is closed.";
    return found;
  }

  changed(): void {
    this.emit("terminals-changed");
    for (const terminal of this.terminals) this.emit("factory-state", this.stands(terminal));
  }

  /** What the app decides from the screen of a terminal. The page only hears of it. */
  private said = new Map<string, [RunState, string | null]>();
  stands({ id, agent, projectName: project, crew, name, running, phase, draft }: Terminal): News {
    const [state, line] = this.said.get(id) ?? (unsettled(draft) ? ["needs_you", "A prompt may not have arrived"]
      : [!running ? "resting" : phase.state === "needsYou" ? "needs_you" : phase.state === "waiting" ? "waiting" : "resting", null]);
    return { id, kind: "terminal", name: name ?? AGENTS[agent], project, crew, state, line, since_ms: 0 };
  }

  /** From now on the terminal stands like this. */
  says(id: string, state: RunState, line: string | null = null): void {
    this.said.set(id, [state, line]);
    this.emit("factory-state", this.stands(this.get(id)));
  }

  // --- What programs and time do ---------------------------------------------

  output(id: string, data: string): void {
    const kept = this.kept.get(id)!;
    kept.seq++;
    kept.data = (kept.data + data).slice(-KEPT);
    this.emit("terminal-output", { id, seq: kept.seq, data });
  }

  exit(id: string, exitCode: number): void {
    Object.assign(this.get(id), { running: false, exitCode, phase: { state: "off" } });
    this.changed();
  }

  phase(id: string, phase: Phase, entry?: LogEntry): void {
    const terminal = this.get(id);
    terminal.phase = phase;
    if (entry) terminal.log.push(entry);
    this.changed();
  }
}
