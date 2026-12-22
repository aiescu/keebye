// Stands in for xterm where nothing is drawn. `made` lists every terminal in
// the order of their creation.

export class FakeTerm {
  cols = 80; rows = 24;
  written = "";
  selection = "picked text";
  keys?: (event: unknown) => boolean;
  type?: (data: string) => void;
  area = document.createElement("textarea");
  constructor(public options: Record<string, unknown>) { made.push(this); }
  attachCustomKeyEventHandler(fn: (event: unknown) => boolean) { this.keys = fn; }
  onData(fn: (data: string) => void) { this.type = fn; }
  loadAddon(addon: { term?: FakeTerm }) { addon.term = this; }
  open(host: HTMLElement) { host.append(this.area); }
  write(data: string, done?: () => void) { this.written += data; done?.(); }
  reset() { this.written = ""; }
  focus() { this.area.focus(); }
  getSelection() { return this.selection; }
  dispose() {}
}
/** One list for the whole test file, also when the page is loaded afresh. */
export const made: FakeTerm[] = ((globalThis as any).madeTerms ??= []);
