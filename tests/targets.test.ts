// @vitest-environment jsdom
import { beforeEach, expect, test, vi } from "vitest";

const ipc = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: ipc.invoke }));

beforeEach(() => { vi.resetModules(); vi.resetAllMocks(); });

test("agent ids read as product names, and unknown ids pass through", async () => {
  const { agentName } = await import("../src/targets");
  expect(agentName("claude")).toBe("Claude Code");
  expect(agentName("Codex")).toBe("Codex");
  expect(agentName("gemini")).toBe("gemini");
  expect(agentName("constructor")).toBe("constructor");
  expect(agentName("__proto__")).toBe("__proto__");
  expect(agentName(null)).toBeNull();
});

test("one read of supported_targets serves every page, cleaned of anything but names", async () => {
  ipc.invoke.mockResolvedValue({ terminals: ["Terminal", "", 3], agents: ["claude", null, "amp"] });
  const { supportedTargets } = await import("../src/targets");
  const [a, b] = await Promise.all([supportedTargets(), supportedTargets()]);
  expect(a).toEqual({ terminals: ["Terminal"], agents: ["claude", "amp"] });
  expect(b).toBe(a);
  expect(ipc.invoke).toHaveBeenCalledTimes(1);
});

test("a missing command answers null and is asked again next time", async () => {
  ipc.invoke.mockRejectedValueOnce("Command supported_targets not found").mockResolvedValueOnce({ terminals: [], agents: ["codex"] });
  const { supportedTargets } = await import("../src/targets");
  expect(await supportedTargets()).toBeNull();
  expect(await supportedTargets()).toEqual({ terminals: [], agents: ["codex"] });
});
