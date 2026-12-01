// A soft light that follows the pointer across a card, and a brighter rim on
// the border nearest it. Ported to plain TypeScript and CSS from React Bits'
// SpotlightCard (MIT + Commons Clause, see THIRD_PARTY_NOTICES.md), cut down
// to the pointer light: no ambient drift, flare or grain. This file only
// records where the pointer is (`--spot-x`, `--spot-y`) and whether it is
// over the card (`data-spot="on"`); settings.css draws the light, and only
// for a hovering pointer without reduced motion.

const wired = new WeakSet<Document | HTMLElement>();

/** Light every `.spot` card under `root` as the pointer moves over it. */
export function wireSpotlight(root: Document | HTMLElement = document): void {
  if (wired.has(root)) return;
  wired.add(root);
  let lit: HTMLElement | null = null;
  const off = () => { if (lit) delete lit.dataset.spot; lit = null; };
  root.addEventListener("pointermove", event => {
    const { target, clientX, clientY } = event as PointerEvent;
    const card = target instanceof Element ? target.closest<HTMLElement>(".spot") : null;
    if (card !== lit) off();
    if (!card) return;
    const box = card.getBoundingClientRect();
    card.style.setProperty("--spot-x", `${Math.round(clientX - box.left)}px`);
    card.style.setProperty("--spot-y", `${Math.round(clientY - box.top)}px`);
    card.dataset.spot = "on";
    lit = card;
  });
  root.addEventListener("pointerleave", off);
}
