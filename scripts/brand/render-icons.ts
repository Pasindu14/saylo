// Render Saylo's brand SVGs to the PNG masters used for app and tray icons.
//
//   bun scripts/brand/render-icons.ts
//   bun tauri icon src-tauri/icons/saylo-app-icon.png
//   python -I scripts/brand/make_tray_icons.py
//
// Outputs:
//   src-tauri/icons/saylo-app-icon.png   1024×1024 app icon master
//   src/assets/brand/saylo-mark.png      1024×1024 transparent mark (tray source)
import { Resvg } from "@resvg/resvg-js";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const root = join(import.meta.dir, "..", "..");

const jobs: Array<[from: string, to: string]> = [
  ["scripts/brand/saylo-app-icon.svg", "src-tauri/icons/saylo-app-icon.png"],
  ["src/assets/brand/saylo-mark.svg", "src/assets/brand/saylo-mark.png"],
];

for (const [from, to] of jobs) {
  const svg = readFileSync(join(root, from), "utf8");
  const png = new Resvg(svg, {
    fitTo: { mode: "width", value: 1024 },
    background: "rgba(0,0,0,0)",
  })
    .render()
    .asPng();
  writeFileSync(join(root, to), png);
  console.log(`rendered ${to} (${png.length} bytes)`);
}
