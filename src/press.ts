// Nothing may move away from under a press, or the click that ends it is lost.
const CONTROLS = "button, a, label, summary, input, select";
let pressed = false;
const press = (event: Event) => { pressed = !!(event.target as Element).closest?.(CONTROLS); };
document.addEventListener("pointerdown", event => { if (event.button === 0) press(event); }, true);
document.addEventListener("keydown", event => { if (event.key === " ") press(event); }, true);
for (const end of ["pointerup", "pointercancel", "keyup"]) document.addEventListener(end, () => { pressed = false; }, true);
/** News from the app that replaces a control or its label waits here for a press to end, but not for one that never does. Says whether it had to wait. */
export async function released(): Promise<boolean> {
  const waits = pressed;
  for (let i = 0; pressed && i < 40; i++) await new Promise(resolve => setTimeout(resolve, 50));
  return waits;
}
/** The same for something that is drawn at once otherwise. */
export function afterPress(draw: () => void): void {
  if (pressed) void released().then(draw); else draw();
}
