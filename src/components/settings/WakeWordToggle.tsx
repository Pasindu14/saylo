import React from "react";
import { useTranslation } from "react-i18next";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { useSettings } from "../../hooks/useSettings";

interface WakeWordToggleProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

/** Saylo: say "Hey Saylo" to start dictating hands-free. */
export const WakeWordToggle: React.FC<WakeWordToggleProps> = React.memo(
  ({ descriptionMode = "tooltip", grouped = false }) => {
    const { t } = useTranslation();
    const { getSetting, updateSetting, isUpdating } = useSettings();

    const enabled = getSetting("wake_word_enabled") || false;

    return (
      <ToggleSwitch
        checked={enabled}
        onChange={(value) => updateSetting("wake_word_enabled", value)}
        isUpdating={isUpdating("wake_word_enabled")}
        label={t("settings.wakeWord.toggle.label")}
        description={t("settings.wakeWord.toggle.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
      />
    );
  },
);
WakeWordToggle.displayName = "WakeWordToggle";
