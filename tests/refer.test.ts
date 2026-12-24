// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { beforeEach, expect, test, vi } from "vitest";
import { FIRST_MESSAGE, createInvite, wordBars } from "../src/refer";

const ipc = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: ipc.invoke }));

const el = <T extends HTMLElement = HTMLButtonElement>(id: string) => document.getElementById(id) as T;
const settle = async () => { for (let i = 0; i < 20; i++) await Promise.resolve(); };
const clipboard = vi.fn(async (_: string) => {});
const field = () => el<HTMLTextAreaElement>("invite-text");
const write = (text: string) => { field().value = text; field().dispatchEvent(new Event("input", { bubbles: true })); };
const bars = () => document.querySelectorAll("#invite-wave .ribbon-bar").length;
let page: ReturnType<typeof createInvite>;

beforeEach(() => {
  vi.resetAllMocks();
  document.documentElement.innerHTML = readFileSync("settings.html", "utf8");
  clipboard.mockResolvedValue(undefined);
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: clipboard } });
  ipc.invoke.mockResolvedValue(undefined);
  page = createInvite(() => "Right ⌥");
  page.setAccount("4"); page.opened();
});

test("the page promises nothing the server does not do", () => {
  const text = el("panel-invite").textContent + FIRST_MESSAGE + el("tab-invite").textContent + el("tab-invite").dataset.hover;
  expect(text).not.toMatch(/preview|reward|earn|free month|2,000|joined|your personal|\/ref/i);
  expect(FIRST_MESSAGE).toMatch(/\n\nhttps:\/\/keebye\.com$/);
  expect(document.getElementById("refer-dialog")).toBeNull();
});

test("the message is ready, says how to speak it and draws one bar for every word", () => {
  expect(field().value).toBe(FIRST_MESSAGE);
  expect(el("invite-hint").textContent).toBe("Click into the text, hold Right ⌥ and say it in your own words.");
  expect(bars()).toBe(FIRST_MESSAGE.replace("https://keebye.com", "").trim().split(/\s+/).length);
  write("Three short words https://keebye.com");
  expect(bars()).toBe(3);
});

test("a long message keeps its latest words in the picture and a long word does not press the others flat", () => {
  expect(wordBars("a bb ccc", 2)).toEqual([2, 3]);
  expect(wordBars("donaudampfschifffahrtsgesellschaft ok", 9)).toEqual([12, 2]);
  expect(wordBars("  see https://keebye.com now ", 9)).toEqual([3, 3]);
  expect(wordBars("", 9)).toEqual([]);
});

test("message and link are copied as they are, and the button says so", async () => {
  write("My own words");
  el("invite-copy").click(); await settle();
  expect(clipboard).toHaveBeenLastCalledWith("My own words");
  expect(el("invite-copy").textContent).toBe("Copied");
  el("invite-link").click(); await settle();
  expect(clipboard).toHaveBeenLastCalledWith("https://keebye.com");
  expect(ipc.invoke).not.toHaveBeenCalled();
});

test("without the clipboard the text is selected and the shortcut is named", async () => {
  clipboard.mockRejectedValue(new Error("denied"));
  el("invite-copy").click(); await settle();
  expect(document.activeElement).toBe(field());
  expect([field().selectionStart, field().selectionEnd]).toEqual([0, FIRST_MESSAGE.length]);
  expect(el("invite-status").textContent).toMatch(/^The message is selected\. Press .+C to copy it\.$/);
});

test("Mail opens with the message, Messages also gets it on the clipboard", async () => {
  write("My own words");
  el("invite-mail").click(); await settle();
  expect(ipc.invoke).toHaveBeenLastCalledWith("invite_open", { channel: "mail", text: "My own words" });
  expect(clipboard).not.toHaveBeenCalled();
  expect(el("invite-status").textContent).toBe("Your mail app is opening. Nothing is sent until you send it.");
  el("invite-messages").click(); await settle();
  expect(ipc.invoke).toHaveBeenLastCalledWith("invite_open", { channel: "messages", text: "My own words" });
  expect(clipboard).toHaveBeenLastCalledWith("My own words");
  expect(el("invite-status").textContent).toBe("Messages is opening. The message is copied too, so you can paste it if the window is empty.");
});

test("on Windows, where Messages does not exist, the page works without its button", () => {
  document.documentElement.innerHTML = readFileSync("settings.html", "utf8");
  document.querySelectorAll("[data-mac-only]").forEach(node => node.remove());
  createInvite(() => "Right Ctrl").opened();
  expect(document.getElementById("invite-messages")).toBeNull();
  expect(el("invite-hint").textContent).toContain("hold Right Ctrl");
  write(""); expect(el("invite-mail").disabled).toBe(true);
});

test("a refusal is said in its own words and the message stays", async () => {
  ipc.invoke.mockRejectedValue("The message is too long to hand over. Copy it and paste it there.");
  write("My own words");
  el("invite-mail").click(); await settle();
  expect(el("invite-status").textContent).toBe("The message is too long to hand over. Copy it and paste it there.");
  expect(field().value).toBe("My own words");
  write("My own words again");
  expect(el("invite-status").textContent).toBe("");
});

test("an edited message can go back to the first one, an empty one goes nowhere", () => {
  expect(el("invite-reset").hidden).toBe(true);
  write("  ");
  for (const id of ["invite-copy", "invite-mail", "invite-messages"]) expect(el(id).disabled, id).toBe(true);
  expect(el("invite-link").disabled).toBe(false);
  expect(el("invite-reset").hidden).toBe(false);
  el("invite-reset").click();
  expect(field().value).toBe(FIRST_MESSAGE);
  expect(document.activeElement).toBe(field());
  expect(el("invite-reset").hidden).toBe(true); expect(el("invite-copy").disabled).toBe(false);
});

test("the words of one account are gone when another one signs in", () => {
  write("Only for Grace");
  page.setAccount("4");
  expect(field().value).toBe("Only for Grace");
  page.setAccount("5");
  expect(field().value).toBe(FIRST_MESSAGE);
  write("Only for Ada");
  page.setAccount(null);
  expect(field().value).toBe(FIRST_MESSAGE);
});
