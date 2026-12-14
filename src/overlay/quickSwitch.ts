import { Menu } from "@tauri-apps/api/menu";
import { commands } from "@/bindings";
import { studio, type StudioState } from "@/components/studioClient";
import { languageName } from "@/lib/constants/languages";
import i18n from "@/i18n";

let menu: Menu | undefined;
export async function quickSwitch() {
  const [state, models, settings] = await Promise.all([
    studio<StudioState>("state"),
    commands.getAvailableModels(),
    commands.getAppSettings(),
  ]);
  if (models.status !== "ok" || settings.status !== "ok") return;
  const current = settings.data;
  const active = models.data.find((m) => m.id === current.selected_model);
  const language = new Set([
    "auto",
    ...(current.spoken_languages ?? []),
    ...(active?.supported_languages ?? []),
  ]);
  const pick = (key: string, value: string) => () => {
    void studio("switch", { key, value }).catch(console.error);
  };
  const modes = [
    "normal",
    "smart",
    "developer",
    "prompt",
    "singlish",
    "mixed",
    "english",
    ...(state.private ? [] : ["note", "meeting"]),
  ];
  await menu?.close();
  menu = await Menu.new({
    items: [
      {
        text: i18n.t("studio.style"),
        items: modes.map((id) => ({
          text: i18n.t("studio." + id),
          checked: id === state.config.mode,
          action: pick("mode", id),
        })),
      },
      {
        text: i18n.t("studio.language"),
        items: Array.from(language, (id) => ({
          text:
            id === "auto"
              ? i18n.t("studio.auto")
              : languageName(id, i18n.language),
          checked: id === current.selected_language,
          action: pick("language", id),
        })),
      },
      {
        text: i18n.t("studio.model"),
        items: models.data
          .filter((m) => m.is_downloaded)
          .map((m) => ({
            text: m.name,
            checked: m.id === current.selected_model,
            action: pick("model", m.id),
          })),
      },
    ],
  });
  await menu.popup();
}
