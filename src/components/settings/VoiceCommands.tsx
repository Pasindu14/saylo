import React from "react";
import { useTranslation } from "react-i18next";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { useSettings } from "../../hooks/useSettings";

interface ToggleProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

/** Saylo: turn the voice-command shortcut on or off. */
export const VoiceCommandsToggle: React.FC<ToggleProps> = React.memo(
  ({ descriptionMode = "tooltip", grouped = false }) => {
    const { t } = useTranslation();
    const { getSetting, updateSetting, isUpdating } = useSettings();
    const enabled = getSetting("voice_commands_enabled") ?? true;

    return (
      <ToggleSwitch
        checked={enabled}
        onChange={(value) => updateSetting("voice_commands_enabled", value)}
        isUpdating={isUpdating("voice_commands_enabled")}
        label={t("settings.voiceCommands.enabled.label")}
        description={t("settings.voiceCommands.enabled.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
      />
    );
  },
);
VoiceCommandsToggle.displayName = "VoiceCommandsToggle";

/**
 * Saylo: let voice commands hand multi-step tasks to Claude Code, which opens
 * in a visible terminal and asks before every sensitive step.
 */
export const VoiceCommandAgentToggle: React.FC<ToggleProps> = React.memo(
  ({ descriptionMode = "tooltip", grouped = false }) => {
    const { t } = useTranslation();
    const { getSetting, updateSetting, isUpdating } = useSettings();
    const enabled = getSetting("voice_command_agent_enabled") ?? true;

    return (
      <ToggleSwitch
        checked={enabled}
        onChange={(value) =>
          updateSetting("voice_command_agent_enabled", value)
        }
        isUpdating={isUpdating("voice_command_agent_enabled")}
        label={t("settings.voiceCommands.agent.label")}
        description={t("settings.voiceCommands.agent.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
      />
    );
  },
);
VoiceCommandAgentToggle.displayName = "VoiceCommandAgentToggle";
