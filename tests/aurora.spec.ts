import { expect, test, type Page } from "@playwright/test";
import { VoiceMotion, voiceLevel } from "../src/overlay/aurora";

import { DEFAULT_WAVE_COLORS, waveColors } from "../src/overlay/waveColors";

declare global {
  interface Window {
    fire: (name: string, payload?: unknown) => void;
    hasListener: (name: string) => boolean;
  }
}

test("the speech envelope is time based and quiet input remains white", () => {
  expect(voiceLevel([0, 0.03, NaN])).toBe(0);
  const levels = [30, 60, 120, 144].map((fps) => {
    const motion = new VoiceMotion();
    for (let i = 1; i <= fps; i++) {
      const now = (i * 1000) / fps;
      motion.sample([0.85, 0.6, 0.5], now);
      motion.advance(now, 1000 / fps, false);
    }
    for (let i = 1; i <= fps / 2; i++)
      motion.advance(1000 + (i * 1000) / fps, 1000 / fps, false);
    return motion.level;
  });
  expect(Math.max(...levels) - Math.min(...levels)).toBeLessThan(0.03);
});

test("voice peaks rebound at the same speed across refresh rates", () => {
  for (const hz of [30, 60, 120, 144]) {
    const motion = new VoiceMotion();
    let peak = 0;
    for (let i = 1; i <= hz; i++) {
      const now = (i * 1000) / hz;
      motion.sample([1], now);
      motion.advance(now, 1000 / hz, false);
      peak = Math.max(peak, motion.bounce);
    }
    expect(peak).toBeGreaterThan(1.075);
    expect(peak).toBeLessThan(1.12);
    expect(motion.bounce).toBeCloseTo(1, 4);
    expect(motion.phase / (2 * Math.PI)).toBeGreaterThan(2);
  }
  const reduced = new VoiceMotion();
  reduced.sample([1], 0);
  reduced.advance(15, 15, true);
  expect(reduced.bounce).toBe(reduced.level);
  expect(reduced.phase).toBe(0);
  expect(reduced.drift).toBe(0);
});

test("a damaged or missing palette falls back to valid gradient stops", () => {
  expect(waveColors()).toEqual(DEFAULT_WAVE_COLORS);
  expect(waveColors(["#f00"])).toEqual(DEFAULT_WAVE_COLORS);
  expect(waveColors(["#9FE", "#555555", "not a color", "#000"])).toEqual([
    "#99ffee",
    "#555555",
    DEFAULT_WAVE_COLORS[2],
    "#000000",
  ]);
});

async function overlay(
  page: Page,
  mode: "recording" | "streaming" = "recording",
  initialStyle = "aurora",
) {
  await page.addInitScript((style) => {
    const callbacks = new Map<number, (event: unknown) => void>();
    const names = new Map<number, string>();
    let seq = 0;
    Object.assign(window, {
      __TAURI_OS_PLUGIN_INTERNALS__: {
        platform: "windows",
        os_type: "windows",
      },
      __TAURI_EVENT_PLUGIN_INTERNALS__: {
        unregisterListener: (_: string, id: number) => names.delete(id),
      },
      __TAURI_INTERNALS__: {
        metadata: {
          currentWindow: { label: "recording_overlay" },
          currentWebview: { label: "recording_overlay" },
        },
        transformCallback: (fn: (e: unknown) => void) => {
          callbacks.set(++seq, fn);
          return seq;
        },
        unregisterCallback: (id: number) => callbacks.delete(id),
        invoke: async (
          cmd: string,
          args: { event: string; handler: number },
        ) => {
          if (cmd === "plugin:event|listen") {
            names.set(args.handler, args.event);
            return args.handler;
          }
          if (cmd === "get_app_settings")
            return {
              wave_style: style,
              overlay_position: "bottom",
              app_language: "en",
              theme: "system",
            };
          if (cmd === "plugin:os|locale") return "en-US";
          return null;
        },
      },
      hasListener: (event: string) =>
        Array.from(names.values()).includes(event),
      fire: (event: string, payload: unknown) =>
        names.forEach((name, id) => {
          if (event === name) callbacks.get(id)?.({ event, id, payload });
        }),
    });
  }, initialStyle);
  await page.goto("/src/overlay/index.html");
  await page.waitForFunction(() => window.hasListener("recording-ready"));
  await page.evaluate((state) => {
    window.fire("show-overlay", state);
    window.fire("recording-ready");
  }, mode);
  await page.waitForFunction(() => window.hasListener("mic-level"));
}

