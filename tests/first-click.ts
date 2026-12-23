// A click on a window that is not in front focuses it between press and release, and news from the
// app can land there too. WebKit drops the click when the pressed control has been replaced or its
// label written again meanwhile, and a control that is off at that moment takes none in any engine.

const CONTROLS = "button, a, label, summary, input, select, textarea, [role=tab]";
const OUT_OF_SIGHT = "[hidden], dialog:not([open]), details:not([open]) > :not(summary)";
const name = (control: Element) => control.id || (control as HTMLElement).dataset.role || control.outerHTML.slice(0, 90);

/** The controls a click would be lost on while `news` arrives. With `pressed`, that one is held down meanwhile. */
export async function lostClicks(news: () => unknown, pressed?: Element): Promise<string[]> {
  const controls = new Set([...document.querySelectorAll(CONTROLS)].filter(control => !control.closest(OUT_OF_SIGHT))), lost = new Set<string>();
  const watch = new MutationObserver(records => {
    for (const { type, target, removedNodes, oldValue } of records) {
      // An off and on again within one step was never seen by anyone.
      if (type === "attributes") { if (controls.has(target as Element) && (target as HTMLButtonElement).disabled && oldValue === null) lost.add(name(target as Element)); continue; }
      const around = (target as Element).closest(CONTROLS);
      if (around && around.tagName !== "SELECT" && controls.has(around)) lost.add(name(around));
      for (const node of removedNodes) if (node instanceof Element) for (const control of controls) if (node.contains(control)) lost.add(name(control));
    }
  });
  const pointer = (type: string) => pressed?.dispatchEvent(new MouseEvent(type, { bubbles: true, button: 0 }));
  watch.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ["disabled"], attributeOldValue: true });
  pointer("pointerdown");
  await news();
  watch.disconnect();
  pointer("pointerup");
  return [...lost];
}
