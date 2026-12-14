import { test, expect, type Page } from "@playwright/test";

async function openSettings(page: Page) {
  await page.addInitScript(() => {
    Object.defineProperty(navigator, "clipboard", {
      value: {
        writeText: async (text: string) =>
          sessionStorage.setItem("test-clipboard", text),
      },
    });
    const settings = {
      onboarding_completed: true,
      wave_colors: JSON.parse(sessionStorage.getItem("wave") ?? "null"),
      flat_wave_colors: JSON.parse(
        sessionStorage.getItem("flat-wave") ?? "null",
      ),
      wave_style: sessionStorage.getItem("wave-style") || "aurora",
      app_language: "en",
      theme: "system",
      selected_model: "",
      snippets: [],
      custom_words: [],
      bindings: {},
      post_process_providers: [],
      post_process_prompts: [],
      spoken_languages: [],
    };
    const state = {
      config: {
        mode: "normal",
        vision: "gemma3:4b",
        recovery: false,
        workflows: [],
      },
      private: false,
      preview: {
        id: 123,
        kind: "replace",
        original: "Meet at five",
        text: "Meet at six",
      },
      files: [],
      levels: [0, 0, 0],
    };
    Object.assign(window, {
      __TAURI_OS_PLUGIN_INTERNALS__: {
        platform: "windows",
        os_type: "windows",
      },
      __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener() {} },
      __TAURI_INTERNALS__: {
        metadata: {
          currentWindow: { label: "main" },
          currentWebview: { label: "main" },
        },
        transformCallback: () => 1,
        unregisterCallback: () => {},
        convertFileSrc: (url: string) => url,
        invoke: async (cmd: string, args: Record<string, string>) => {
          switch (cmd) {
            case "change_wave_style_setting":
              settings.wave_style = args.style;
              sessionStorage.setItem("wave-style", args.style);
              return null;
            case "change_wave_colors_setting":
              if (args.flat) {
                settings.flat_wave_colors = args.colors;
                sessionStorage.setItem(
                  "flat-wave",
                  JSON.stringify(args.colors),
                );
              } else {
                settings.wave_colors = args.colors;
                sessionStorage.setItem("wave", JSON.stringify(args.colors));
              }
              return null;
            case "get_app_settings":
            case "get_default_settings":
              return settings;
            case "get_history_entries":
              return { entries: [], has_more: false };
            case "get_current_model":
              return "";
            case "plugin:os|locale":
              return "en-US";
            case "plugin:app|version":
              return "0.11.0";
            case "get_windows_microphone_permission_status":
              return { supported: false };
            case "studio": {
              const data = JSON.parse(args.payload);
              if (args.operation === "save") state.config = data;
              if (args.operation === "private") state.private = data;
              if (args.operation === "notes")
                return JSON.stringify([
                  {
                    id: 123,
                    summary: "Book a meeting room",
                    kind: "note",
                    text: "We need a room for six people.",
                  },
                ]);
              if (args.operation === "search")
                return JSON.stringify(["Conference room"]);
              return JSON.stringify(args.operation === "state" ? state : []);
            }
            default:
              return [];
          }
        },
      },
    });
  });
  await page.goto("/");
}

test("style selection persists and keeps the flat palette separate", async ({
  page,
}) => {
  await openSettings(page);
  const general = page.getByRole("button", { name: "General", exact: true });
  await general.click();
  const picker = page.getByRole("group", { name: "Wave style" });
  const colors = page.getByRole("region", { name: "Wave colors" });
  const left = colors.getByLabel("Left", { exact: true });
  const style = (name: string) => picker.getByRole("radio", { name });
  await expect(style("Aurora")).toBeChecked();
  await colors.getByRole("button", { name: "Ocean" }).click();
  await picker.getByText("Echo", { exact: true }).click();
  await expect(style("Echo")).toBeChecked();
  await expect(left).toHaveValue("#ffffff");
  await expect(picker.locator("canvas")).toHaveCount(3);
  await left.fill("#1133ff");
  await page.keyboard.press("Tab");
  await style("Echo").focus();
  await page.keyboard.press("ArrowRight");
  await expect(style("Staccato")).toBeChecked();
  await expect(left).toHaveValue("#1133ff");
  await page.reload();
  await general.click();
  await expect(style("Staccato")).toBeChecked();
  await expect(left).toHaveValue("#1133ff");
  await colors.getByRole("button", { name: "Reset" }).click();
  await expect(left).toHaveValue("#ffffff");
  await picker.getByText("Aurora", { exact: true }).click();
  await expect(left).toHaveValue("#305aff");
});

