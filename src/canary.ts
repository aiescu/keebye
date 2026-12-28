// Both builds use the same fixed-language controls. Each keeps its own
// settings key, installation, transfer events and name.
export type CanaryEngine = "canary" | "canary_202612";

export function isCanary(engine?: string): engine is CanaryEngine {
  return engine === "canary" || engine === "canary_202612";
}
