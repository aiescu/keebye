// What Keebye works with, shared by the AI Factory page and Integrations:
// the coding agents' display names and one read of `supported_targets`.

import { invoke } from "@tauri-apps/api/core";

export interface SupportedTargets { terminals: string[]; agents: string[] }

/** The agents AI Factory runs tasks on, in the order they are offered. */
export const FACTORY_AGENTS = ["claude", "codex"] as const;
export const AGENT_NAMES: Record<string, string> = { claude: "Claude Code", codex: "Codex" };

/** "Claude Code" for "claude"; a backend's own wording passes through. */
export const agentName = (id: string | null | undefined): string | null =>
  id ? AGENT_NAMES[id.toLowerCase()] ?? id : null;

const names = (value: unknown): string[] =>
  Array.isArray(value) ? value.filter((item): item is string => typeof item === "string" && item.trim() !== "") : [];

let read: Promise<SupportedTargets | null> | null = null;

/**
 * Terminals and agents the backend supports, read once for every page. Null
 * on an older backend without the command; that answer is not kept, so a
 * later call asks again.
 */
export function supportedTargets(): Promise<SupportedTargets | null> {
  read ??= Promise.resolve()
    .then(() => invoke<{ terminals?: unknown; agents?: unknown } | null>("supported_targets"))
    .then(targets => ({ terminals: names(targets?.terminals), agents: names(targets?.agents) }))
    .catch(() => { read = null; return null; });
  return read;
}
