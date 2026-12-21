import type { Settings } from "./settings-types";
import { isWindows } from "./custom-hotkey";

export type Destination = NonNullable<Settings["factory_destination"]>;
export const destinations: Record<Destination, string> = {
  chatgpt: "ChatGPT", claude: "Claude", tasks: "Coding task",
};
export const isDestination = (value?: string): value is Destination =>
  Boolean(value && Object.prototype.hasOwnProperty.call(destinations, value));

export const quickPair: Pick<Settings, "hotkey" | "factory_modifier"> = isWindows()
  ? { hotkey: "Fn", factory_modifier: "RightShift" }
  : { hotkey: "RightCmd", factory_modifier: "RightOption" };

export function conflictingKeys({ hotkey, factory_modifier: modifier }: Pick<Settings, "hotkey" | "factory_modifier">): boolean {
  return (hotkey === "RightOption" && modifier === "RightOption")
    || (hotkey.endsWith("Option") && modifier === "Option")
    || (isWindows() && hotkey === "Fn" && modifier === "Control");
}

export function desktopNote(destination: Destination): string {
  if (destination === "tasks") return "Review the project, permissions and agent before you start.";
  const app = destinations[destination];
  return isWindows()
    ? `Keep the Microsoft Store version of ${app} open with its message box selected.`
    : `Keebye brings the ${app} desktop app forward. Select the message box to receive a draft.`;
}
