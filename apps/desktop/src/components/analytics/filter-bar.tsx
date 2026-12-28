import { useTranslation } from "react-i18next";
import { ChevronDown, X, Check } from "lucide-react";
import * as Popover from "@radix-ui/react-popover";
import { cn } from "@/lib/utils";
import type { TimeRange } from "@/lib/v2-api";

interface MultiSelectProps {
  label: string;
  options: string[];
  selected: string[];
  onChange: (selected: string[]) => void;
  allLabel: string;
}

function MultiSelect({
  label,
  options,
  selected,
  onChange,
  allLabel,
}: MultiSelectProps) {
  const { t } = useTranslation();
  const isAll = selected.length === 0;
  const displayText = isAll
    ? allLabel
    : selected.length === 1
      ? selected[0]
      : `${selected.length}`;

  function toggle(value: string) {
    if (selected.includes(value)) {
      onChange(selected.filter((v) => v !== value));
    } else {
      onChange([...selected, value]);
    }
  }

  function clear() {
    onChange([]);
  }

  return (
    <Popover.Root>
      <Popover.Trigger asChild>
        <button
          type="button"
          className={cn(
            "flex items-center gap-1.5 rounded-lg border bg-background px-3 py-1.5 text-sm",
            "transition-colors hover:bg-muted",
            !isAll && "border-primary/40 bg-primary/5"
          )}
        >
          <span className="text-muted-foreground">{label}</span>
          <span className="font-medium max-w-[120px] truncate">
            {displayText}
          </span>
          {!isAll && (
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                clear();
              }}
              className="ml-0.5 rounded-sm text-muted-foreground/60 hover:text-foreground"
            >
              <X className="h-3 w-3" />
            </button>
          )}
          <ChevronDown className="h-3.5 w-3.5 text-muted-foreground/60" />
        </button>
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content
          align="start"
          sideOffset={4}
          className="z-50 min-w-[180px] max-w-[280px] rounded-lg border bg-popover p-1.5 shadow-md animate-in fade-in-0 zoom-in-95"
        >
          <div className="max-h-[240px] overflow-y-auto scrollbar-hidden">
            {options.length === 0 && (
              <div className="px-3 py-2 text-xs text-muted-foreground">
                —
              </div>
            )}
            {options.map((opt) => {
              const isSelected = selected.includes(opt);
              return (
                <button
                  key={opt}
                  type="button"
                  onClick={() => toggle(opt)}
                  className={cn(
                    "flex w-full items-center gap-2 rounded-md px-3 py-1.5 text-sm transition-colors",
                    "hover:bg-muted",
                    isSelected && "bg-primary/10 font-medium"
                  )}
                >
                  <div
                    className={cn(
                      "flex h-4 w-4 shrink-0 items-center justify-center rounded border transition-colors",
                      isSelected
                        ? "border-primary bg-primary text-primary-foreground"
                        : "border-muted-foreground/30"
                    )}
                  >
                    {isSelected && <Check className="h-3 w-3" />}
                  </div>
                  <span className="truncate">{opt}</span>
                </button>
              );
            })}
          </div>
          {!isAll && (
            <div className="border-t border-border/50 mt-1 pt-1">
              <button
                type="button"
                onClick={clear}
                className="w-full rounded-md px-3 py-1.5 text-xs text-muted-foreground hover:bg-muted transition-colors"
              >
                {t("analyticsFilterAll")}
              </button>
            </div>
          )}
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}

// ── Time range buttons ──

const TIME_RANGES: Array<{ value: TimeRange; labelKey: string }> = [
  { value: "today", labelKey: "analyticsTimeToday" },
  { value: "7days", labelKey: "analyticsTime7Days" },
  { value: "30days", labelKey: "analyticsTime30Days" },
];

interface TimeRangeButtonsProps {
  value: TimeRange;
  onChange: (value: TimeRange) => void;
}

export function TimeRangeButtons({ value, onChange }: TimeRangeButtonsProps) {
  const { t } = useTranslation();
  return (
    <div className="flex rounded-lg border bg-background p-0.5">
      {TIME_RANGES.map((tr) => (
        <button
          key={tr.value}
          type="button"
          onClick={() => onChange(tr.value)}
          className={cn(
            "rounded-md px-3 py-1 text-sm font-medium transition-all",
            value === tr.value
              ? "bg-primary text-primary-foreground shadow-sm"
              : "text-muted-foreground hover:text-foreground"
          )}
        >
          {t(tr.labelKey)}
        </button>
      ))}
    </div>
  );
}

// ── Exported filter bar ──

interface FilterBarProps {
  timeRange: TimeRange;
  onTimeRangeChange: (value: TimeRange) => void;
  agents: string[];
  selectedAgents: string[];
  onAgentsChange: (value: string[]) => void;
  providers: string[];
  selectedProviders: string[];
  onProvidersChange: (value: string[]) => void;
  models: string[];
  selectedModels: string[];
  onModelsChange: (value: string[]) => void;
  runtimes: string[];
  selectedRuntimes: string[];
  onRuntimesChange: (value: string[]) => void;
}

export function FilterBar({
  timeRange,
  onTimeRangeChange,
  agents,
  selectedAgents,
  onAgentsChange,
  providers,
  selectedProviders,
  onProvidersChange,
  models,
  selectedModels,
  onModelsChange,
  runtimes,
  selectedRuntimes,
  onRuntimesChange,
}: FilterBarProps) {
  const { t } = useTranslation();

  return (
    <div className="flex flex-wrap items-center gap-2">
      <TimeRangeButtons value={timeRange} onChange={onTimeRangeChange} />
      <div className="h-5 w-px bg-border mx-1" />
      <MultiSelect
        label={t("analyticsFilterAgent")}
        options={agents}
        selected={selectedAgents}
        onChange={onAgentsChange}
        allLabel={t("analyticsFilterAll")}
      />
      <MultiSelect
        label={t("analyticsFilterProvider")}
        options={providers}
        selected={selectedProviders}
        onChange={onProvidersChange}
        allLabel={t("analyticsFilterAll")}
      />
      <MultiSelect
        label={t("analyticsFilterModel")}
        options={models}
        selected={selectedModels}
        onChange={onModelsChange}
        allLabel={t("analyticsFilterAll")}
      />
      <MultiSelect
        label={t("analyticsFilterRuntime")}
        options={runtimes}
        selected={selectedRuntimes}
        onChange={onRuntimesChange}
        allLabel={t("analyticsFilterAll")}
      />
    </div>
  );
}
