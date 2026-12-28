import type { TFunction } from "i18next";
import { AlertTriangle } from "lucide-react";

interface GeminiPluginTabProps {
  t: TFunction;
}

export function GeminiPluginTab({ t }: GeminiPluginTabProps) {
  return (
    <div className="space-y-3">
      <div className="flex items-start gap-3 rounded-lg border border-amber-500/30 bg-amber-500/8 px-4 py-3 dark:bg-amber-500/5">
        <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0 text-amber-600 dark:text-amber-400" />
        <div className="space-y-1">
          <p className="text-sm font-medium text-amber-800 dark:text-amber-300">
            {t("geminiPluginCompatUnsupportedTitle")}
          </p>
          <p className="text-xs leading-relaxed text-amber-700/80 dark:text-amber-300/80">
            {t("geminiPluginCompatUnsupportedReason")}
          </p>
        </div>
      </div>
    </div>
  );
}