test("wave color presets, individual stops, persistence and reset", async ({
  page,
}) => {
  await openSettings(page);
  const general = page.getByRole("button", { name: "General", exact: true });
  await general.click({ timeout: 7000 });
  const panel = page.getByRole("region", { name: "Wave colors" });
  await panel.scrollIntoViewIfNeeded({ timeout: 5000 });
  const preset = panel.getByRole("button", { name: "Ocean" });
  const left = panel.getByLabel("Left", { exact: true });
  const idle = panel.getByLabel("Listening", { exact: true });
  const reset = panel.getByRole("button", { name: "Reset" });
  await expect(reset).toBeDisabled();
  await preset.click();
  await expect(left).toHaveValue("#305aff");
  await expect(preset).toHaveAttribute("aria-pressed", "true");

  await left.fill("#c95533");
  await idle.fill("#65fff6");
  await expect(preset).toHaveAttribute("aria-pressed", "false");
  await expect
    .poll(() => page.evaluate(() => sessionStorage.getItem("wave")))
    .toContain("#65fff6");
  await page.reload();
  await general.click();
  await expect(left).toHaveValue("#c95533");
  await expect(idle).toHaveValue("#65fff6");
  await reset.click();
  await expect(left).toHaveValue("#4728ff");
  await expect(idle).toHaveValue("#ffffff");
  await expect(reset).toBeDisabled();
});

test("Studio mode, correction, privacy and workflow review", async ({
  page,
}) => {
  await openSettings(page);
  await page
    .getByRole("button", { name: "Studio", exact: true })
    .click({ timeout: 9000 });
  const main = page.locator(".studio");
  await main.getByRole("button", { name: "Developer", exact: true }).click();
  await expect(main.getByText(/camel case first name/)).toBeVisible();
  await expect(
    main.getByRole("button", { name: "Developer", exact: true }),
  ).toHaveAttribute("aria-pressed", "true");
  await expect(page.locator(".sidebar-nav .selection-marker")).toHaveCSS(
    "pointer-events",
    "none",
  );
  await expect
    .poll(() =>
      page.locator(".sidebar-nav").evaluate((nav) => {
        const item = nav
          .querySelector('[aria-current="page"]')!
          .getBoundingClientRect();
        const marker = nav
          .querySelector(".selection-marker")!
          .getBoundingClientRect();
        return Math.abs(item.top - marker.top);
      }),
    )
    .toBeLessThan(1);
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 820, height: 660 });
  await main.getByText("Preview", { exact: true }).click();
  await expect(main.locator(".selection-marker")).toHaveCSS(
    "transition-duration",
    "0s",
  );
  await expect(main.locator(".studio-tabs")).toBeInViewport();
  await expect(main.locator(".studio-tabs .selection-marker")).toBeInViewport();
  await expect(main.getByText("Meet at five")).toBeVisible();
  await expect(main.locator("textarea")).toHaveValue("Meet at six");
  await main.getByRole("button", { name: "Copy", exact: true }).click();
  await expect(
    main.getByRole("button", { name: "Copied", exact: true }),
  ).toBeVisible();
  expect(
    await page.evaluate(() => sessionStorage.getItem("test-clipboard")),
  ).toBe("Meet at six");
  await expect(
    main.getByRole("button", { name: "Copy", exact: true }),
  ).toBeVisible();
  await main.getByText("Teach a correction").click();
  await expect(main.getByPlaceholder("What Saylo heard")).toHaveValue(
    "Meet at five",
  );
  await main.getByText("Notes", { exact: true }).click();
  await expect(main.getByText("Book a meeting room")).toBeVisible();
  await main.getByPlaceholder("What was it about?").fill("office");
  await main.getByText("Search", { exact: true }).click();
  await expect(
    main.locator("summary").filter({ hasText: "Conference room" }),
  ).toBeVisible();
  await main.getByText("Modes", { exact: true }).click();
  await main.getByText("Private dictation").click();
  await expect(
    main.getByRole("button", { name: "Meeting", exact: true }),
  ).toBeDisabled();
  await main.getByText("Tools", { exact: true }).click();
  await main.getByPlaceholder("What Saylo heard").fill("sale low");
  await main.getByPlaceholder("What to type").fill("Saylo");
  await main.getByText("Remember correction").click();
  await expect(main.getByPlaceholder("What to type")).toHaveValue("");
  await main.getByText("Workflows", { exact: true }).click();
  await main.getByText("Use example").click();
  await main.getByText("Save", { exact: true }).click();
  await expect(
    main.getByRole("heading", { name: "Start coding" }),
  ).toBeVisible();
  await main.getByText("Device & data").click();
  await expect(main.getByText("Recovery off")).toBeDisabled();
  const pendingDownload = page.waitForEvent("download", { timeout: 5000 });
  await main.getByText("Export JSON").click();
  const download = await pendingDownload;
  expect(download.suggestedFilename()).toBe("saylo-settings.json");
  const stream = await download.createReadStream();
  const chunks: Buffer[] = [];
  for await (const chunk of stream) chunks.push(chunk);
  const data = JSON.parse(Buffer.concat(chunks).toString());
  expect(Object.keys(data).sort()).toEqual([
    "prompts",
    "shortcuts",
    "snippets",
    "version",
    "words",
  ]);
  expect(data.snippets[0].expansion).toBe("Saylo");
  await main.locator("input[type=file]").setInputFiles(await download.path());
  await expect(main.getByText("Merge settings")).toBeVisible();
});
