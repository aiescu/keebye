// One line about whatever the pointer or the keyboard is on, at once. An
// element says it with `data-hover="..."`. A `title` works too: it is moved
// there first, so the system never adds its own late bubble.

const GAP = 7, EDGE = 8;
/** Bridges the few pixels between two neighbours, so the text does not blink. */
const LEAVE_MS = 90;
const MARKED = "[data-hover], [title], input.switch";
/** What a `title` was turned into, to tell it from a text the element has of its own. */
const adopted = new WeakMap<HTMLElement, string>();

/** The element's text. A `title` turns into one, unless there is a better one, and a switch says its state. */
function textOf(node: HTMLElement): string {
  if (node.title) {
    if (!node.dataset.hover || node.dataset.hover === adopted.get(node)) { node.dataset.hover = node.title; adopted.set(node, node.title); }
    node.removeAttribute("title");
  }
  const text = node.dataset.hover?.trim() ?? "";
  if (text || !(node instanceof HTMLInputElement)) return text;
  return (node.checked ? "On." : "Off.") + (node.disabled ? "" : node.checked ? " Click to turn it off." : " Click to turn it on.");
}

type Edges = { left: number; top: number; right: number; bottom: number };
const CONTROL = "button, a[href], input, select, textarea, summary, label, [role=option]";

/**
 * Where the text goes: under the element, else above it, else at its side.
 * Never on the element, and on no other control as long as one of these places
 * is free (`covered` says how much of them). `rail` is the edge of the sidebar: its texts
 * stand beside it, all in one column, so the way to the next page stays open.
 */
export function place(box: DOMRect, tip: { width: number; height: number }, view: { width: number; height: number }, pointerX: number,
  rail?: number, covered: (at: Edges) => number = () => 0): { x: number; y: number } {
  const inside = (value: number, size: number, room: number) => Math.max(EDGE, Math.min(value, room - size - EDGE));
  const y = inside(box.top + (box.height - tip.height) / 2, tip.height, view.height);
  // The button that folds the sidebar stands past its edge when there is no room inside.
  const beside = rail === undefined ? undefined : Math.max(rail, box.right) + GAP;
  if (beside !== undefined && beside + tip.width + EDGE <= view.width) return { x: beside, y };
  // On something wide the text stays near the pointer.
  const middle = box.width > tip.width * 1.5 ? Math.max(box.left + tip.width / 2, Math.min(pointerX, box.right - tip.width / 2)) : box.left + box.width / 2;
  const below = box.bottom + GAP, above = box.top - GAP - tip.height;
  const places = [middle - tip.width / 2, box.left, box.right - tip.width]
    .map(x => inside(x, tip.width, view.width)).flatMap(x => [{ x, y: below }, { x, y: above }]);
  const sides = [{ x: box.right + GAP, y }, { x: box.left - GAP - tip.width, y }];
  let best: { x: number; y: number } | undefined, least = Infinity;
  for (const at of [...places, ...sides]) {
    if (at.x < EDGE || at.y < EDGE || at.x + tip.width + EDGE > view.width || at.y + tip.height + EDGE > view.height) continue;
    const count = covered({ left: at.x, top: at.y, right: at.x + tip.width, bottom: at.y + tip.height });
    // The controls beside the element are where the pointer goes next, so a side has to be free.
    if (count && best && sides.includes(at)) continue;
    if (count < least) { best = at; least = count; }
    if (!count) break;
  }
  return best ?? { x: places[0].x, y: inside(below, tip.height, view.height) };
}

/** The other controls that can be seen now. Whole branches out of view are skipped, so a long list costs nothing. */
function controlsAround(node: HTMLElement): DOMRect[] {
  const found: DOMRect[] = [];
  const walk = (parent: Element) => {
    for (const child of parent.children) {
      const box = child.getBoundingClientRect(), style = getComputedStyle(child);
      if (style.display !== "contents" && (!box.width || !box.height || box.bottom < 0 || box.top > window.innerHeight)) continue;
      // The buttons of a row that nobody points at are there, but not drawn.
      if (style.opacity === "0") continue;
      if (child.matches(CONTROL) && !child.contains(node)) { if (!node.contains(child)) found.push(box); }
      else walk(child);
    }
  };
  walk(node.closest("dialog") ?? document.body);
  return found;
}

