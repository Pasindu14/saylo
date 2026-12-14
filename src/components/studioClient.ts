import {
  commands,
  type AppSettings,
  type Snippet,
  type LLMPrompt,
} from "@/bindings";

export type Config = {
  mode: string;
  vision: string;
  recovery: boolean;
  workflows: { name: string; steps: string }[];
};
export type StudioState = {
  config: Config;
  private: boolean;
  levels: [number, number, number];
  files: string[];
  preview: null | { id: number; kind: string; text: string; original: string };
};
export type Note = { id: number; summary: string; text: string; kind: string };
export async function studio<T = void>(
  operation: string,
  payload: unknown = null,
): Promise<T> {
  const result = await commands.studio(operation, JSON.stringify(payload));
  if (result.status === "error") throw Error(result.error);
  return JSON.parse(result.data) as T;
}

type Backup = {
  version: 1;
  shortcuts: Record<string, string>;
  words: string[];
  snippets: Snippet[];
  prompts: LLMPrompt[];
};
export function download(settings: AppSettings) {
  const backup: Backup = {
    version: 1,
    shortcuts: Object.fromEntries(
      Object.entries(settings.bindings ?? {})
        .filter(([, b]) => b)
        .map(([id, b]) => [id, b!.current_binding]),
    ),
    words: settings.custom_words ?? [],
    snippets: settings.snippets ?? [],
    prompts: settings.post_process_prompts ?? [],
  };
  const a = document.createElement("a");
  a.href = URL.createObjectURL(
    new Blob([JSON.stringify(backup, null, 2)], { type: "application/json" }),
  );
  a.download = "saylo-settings.json";
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
}
export function parseBackup(raw: string): Backup {
  const data = JSON.parse(raw) as Backup;
  const valid = (s: unknown) => typeof s === "string" && s.length <= 100000;
  if (
    data.version !== 1 ||
    !data.words.every(valid) ||
    !data.snippets.every(
      (s) => valid(s.trigger) && valid(s.expansion) && s.trigger.trim(),
    ) ||
    !data.prompts.every((p) => valid(p.name) && valid(p.prompt)) ||
    !Object.values(data.shortcuts).every(valid)
  )
    throw Error("backup");
  return data;
}
export async function restore(settings: AppSettings, backup: Backup) {
  const snippets = [...(settings.snippets ?? [])];
  for (const s of backup.snippets) {
    if (
      !snippets.some(
        (item) => item.trigger.toLowerCase() === s.trigger.toLowerCase(),
      )
    )
      snippets.push({
        id: crypto.randomUUID(),
        trigger: s.trigger,
        expansion: s.expansion,
      });
  }
  const words = await commands.updateCustomWords([
    ...new Set([...(settings.custom_words ?? []), ...backup.words]),
  ]);
  if (words.status === "error") throw Error(words.error);
  const result = await commands.changeSnippetsSetting(snippets);
  if (result.status === "error") throw Error(result.error);
  for (const p of backup.prompts) {
    if (settings.post_process_prompts?.some((item) => item.prompt === p.prompt))
      continue;
    const added = await commands.addPostProcessPrompt(p.name, p.prompt);
    if (added.status === "error") throw Error(added.error);
  }
  for (const [key, value] of Object.entries(backup.shortcuts)) {
    const binding = settings.bindings?.[key];
    if (!binding || binding.current_binding === value) continue;
    const updated = await commands.changeBinding(key, value);
    if (updated.status === "error" || !updated.data.success)
      throw Error(updated.status === "error" ? updated.error : key);
  }
}
