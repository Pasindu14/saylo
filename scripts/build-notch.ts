// scripts/build-notch.ts — Build Notch Island and stage it as Saylo's sidecar (Windows only)
//
// Notch Island (notch/) is a separate Rust app that shows Saylo's recording overlay in the screen's
// notch. Tauri bundles it next to Saylo's exe through `bundle.externalBin` in
// src-tauri/tauri.windows.conf.json, which expects src-tauri/binaries/notch-island-<target triple>.exe.
//
// Runs before `tauri dev` and `tauri build` on Windows (see tauri.windows.conf.json). Elsewhere it
// does nothing. Cargo's incremental build makes repeat runs take about a second.
//
// Manual: bun scripts/build-notch.ts

import { copyFileSync, mkdirSync } from "fs";
import { join, resolve } from "path";

if (process.platform !== "win32") {
  process.exit(0);
}

const root = resolve(import.meta.dirname, "..");
const manifest = join(root, "notch", "Cargo.toml");

function run(cmd: string[]): string {
  const result = Bun.spawnSync(cmd, {
    cwd: root,
    stdout: "pipe",
    stderr: "inherit",
  });
  if (result.exitCode !== 0) {
    console.error(
      `build-notch: \`${cmd.join(" ")}\` failed (exit ${result.exitCode})`,
    );
    process.exit(result.exitCode ?? 1);
  }
  return result.stdout.toString();
}

const host = /^host: (.+)$/m.exec(run(["rustc", "-vV"]))?.[1]?.trim();
// Tauri sets the triple it is building for; cross builds (e.g. aarch64) need the notch built for it too.
const triple = process.env.TAURI_ENV_TARGET_TRIPLE?.trim() || host;
if (!triple) {
  console.error("build-notch: could not tell the Rust target triple");
  process.exit(1);
}

const cross = triple !== host;
const build = ["cargo", "build", "--release", "--manifest-path", manifest];
if (cross) build.push("--target", triple);
console.log(`build-notch: building Notch Island for ${triple}`);
// stdout is piped for rustc only; cargo's progress goes to stderr, which is inherited.
run(build);

const built = join(
  root,
  "notch",
  "target",
  ...(cross ? [triple] : []),
  "release",
  "notch-island.exe",
);
const staged = join(
  root,
  "src-tauri",
  "binaries",
  `notch-island-${triple}.exe`,
);
mkdirSync(join(root, "src-tauri", "binaries"), { recursive: true });
try {
  copyFileSync(built, staged);
} catch (e) {
  // Only a locked file (an antivirus scan, say) stops this; the previous build stays in place.
  console.warn(
    `build-notch: could not update ${staged}: ${(e as Error).message}`,
  );
}
console.log(`build-notch: staged ${staged}`);
