import { useState } from "react";
import type { TFunction } from "i18next";
import { Puzzle, Info } from "lucide-react";

import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";
import { ClaudePluginTab } from "./claude-plugin-tab";
import { CodexPluginTab } from "./codex-plugin-tab";
import { GeminiPluginTab } from "./gemini-plugin-tab";

type PluginTab = "claude" | "codex" | "gemini";

interface PluginCompatCardProps {
  t: TFunction;
}

export function PluginCompatCard({ t }: PluginCompatCardProps) {
  const [activeTab, setActiveTab] = useState<PluginTab>("claude");

  return (
    <Card>
      <CardHeader className="pb-3">
        <CardTitle className="flex items-center gap-2 text-base">
          <Puzzle className="h-4 w-4 text-muted-foreground" />
          {t("pluginCompatSectionTitle")}
          <SectionInfoTooltip content={t("pluginCompatDesc")} />
        </CardTitle>
      </CardHeader>
      <CardContent className="space-y-4">
        {/* Tab navigation */}
        <div className="flex border-b border-border">
          <TabButton
            active={activeTab === "claude"}
            onClick={() => setActiveTab("claude")}
            label={t("pluginTabClaude")}
          />
          <TabButton
            active={activeTab === "codex"}
            onClick={() => setActiveTab("codex")}
            label={t("pluginTabCodex")}
          />
          <TabButton
            active={activeTab === "gemini"}
            onClick={() => setActiveTab("gemini")}
            label={t("pluginTabGemini")}
          />
        </div>

        {/* Tab content */}
        {activeTab === "claude" && <ClaudePluginTab t={t} />}
        {activeTab === "codex" && <CodexPluginTab t={t} />}
        {activeTab === "gemini" && <GeminiPluginTab t={t} />}
      </CardContent>
    </Card>
  );
}

/* ─── Tab Button ─── */

function TabButton({
  active,
  onClick,
  label,
}: {
  active: boolean;
  onClick: () => void;
  label: string;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className={cn(
        "relative px-4 py-2 text-sm font-medium transition-colors",
        active
          ? "text-foreground"
          : "text-muted-foreground hover:text-foreground",
      )}
    >
      {label}
      {active && (
        <span className="absolute inset-x-0 bottom-0 h-0.5 bg-primary" />
      )}
    </button>
  );
}

/* ─── Info Tooltip ─── */

function SectionInfoTooltip({ content }: { content: React.ReactNode }) {
  return (
    <TooltipProvider delayDuration={200}>
      <Tooltip>
        <TooltipTrigger asChild>
          <Info className="ml-0.5 h-3.5 w-3.5 cursor-help text-muted-foreground/50 hover:text-muted-foreground transition-colors" />
        </TooltipTrigger>
        <TooltipContent
          side="bottom"
          className="max-w-xs text-xs leading-relaxed"
        >
          {content}
        </TooltipContent>
      </Tooltip>
    </TooltipProvider>
  );
}
