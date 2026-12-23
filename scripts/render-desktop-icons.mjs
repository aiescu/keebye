// Run with node scripts/render-desktop-icons.mjs after changing the Signal artwork.
// Keep the full tile inside the app. In the Mac Dock it sits on the 824/1024 grid.
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const icons = join(root, "src-tauri/icons");
const input = join(icons, "signal.svg");
const work = mkdtempSync(join(tmpdir(), "keebye-icons-"));
const render = (src, dest) => execFileSync(process.execPath, [
  join(root, "node_modules/@tauri-apps/cli/tauri.js"), "icon", src, "--output", dest,
]);

try {
  const full = join(work, "full"), dock = join(work, "dock");
  const mac = join(work, "dock.svg");
  const vector = readFileSync(input, "utf8");
  if (!vector.includes('viewBox="0 0 96 96"')) throw new Error("Check the icon grid before rendering");
  writeFileSync(mac, vector.replace('viewBox="0 0 96 96"', 'viewBox="-10.5 -10.5 117 117"'));
  const mark = join(work, "mark");
  render(join(icons, "wordmark-sign.svg"), mark);
  copyFileSync(join(mark, "128x128.png"), join(root, "public/icons/mark.png"));
  render(input, full);
  render(mac, dock);
  for (const name of readdirSync(icons)) {
    if (!/^(icon\.(ico|icns|png)|(?:32x32|128x128(?:@2x)?|Square\d+x\d+Logo|StoreLogo)\.png)$/.test(name)) continue;
    copyFileSync(join(name === "icon.icns" ? dock : full, name), join(icons, name));
  }
} finally {
  rmSync(work, { recursive: true, force: true });
}
