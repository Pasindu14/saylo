import React from "react";

interface SettingsGroupProps {
  title?: string;
  description?: string;
  children: React.ReactNode;
}

export const SettingsGroup: React.FC<SettingsGroupProps> = ({
  title,
  description,
  children,
}) => {
  return (
    <div className="space-y-3">
      {title && (
        <div className="px-1">
          <h2 className="text-[13px] font-medium text-ink-3 uppercase tracking-[0.08em]">
            {title}
          </h2>
          {description && (
            <p className="text-[13px] text-ink-3 mt-1">{description}</p>
          )}
        </div>
      )}
      <div className="bg-background border border-line rounded-[18px] overflow-visible">
        <div className="divide-y divide-line">{children}</div>
      </div>
    </div>
  );
};
