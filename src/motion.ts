// Small motion helpers shared by onboarding and the dashboard. Everything here
// is decoration: with reduced motion (or no matchMedia at all) the final state
// is written at once, and CSS keeps every animation inside
// `prefers-reduced-motion: no-preference`.

/** True only when the user has not asked for reduced motion. */
export function prefersMotion(): boolean {
  try { return typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: no-preference)").matches; }
  catch { return false; }
}

/** `--t-3` and `--ease-move` of theme.css, for what a script moves. */
export const TRAVEL: KeyframeAnimationOptions = { duration: 220, easing: "cubic-bezier(.25, .46, .2, 1)" };
/** `--t-2` and `--ease-out`. */
export const APPEAR: KeyframeAnimationOptions = { duration: 160, easing: "cubic-bezier(.22, 1, .36, 1)" };

/**
 * Wrap each word of a heading in `<span class="w" style="--i:n">` so CSS can
 * raise them in one after another. Text, `<em>` accents and the accessible
 * name are unchanged; a second call does nothing.
 */
export function splitWords(heading: HTMLElement): void {
  if (heading.querySelector(".w")) return;
  let index = 0;
  const walker = document.createTreeWalker(heading, NodeFilter.SHOW_TEXT);
  const texts: Text[] = [];
  while (walker.nextNode()) texts.push(walker.currentNode as Text);
  for (const text of texts) {
    const parts = (text.nodeValue ?? "").split(/(\s+)/);
    const nodes = parts.filter(Boolean).map(part => {
      if (/^\s+$/.test(part)) return document.createTextNode(part);
      const word = document.createElement("span");
      word.className = "w";
      word.style.setProperty("--i", String(index++));
      word.textContent = part;
      return word;
    });
    text.replaceWith(...nodes);
  }
}

const counting = new WeakMap<HTMLElement, number>();

/** Count a number up from zero (ease-out). The last call for a node wins. */
export function countUp(node: HTMLElement, value: number, format: (n: number) => string, duration = 900): void {
  const token = (counting.get(node) ?? 0) + 1;
  counting.set(node, token);
  if (!prefersMotion() || typeof requestAnimationFrame !== "function" || value <= 0) {
    node.textContent = format(value);
    return;
  }
  let start: number | null = null;
  const step = (now: number) => {
    if (counting.get(node) !== token) return;
    start ??= now;
    const t = Math.min(1, (now - start) / duration);
    const eased = 1 - Math.pow(1 - t, 3);
    node.textContent = format(t >= 1 ? value : Math.round(value * eased));
    if (t < 1) requestAnimationFrame(step);
  };
  node.textContent = format(0);
  requestAnimationFrame(step);
}

const numbers = new WeakMap<HTMLElement, number>();

/**
 * Show a number, or a dash without one. The first reading appears as it is and
 * an unchanged one stays still, so a refresh moves nothing. Only what has been
 * added since counts up.
 */
export function countChange(node: HTMLElement, value: number | null, format: (n: number) => string = n => n.toLocaleString()): void {
  if (value === null) {
    numbers.delete(node);
    // Even without a value this cancels frames that are still to come.
    countUp(node, 0, () => "—");
    return;
  }
  const previous = numbers.get(node);
  if (previous === value) return;
  numbers.set(node, value);
  const start = Math.round(previous ?? value);
  const change = Math.round(value) - start;
  // Keep the exact final value so a fraction of a minute stays “<1 min”.
  countUp(node, change, n => format(n === change ? value : start + n), 220);
}

/**
 * Rows that make room or close a gap glide to their new place, and a new row
 * fades in. Call it before the list changes and the returned function after.
 * The list itself is final at once: only its picture catches up.
 */
export function glide(rows: () => Iterable<Element>, id: (row: HTMLElement) => unknown = row => row.dataset.id ?? row): () => void {
  if (!prefersMotion()) return () => {};
  const read = () => new Map([...rows() as Iterable<HTMLElement>].map(row => [id(row), { row, top: row.getBoundingClientRect().top }]));
  const before = read();
  // The first rows of all come with their page.
  if (!before.size) return () => {};
  return () => {
    for (const [key, { row, top }] of read()) {
      const old = before.get(key);
      if (Math.min(top, old?.top ?? top) > window.innerHeight) continue;
      if (!old) row.animate([{ opacity: 0 }, { opacity: 1 }], APPEAR);
      else if (Math.abs(old.top - top) >= 1) row.animate([{ transform: `translateY(${old.top - top}px)` }, { transform: "none" }], TRAVEL);
    }
  };
}

/** Day and night change every color in one step, not each element at a pace of its own. */
export function wireThemeChange(): void {
  if (typeof matchMedia !== "function") return;
  matchMedia("(prefers-color-scheme: dark)").addEventListener?.("change", () => {
    const root = document.documentElement;
    root.toggleAttribute("data-theme-moving", true);
    requestAnimationFrame(() => requestAnimationFrame(() => root.removeAttribute("data-theme-moving")));
  });
}
