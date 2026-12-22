/** Key repeat must never authorize the next step when a button changes label or focus. */
export function preventHeldActivation(event: KeyboardEvent): void {
  if (event.repeat && (event.key === "Enter" || event.key === " ")) event.preventDefault();
}

// Some WebKit input methods end composition before the accepting Return arrives.
export const deliberateReturn = (event: KeyboardEvent): boolean =>
  event.key === "Enter" && !event.repeat && !event.isComposing && event.keyCode !== 229;

/** A form that clears itself after saving must not be submitted again, empty, by a held Return. */
export function preventHeldSubmit(field: HTMLInputElement): void {
  field.addEventListener("keydown", event => { if (event.key === "Enter" && event.repeat) event.preventDefault(); });
}
