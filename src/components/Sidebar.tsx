import React from "react";
import { SelectionMarker } from "./ui/SelectionMarker";
import { useTranslation } from "react-i18next";
import {
  Cpu,
  FlaskConical,
  History,
  Info,
  LayoutGrid,
  Mic,
  Scissors,
  WandSparkles,
  SlidersHorizontal,
  Sparkles,
} from "lucide-react";
import SayloLogo, { BitlabsCredit } from "./icons/SayloLogo";
import { useSettings } from "../hooks/useSettings";
import {
  GeneralSettings,
  AdvancedSettings,
  HistorySettings,
  AboutSettings,
  PostProcessingSettings,
  ModelsSettings,
  SnippetsSettings,
} from "./settings";

export type SidebarSection = keyof typeof SECTIONS_CONFIG;

interface IconProps {
  width?: number | string;
  height?: number | string;
  size?: number | string;
  strokeWidth?: number | string;
  className?: string;
  [key: string]: any;
}

interface SectionConfig {
  labelKey: string;
  icon: React.ComponentType<IconProps>;
  /** `null` when App renders the section itself (Home, Debug). */
  component: React.ComponentType | null;
  enabled: (settings: any) => boolean;
  /** "main" sits under the logo; "footer" is pinned to the bottom. */
  group: "main" | "footer";
}

export const SECTIONS_CONFIG = {
  home: {
    labelKey: "sidebar.home",
    icon: LayoutGrid,
    component: null,
    enabled: () => true,
    group: "main",
  },
  studio: {
    labelKey: "studio.title",
    icon: WandSparkles,
    component: null,
    enabled: () => true,
    group: "main",
  },
  history: {
    labelKey: "sidebar.history",
    icon: History,
    component: HistorySettings,
    enabled: () => true,
    group: "main",
  },
  snippets: {
    labelKey: "sidebar.snippets",
    icon: Scissors,
    component: SnippetsSettings,
    enabled: () => true,
    group: "main",
  },
  models: {
    labelKey: "sidebar.models",
    icon: Cpu,
    component: ModelsSettings,
    enabled: () => true,
    group: "main",
  },
  postprocessing: {
    labelKey: "sidebar.postProcessing",
    icon: Sparkles,
    component: PostProcessingSettings,
    enabled: (settings) => settings?.post_process_enabled ?? false,
    group: "main",
  },
  debug: {
    labelKey: "sidebar.debug",
    icon: FlaskConical,
    component: null,
    enabled: (settings) => settings?.debug_mode ?? false,
    group: "main",
  },
  general: {
    labelKey: "sidebar.general",
    icon: Mic,
    component: GeneralSettings,
    enabled: () => true,
    group: "footer",
  },
  advanced: {
    labelKey: "sidebar.advanced",
    icon: SlidersHorizontal,
    component: AdvancedSettings,
    enabled: () => true,
    group: "footer",
  },
  about: {
    labelKey: "sidebar.about",
    icon: Info,
    component: AboutSettings,
    enabled: () => true,
    group: "footer",
  },
} as const satisfies Record<string, SectionConfig>;

interface SidebarProps {
  activeSection: SidebarSection;
  onSectionChange: (section: SidebarSection) => void;
}

interface NavItemProps {
  id: SidebarSection;
  label: string;
  icon: React.ComponentType<IconProps>;
  active: boolean;
  onSelect: (section: SidebarSection) => void;
}

const NavItem: React.FC<NavItemProps> = ({
  id,
  label,
  icon: Icon,
  active,
  onSelect,
}) => (
  <button
    type="button"
    onClick={() => onSelect(id)}
    aria-current={active ? "page" : undefined}
    title={label}
    className={`group flex w-full items-center gap-3 rounded-[10px] px-3 py-[9px] text-start text-[15px] leading-none transition-colors cursor-pointer ${
      active
        ? "font-medium text-text"
        : "text-text/80 hover:bg-text/[0.04] hover:text-text"
    }`}
  >
    <Icon
      width={19}
      height={19}
      strokeWidth={1.75}
      className={`shrink-0 transition-colors ${
        active ? "text-logo-primary" : "text-text/70 group-hover:text-text"
      }`}
    />
    <span className="truncate">{label}</span>
  </button>
);

export const Sidebar: React.FC<SidebarProps> = ({
  activeSection,
  onSectionChange,
}) => {
  const { t } = useTranslation();
  const { settings } = useSettings();

  const available = Object.entries(SECTIONS_CONFIG)
    .filter(([_, config]) => config.enabled(settings))
    .map(([id, config]) => ({ id: id as SidebarSection, ...config }));

  const renderGroup = (group: SectionConfig["group"]) =>
    available
      .filter((section) => section.group === group)
      .map((section) => (
        <NavItem
          key={section.id}
          id={section.id}
          label={t(section.labelKey)}
          icon={section.icon}
          active={activeSection === section.id}
          onSelect={onSectionChange}
        />
      ));

  return (
    <nav className="sidebar-nav relative isolate flex h-full w-56 shrink-0 flex-col px-3 pt-5 pb-4">
      <SelectionMarker active={activeSection} />
      <SayloLogo width={104} className="mb-7 ms-3" />
      <div className="flex flex-col gap-[3px]">{renderGroup("main")}</div>
      <div className="mt-auto flex flex-col gap-[3px] border-t border-line pt-3">
        {renderGroup("footer")}
        <BitlabsCredit className="ms-3 mt-3" />
      </div>
    </nav>
  );
};