async function litPixels(page: Page) {
  return page.locator("canvas.swline").evaluate((canvas: HTMLCanvasElement) => {
    const data = canvas
      .getContext("2d")!
      .getImageData(0, 0, canvas.width, canvas.height).data;
    let colored = 0;
    for (let i = 0; i < data.length; i += 4) {
      if (data[i + 3] > 30 && Math.abs(data[i] - data[i + 2]) > 50) colored++;
    }
    return colored;
  });
}

test("speech illuminates the pill, silence clears it, controls stay usable", async ({
  page,
}) => {
  await page.setViewportSize({ width: 368, height: 100 });
  await overlay(page);
  const pill = page.locator(".scard.compact");
  await expect(pill).toHaveCSS("width", "202px");
  await expect.poll(() => litPixels(page)).toBe(0);
  const before = await pill.boundingBox();
  expect(before).toMatchObject({ width: 204, height: 46 });
  const id = await page.evaluate(() =>
    window.setInterval(
      () => window.fire("mic-level", Array(16).fill(0.79)),
      30,
    ),
  );
  await expect.poll(() => litPixels(page)).toBeGreaterThan(150);
  expect(await pill.boundingBox()).toEqual(before);
  await page.evaluate((id) => clearInterval(id), id);
  await expect.poll(() => litPixels(page)).toBe(0);
  await pill.hover();
  await expect(page.locator(".sbase-r")).toHaveCSS("opacity", "1");
  expect(await pill.boundingBox()).toEqual(before);
  await page.evaluate(() => window.fire("hide-overlay"));
  await expect(pill).toHaveCount(0);
  await page.waitForFunction(() => !window.hasListener("mic-level"));
});

test("Live expands without restarting or covering the waveform", async ({
  page,
}) => {
  await page.setViewportSize({ width: 428, height: 148 });
  await overlay(page, "streaming", "staccato");
  const wave = page.locator("canvas.swline");
  await expect(wave).toHaveAttribute("data-wave-style", "staccato");
  const original = await wave.elementHandle();
  await page.evaluate(() =>
    window.fire("stream-text-event", { committed: "Hello", tentative: "Pasi" }),
  );
  await expect(page.locator(".scard.open")).toHaveCSS("width", "392px");
  await expect(page.locator(".committed")).toHaveText("Hello");
  await expect(page.getByRole("button", { name: "cancel" })).toBeVisible();
  expect(await wave.evaluate((c, first) => c === first, original)).toBe(true);
  await page.evaluate(() =>
    window.fire("stream-phase-event", {
      phase: "working",
      kind: "transcribing",
    }),
  );
  await expect(wave).toHaveCount(0);
  await page.waitForFunction(() => !window.hasListener("mic-level"));
});

test.describe("fractional display scaling", () => {
  test.use({
    deviceScaleFactor: 1.25,
    reducedMotion: "reduce",
    viewport: { width: 368, height: 100 },
  });
  test("rounds to physical pixels and respects reduced motion", async ({
    page,
  }) => {
    await overlay(page);
    const wave = page.locator("canvas.swline");
    const dimensions = await wave.evaluate((c: HTMLCanvasElement) => [
      c.width,
      c.height,
    ]);
    expect(dimensions).toEqual([238, 53]);
    const positions = await wave.evaluate(async (c: HTMLCanvasElement) => {
      const first = c.toDataURL();
      for (let i = 0; i < 6; i++) await new Promise(requestAnimationFrame);
      return first === c.toDataURL();
    });
    expect(positions).toBe(true);
    const id = await page.evaluate(() =>
      window.setInterval(
        () => window.fire("mic-level", Array(16).fill(0.8)),
        30,
      ),
    );
    await expect.poll(() => litPixels(page)).toBeGreaterThan(150);
    await page.evaluate((id) => clearInterval(id), id);
    await expect.poll(() => litPixels(page)).toBe(0);
  });
});