let wired = false;
export function wireHover(): void {
  if (wired) return;
  wired = true;
  const tip = document.createElement("div");
  tip.id = "hover-text";
  tip.setAttribute("role", "tooltip");
  tip.dir = "auto";
  let shown: HTMLElement | null = null;
  let described: HTMLElement | null = null;
  /** Clicked, or dismissed with Escape: silent until the pointer has left it. */
  let muted: HTMLElement | null = null;
  let mutedText = "";
  let leaving: ReturnType<typeof setTimeout> | undefined;
  let pointer = { x: -1, y: -1 };
  let byKeyboard = false;
  let still = false;

  const undescribe = () => {
    if (!described) return;
    const rest = (described.getAttribute("aria-describedby") ?? "").split(/\s+/).filter(id => id && id !== tip.id);
    if (rest.length) described.setAttribute("aria-describedby", rest.join(" ")); else described.removeAttribute("aria-describedby");
    described = null;
  };
  const hide = () => {
    clearTimeout(leaving); leaving = undefined;
    if (!shown) return;
    shown = null;
    watcher.disconnect();
    undescribe();
    delete tip.dataset.on;
  };
  const stand = (node: HTMLElement) => {
    tip.style.transform = "none";
    // Not always 0,0: a dialog that is still opening moves what is fixed inside it.
    const own = tip.getBoundingClientRect();
    let others: DOMRect[] | undefined;
    const covered = (at: Edges) => (others ??= controlsAround(node)).reduce((sum, box) => sum
      + Math.max(0, Math.min(at.right, box.right) - Math.max(at.left, box.left)) * Math.max(0, Math.min(at.bottom, box.bottom) - Math.max(at.top, box.top)), 0);
    const at = place(node.getBoundingClientRect(), own, { width: document.documentElement.clientWidth, height: window.innerHeight },
      byKeyboard ? -1 : pointer.x, node.closest(".sidebar")?.getBoundingClientRect().right, covered);
    tip.style.transform = `translate(${Math.round(at.x - own.left)}px, ${Math.round(at.y - own.top)}px)`;
  };
  const show = (node: HTMLElement) => {
    clearTimeout(leaving); leaving = undefined;
    const text = textOf(node);
    if (!text) { hide(); return; }
    if (node === shown && tip.textContent === text) return;
    if (node !== shown) {
      undescribe();
      // A modal dialog makes everything outside it inert and lies above any z-index, so the text goes inside.
      const home = node.closest("dialog") ?? document.body;
      if (tip.parentElement !== home) home.append(tip);
      if (!shown) {
        watcher.disconnect();
        watcher.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ["data-hover", "title", "hidden", "open"] });
      }
      shown = node;
      // Not when a screen reader has said the same words as the name, or as the state of a switch.
      const control = node instanceof HTMLLabelElement ? node.control ?? node : node;
      if (node.dataset.hover && control.getAttribute("aria-label") !== text) {
        described = control;
        control.setAttribute("aria-describedby", [control.getAttribute("aria-describedby"), tip.id].filter(Boolean).join(" "));
      }
    }
    if (tip.textContent !== text) tip.textContent = text;
    stand(node);
    // A page, a dialog or a row that is still moving takes its element along, so look again when it is there.
    for (const { effect, finished } of document.getAnimations?.() ?? []) {
      if ((effect as KeyframeEffect | null)?.target?.contains(node)) finished.then(() => { if (shown === node) stand(node); }, () => {});
    }
    tip.dataset.on = "";
  };
  // Rows are rebuilt, pages change and "Copy" becomes "Copied" under a pointer that stays where it is.
  const watcher = new MutationObserver(() => {
    if (!shown) {
      // A click that changes the text has an answer: "Copied".
      if (muted?.isConnected && textOf(muted) !== mutedText) { const node = muted; muted = null; show(node); }
      return;
    }
    if (!shown.isConnected || !shown.getClientRects().length) hide(); else show(shown);
  });

  /** What is marked under the pointer. WebKit reports nothing for a disabled control, only for what is around it. */
  const under = (event: PointerEvent): HTMLElement | null => {
    const target = event.target as Element | null;
    const found = target?.closest?.<HTMLElement>(MARKED) ?? null;
    for (const node of target?.querySelectorAll?.<HTMLElement>(":disabled:is(" + MARKED + ")") ?? []) {
      const box = node.getBoundingClientRect();
      if (event.clientX >= box.left && event.clientX < box.right && event.clientY >= box.top && event.clientY < box.bottom) return node;
    }
    return found;
  };
  const point = (event: PointerEvent) => {
    if (event.pointerType === "touch") return;
    // The engine repeats the last position after a scroll. Only a real move brings the text back.
    const moved = event.clientX !== pointer.x || event.clientY !== pointer.y;
    pointer = { x: event.clientX, y: event.clientY };
    if (moved) { still = false; byKeyboard = false; }
    if (still || event.buttons) return;
    const node = under(event);
    if (node !== muted) { muted = null; if (!shown) watcher.disconnect(); }
    if (node && !muted) { if (node !== shown) show(node); else { clearTimeout(leaving); leaving = undefined; } }
    else if (shown && !byKeyboard && leaving === undefined) leaving = setTimeout(hide, LEAVE_MS);
  };
  const silence = () => { muted = shown; still = true; hide(); };

  const on = <K extends keyof DocumentEventMap>(type: K, run: (event: DocumentEventMap[K]) => void) => document.addEventListener(type, run, { capture: true, passive: true });
  on("pointerover", point);
  on("pointermove", point);
  on("pointerdown", event => {
    byKeyboard = false;
    hide();
    muted = under(event);
    if (!muted) return;
    mutedText = textOf(muted);
    watcher.observe(muted, { attributes: true, attributeFilter: ["data-hover", "title"] });
  });
  // Tab scrolls to what it reaches, so that text stays with it. Any other scroll takes the text away.
  on("scroll", () => { if (shown && byKeyboard) stand(shown); else { still = true; hide(); } });
  on("wheel", () => { still = true; hide(); });
  on("keydown", event => { if (event.key === "Escape") silence(); else if (event.key === "Tab" || event.key.startsWith("Arrow")) byKeyboard = true; });
  on("focusin", event => {
    const node = event.target as HTMLElement;
    if (!byKeyboard || !node.matches(":focus-visible")) return;
    const marked = node.matches(MARKED) ? node : node.closest<HTMLElement>("label:is(" + MARKED + ")");
    // A line on Home begins its scene when the keyboard reaches it. The text would lie over it, and the sentence there says more.
    if (marked && !marked.closest(".feature-list")) show(marked); else hide();
  });
  on("focusout", () => { if (byKeyboard) hide(); });
  document.documentElement.addEventListener("pointerleave", hide);
  window.addEventListener("blur", silence);
  window.addEventListener("resize", hide);
}
