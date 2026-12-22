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