test("the running overlay recolors without replacing the canvas", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await overlay(page);
  const canvas = page.locator("canvas.swline");
  const original = await canvas.elementHandle();
  const channel = () =>
    canvas.evaluate((c: HTMLCanvasElement) => {
      const pixels = c
        .getContext("2d")!
        .getImageData(0, 0, c.width, c.height).data;
      let sum = 0;
      for (let i = 0; i < pixels.length; i += 4)
        sum += ((pixels[i] - pixels[i + 2]) * pixels[i + 3]) / 255;
      return sum;
    });
  await page.evaluate(() =>
    window.fire("wave-colors-changed", ["#f00", "#00f", "#00f", "#00f"]),
  );
  await expect.poll(channel).toBeGreaterThan(1000);
  const id = await page.evaluate(() =>
    window.setInterval(() => window.fire("mic-level", Array(16).fill(0.8)), 30),
  );
  await expect.poll(channel).toBeLessThan(-2000);
  await page.evaluate(() =>
    window.fire("wave-colors-changed", ["#00f", "#f00", "#f00", "#f00"]),
  );
  await expect.poll(channel).toBeGreaterThan(2000);
  expect(await canvas.evaluate((c, first) => c === first, original)).toBe(true);
  await page.evaluate((id) => clearInterval(id), id);
  await expect.poll(channel).toBeLessThan(-1000);
});

test("compact styles switch live, retain the controls and react to speech", async ({
  page,
}) => {
  await page.setViewportSize({ width: 368, height: 100 });
  await overlay(page);
  const pill = page.locator(".scard.compact");
  const canvas = pill.locator("canvas");
  const original = await canvas.elementHandle();
  const ink = () =>
    canvas.evaluate((c: HTMLCanvasElement) => {
      const ctx = c.getContext("2d")!;
      const data = ctx.getImageData(0, 0, c.width, c.height).data;
      const rows = new Set<number>();
      let runs = 0;
      let last = -2;
      for (let x = 0; x < c.width; x++) {
        let visible = false;
        for (let y = 0; y < c.height; y++) {
          if (data[4 * (x + y * c.width) + 3] > 85) {
            visible = true;
            rows.add(y);
          }
        }
        if (visible) {
          if (x > last + 1) runs++;
          last = x;
        }
      }
      return { rows: rows.size, runs };
    });
  await expect(pill).toHaveCSS("width", "202px");
  for (const wave of ["echo", "staccato"]) {
    await page.evaluate(
      (mode) => window.fire("wave-style-changed", mode),
      wave,
    );
    await expect(canvas).toHaveAttribute("data-wave-style", wave);
    await expect(pill).toHaveCSS("width", "110px");
    await expect(pill.locator(".sbase")).toHaveCSS("height", "28px");
    await expect(pill).toHaveCSS("box-shadow", "none");
    expect(await pill.boundingBox()).toMatchObject({ width: 112, height: 30 });
    await expect.poll(async () => (await ink()).rows).toBeLessThan(8);
    const id = await page.evaluate(() =>
      window.setInterval(
        () => window.fire("mic-level", Array(16).fill(0.8)),
        30,
      ),
    );
    await expect.poll(async () => (await ink()).rows).toBeGreaterThan(13);
    expect((await ink()).runs).toBe(wave === "echo" ? 1 : 19);
    expect(await litPixels(page)).toBe(0);
    await page.evaluate(() =>
      window.fire("flat-wave-colors-changed", ["#fff", "#f00", "#f00", "#f00"]),
    );
    await expect.poll(() => litPixels(page)).toBeGreaterThan(60);
    await page.evaluate(() =>
      window.fire("flat-wave-colors-changed", ["#fff", "#fff", "#fff", "#fff"]),
    );
    await expect.poll(() => litPixels(page)).toBe(0);
    await page.evaluate((id) => clearInterval(id), id);
    await pill.hover();
    await expect(pill.locator(".sbase-r")).toHaveCSS("opacity", "1");
    const stop = page.getByRole("button", { name: "cancel" });
    await stop.click({ trial: true });
    await expect
      .poll(async () => {
        const box = await canvas.boundingBox();
        return box!.x + box!.width <= (await stop.boundingBox())!.x;
      })
      .toBe(true);
    await page.mouse.move(0, 0);
  }
  await page.evaluate(() => window.fire("wave-style-changed", "aurora"));
  await expect(pill).toHaveCSS("width", "202px");
  expect(await canvas.evaluate((c, first) => c === first, original)).toBe(true);
});
