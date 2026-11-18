import React from "react";
import { useTranslation } from "react-i18next";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { useSettings } from "../../hooks/useSettings";

interface CleanupEveryDictationProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

/**
 * Saylo: run AI cleanup on the main dictation shortcut too, so every
 * dictation comes out polished (Wispr-style), not only the dedicated
 * post-processing shortcut. Only meaningful while AI cleanup is on.
 */
export const CleanupEveryDictation: React.FC<CleanupEveryDictationProps> =
  React.memo(({ descriptionMode = "tooltip", grouped = false }) => {
    const { t } = useTranslation();
    const { getSetting, updateSetting, isUpdating } = useSettings();

    const enabled = getSetting("post_process_every_dictation") || false;

    return (
      <ToggleSwitch
        checked={enabled}
        onChange={(value) =>
          updateSetting("post_process_every_dictation", value)
        }
        isUpdating={isUpdating("post_process_every_dictation")}
        label={t("settings.cleanup.everyDictation.label")}
        description={t("settings.cleanup.everyDictation.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
      />
    );
  });
CleanupEveryDictation.displayName = "CleanupEveryDictation";
