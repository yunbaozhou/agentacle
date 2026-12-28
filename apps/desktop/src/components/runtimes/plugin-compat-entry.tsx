import { useTranslation } from "react-i18next";
import { Puzzle, ChevronRight } from "lucide-react";
import { Switch } from "@/components/ui/switch";
import {
  useClaudePluginCompatStatusQuery,
  useSetClaudePluginCompatMutation,
  useCodexPluginCompatStatusQuery,
  useSetCodexPluginCompatMutation,
} from "@/lib/query/v2-hooks";

interface PluginCompatEntryProps {
  agentId: string;
  onNavigateToSettings?: () => void;
}

/**
 * Lightweight plugin-compat toggle shown below runtime cards on the runtimes page.
 * Supports Claude, Codex, and Gemini agents.
 */
export function PluginCompatEntry({
  agentId,
  onNavigateToSettings,
}: PluginCompatEntryProps) {
  if (agentId === "claude") {
    return (
      <ClaudePluginCompatEntry onNavigateToSettings={onNavigateToSettings} />
    );
  }

  if (agentId === "codex") {
    return (
      <CodexPluginCompatEntry onNavigateToSettings={onNavigateToSettings} />
    );
  }

  // Gemini / Antigravity use Google OAuth + internal API, not yet compatible with gateway
  // Other agents don't have plugin-compat backends yet
  return null;
}

function ClaudePluginCompatEntry({
  onNavigateToSettings,
}: {
  onNavigateToSettings?: () => void;
}) {
  const { t } = useTranslation();
  const { data: compatStatus } = useClaudePluginCompatStatusQuery();
  const setCompat = useSetClaudePluginCompatMutation();

  const enabled = !!compatStatus?.enabled;
  const busy = setCompat.isPending;

  return (
    <div className="rounded-lg border border-border/60 bg-muted/30 px-3 py-2.5">
      <div className="flex items-center justify-between">
        {/* Left: icon + label — clickable to navigate to settings */}
        {onNavigateToSettings ? (
          <button
            type="button"
            onClick={onNavigateToSettings}
            className="flex items-center gap-2.5 min-w-0 group hover:opacity-80 transition-opacity"
          >
            <Puzzle className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
            <span className="text-sm font-medium">
              {t("pluginCompatEntryLabel")}
            </span>
            <ChevronRight className="h-3.5 w-3.5 shrink-0 text-muted-foreground/50 group-hover:text-muted-foreground transition-colors" />
          </button>
        ) : (
          <div className="flex items-center gap-2.5 min-w-0">
            <Puzzle className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
            <span className="text-sm font-medium">
              {t("pluginCompatEntryLabel")}
            </span>
          </div>
        )}

        {/* Right: toggle only */}
        <Switch
          checked={enabled}
          disabled={busy}
          onCheckedChange={(checked) => setCompat.mutate(checked)}
          aria-label={t("pluginCompatEntryLabel")}
        />
      </div>
    </div>
  );
}

function CodexPluginCompatEntry({
  onNavigateToSettings,
}: {
  onNavigateToSettings?: () => void;
}) {
  const { t } = useTranslation();
  const { data: compatStatus } = useCodexPluginCompatStatusQuery();
  const setCompat = useSetCodexPluginCompatMutation();

  const enabled = !!compatStatus?.enabled;
  const busy = setCompat.isPending;

  return (
    <div className="rounded-lg border border-border/60 bg-muted/30 px-3 py-2.5">
      <div className="flex items-center justify-between">
        {/* Left: icon + label — clickable to navigate to settings */}
        {onNavigateToSettings ? (
          <button
            type="button"
            onClick={onNavigateToSettings}
            className="flex items-center gap-2.5 min-w-0 group hover:opacity-80 transition-opacity"
          >
            <Puzzle className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
            <span className="text-sm font-medium">
              {t("pluginCompatEntryLabel")}
            </span>
            <ChevronRight className="h-3.5 w-3.5 shrink-0 text-muted-foreground/50 group-hover:text-muted-foreground transition-colors" />
          </button>
        ) : (
          <div className="flex items-center gap-2.5 min-w-0">
            <Puzzle className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
            <span className="text-sm font-medium">
              {t("pluginCompatEntryLabel")}
            </span>
          </div>
        )}

        {/* Right: toggle only */}
        <Switch
          checked={enabled}
          disabled={busy}
          onCheckedChange={(checked) => setCompat.mutate(checked)}
          aria-label={t("pluginCompatEntryLabel")}
        />
      </div>
    </div>
  );
}

