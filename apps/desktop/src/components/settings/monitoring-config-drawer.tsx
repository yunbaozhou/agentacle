import { useEffect, useState } from "react";
import { widgetDestination } from "@/lib/workbench";
import { useTranslation } from "react-i18next";
import { Monitor, Satellite, Volume2, X } from "lucide-react";
import { toast } from "sonner";

import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { cn } from "@/lib/utils";
import { v2Api, type MonitorSoundKind } from "@/lib/v2-api";
import {
  useSetWidgetPreferencesMutation,
  useWidgetPreferencesQuery,
} from "@/lib/query/v2-hooks";
import { MonitorEndpointsBody } from "@/components/settings/monitor-endpoints-card";

interface MonitoringConfigDrawerProps {
  open: boolean;
  onClose: () => void;
}

const SIDEBAR_WIDTH = 240;
const SIDEBAR_COLLAPSED_WIDTH = 56;

export function MonitoringConfigDrawer({
  open,
  onClose,
}: MonitoringConfigDrawerProps) {
  const { t } = useTranslation();
  const { data: widgetPreferences, isLoading: widgetLoading } =
    useWidgetPreferencesQuery();
  const setWidgetPreferences = useSetWidgetPreferencesMutation();
  const [soundVolumeDraft, setSoundVolumeDraft] = useState(0.65);
  const [sidebarWidth, setSidebarWidth] = useState(SIDEBAR_WIDTH);

  useEffect(() => {
    if (widgetPreferences) setSoundVolumeDraft(widgetPreferences.soundVolume);
  }, [widgetPreferences?.soundVolume]);

  // Track sidebar width for drawer sizing.
  useEffect(() => {
    const stored = localStorage.getItem("agentacle-sidebar-collapsed");
    setSidebarWidth(stored === "true" ? SIDEBAR_COLLAPSED_WIDTH : SIDEBAR_WIDTH);

    const handleStorage = (e: StorageEvent) => {
      if (e.key === "agentacle-sidebar-collapsed") {
        setSidebarWidth(
          e.newValue === "true" ? SIDEBAR_COLLAPSED_WIDTH : SIDEBAR_WIDTH
        );
      }
    };
    window.addEventListener("storage", handleStorage);
    return () => window.removeEventListener("storage", handleStorage);
  }, []);

  useEffect(() => {
    const interval = setInterval(() => {
      const stored = localStorage.getItem("agentacle-sidebar-collapsed");
      const next = stored === "true" ? SIDEBAR_COLLAPSED_WIDTH : SIDEBAR_WIDTH;
      setSidebarWidth((prev) => (prev !== next ? next : prev));
    }, 300);
    return () => clearInterval(interval);
  }, []);

  return (
    <Sheet
      open={open}
      onOpenChange={(isOpen) => {
        if (!isOpen) onClose();
      }}
    >
      <SheetContent
        side="right"
        hideClose
        className="gap-0 p-0"
        aria-describedby={undefined}
        style={{
          width: `calc(100vw - ${sidebarWidth}px)`,
          maxWidth: `calc(100vw - ${sidebarWidth}px)`,
        }}
      >
        {/* Header */}
        <div className="flex items-center justify-between border-b px-5 py-3">
          <div className="flex items-center gap-2">
            <Monitor className="h-4 w-4 text-muted-foreground" />
            <SheetTitle>{t("monitoringDrawerTitle")}</SheetTitle>
          </div>
          <Button
            variant="ghost"
            size="icon"
            className="h-8 w-8"
            onClick={onClose}
            aria-label={t("close")}
          >
            <X className="h-4 w-4" />
          </Button>
        </div>

        {/* Scrollable body */}
        <div className="flex-1 overflow-y-auto px-5 py-4 space-y-4">
          {/* Section 1: Widget Settings */}
          <section className="space-y-4">
            <div className="flex items-start justify-between gap-4">
              <div>
                <p className="text-sm font-medium">{t("widgetEnable")}</p>
                <p className="text-xs text-muted-foreground">
                  {t("widgetEnableDesc")}
                </p>
              </div>
              <Switch
                checked={widgetPreferences?.enabled ?? false}
                disabled={
                  widgetLoading ||
                  setWidgetPreferences.isPending ||
                  !widgetPreferences
                }
                onCheckedChange={(enabled) =>
                  widgetPreferences &&
                  setWidgetPreferences.mutate({
                    ...widgetPreferences,
                    enabled,
                  })
                }
                aria-label={t("widgetEnable")}
              />
            </div>

            {navigator.platform.includes("Win") && <div className="flex items-start justify-between gap-4 border-t border-border/60 pt-4">
              <div>
                <p className="text-sm font-medium">{t("widgetWorkBuddyOverlay")}</p>
                <p className="text-xs text-muted-foreground">
                  {t("widgetWorkBuddyOverlayDesc")}
                </p>
              </div>
              <Switch
                checked={widgetPreferences?.workbuddyOverlay ?? false}
                disabled={widgetLoading || setWidgetPreferences.isPending || !widgetPreferences}
                onCheckedChange={(workbuddyOverlay) =>
                  widgetPreferences && setWidgetPreferences.mutate({ ...widgetPreferences, workbuddyOverlay }, {
                    onError: () => toast.error(t("wb.failed")),
                  })
                }
                aria-label={t("widgetWorkBuddyOverlay")}
              />
            </div>}

            <label className="flex items-center justify-between gap-4 border-t border-border/60 pt-4 text-sm font-medium">
              {t("widgetDestination")}
              <select className="rounded-md border bg-background px-2 py-1.5 text-sm"
                defaultValue={localStorage.getItem(widgetDestination) ?? "chat"}
                onChange={e => localStorage.setItem(widgetDestination, e.target.value)}>
                <option value="chat">{t("widgetChat")}</option>
                <option value="agent">{t("widgetAgent")}</option>
              </select>
            </label>

            <div className="flex items-start justify-between gap-4 border-t border-border/60 pt-4">
              <div>
                <p className="text-sm font-medium">{t("widgetTrayStatus")}</p>
                <p className="text-xs text-muted-foreground">
                  {t("widgetTrayStatusDesc")}
                </p>
              </div>
              <Switch
                checked={widgetPreferences?.trayStatusEnabled ?? false}
                disabled={
                  widgetLoading ||
                  setWidgetPreferences.isPending ||
                  !widgetPreferences
                }
                onCheckedChange={(trayStatusEnabled) =>
                  widgetPreferences &&
                  setWidgetPreferences.mutate({
                    ...widgetPreferences,
                    trayStatusEnabled,
                  })
                }
                aria-label={t("widgetTrayStatus")}
              />
            </div>

            <div className="flex items-start justify-between gap-4 border-t border-border/60 pt-4">
              <div>
                <p className="text-sm font-medium">{t("widgetSoundEnable")}</p>
                <p className="text-xs text-muted-foreground">
                  {t("widgetSoundEnableDesc")}
                </p>
              </div>
              <Switch
                checked={widgetPreferences?.soundEnabled ?? false}
                disabled={
                  widgetLoading ||
                  setWidgetPreferences.isPending ||
                  !widgetPreferences
                }
                onCheckedChange={(soundEnabled) =>
                  widgetPreferences &&
                  setWidgetPreferences.mutate({
                    ...widgetPreferences,
                    soundEnabled,
                  })
                }
                aria-label={t("widgetSoundEnable")}
              />
            </div>

            {widgetPreferences?.soundEnabled && (
              <div className="space-y-3 border-t border-border/60 pt-4">
                <div className="flex items-center gap-3">
                  <Volume2
                    className="h-4 w-4 shrink-0 text-muted-foreground"
                    strokeWidth={1.5}
                  />
                  <label
                    htmlFor="drawer-sound-volume"
                    className="text-xs font-medium text-muted-foreground"
                  >
                    {t("widgetSoundVolume")}
                  </label>
                  <input
                    id="drawer-sound-volume"
                    type="range"
                    min="0.1"
                    max="1"
                    step="0.05"
                    value={soundVolumeDraft}
                    onChange={(event) =>
                      setSoundVolumeDraft(
                        Number(event.currentTarget.value)
                      )
                    }
                    onPointerUp={() =>
                      setWidgetPreferences.mutate({
                        ...widgetPreferences,
                        soundVolume: soundVolumeDraft,
                      })
                    }
                    onKeyUp={() =>
                      setWidgetPreferences.mutate({
                        ...widgetPreferences,
                        soundVolume: soundVolumeDraft,
                      })
                    }
                    className="h-1.5 min-w-0 flex-1 cursor-pointer accent-primary"
                    aria-label={t("widgetSoundVolume")}
                  />
                  <span className="w-9 text-right font-mono text-[11px] text-muted-foreground">
                    {Math.round(soundVolumeDraft * 100)}%
                  </span>
                </div>

                <div className="grid gap-1.5">
                  <SoundPreference
                    color="bg-sky-500"
                    label={t("widgetSoundRunning")}
                    kind="running"
                    checked={widgetPreferences.soundRunning}
                    disabled={setWidgetPreferences.isPending}
                    volume={soundVolumeDraft}
                    onChange={(soundRunning) =>
                      setWidgetPreferences.mutate({
                        ...widgetPreferences,
                        soundRunning,
                      })
                    }
                  />
                  <SoundPreference
                    color="bg-amber-500"
                    label={t("widgetSoundWaiting")}
                    kind="waiting"
                    checked={widgetPreferences.soundWaiting}
                    disabled={setWidgetPreferences.isPending}
                    volume={soundVolumeDraft}
                    onChange={(soundWaiting) =>
                      setWidgetPreferences.mutate({
                        ...widgetPreferences,
                        soundWaiting,
                      })
                    }
                  />
                  <SoundPreference
                    color="bg-emerald-500"
                    label={t("widgetSoundCompleted")}
                    kind="completed"
                    checked={widgetPreferences.soundCompleted}
                    disabled={setWidgetPreferences.isPending}
                    volume={soundVolumeDraft}
                    onChange={(soundCompleted) =>
                      setWidgetPreferences.mutate({
                        ...widgetPreferences,
                        soundCompleted,
                      })
                    }
                  />
                  <SoundPreference
                    color="bg-red-500"
                    label={t("widgetSoundError")}
                    kind="error"
                    checked={widgetPreferences.soundError}
                    disabled={setWidgetPreferences.isPending}
                    volume={soundVolumeDraft}
                    onChange={(soundError) =>
                      setWidgetPreferences.mutate({
                        ...widgetPreferences,
                        soundError,
                      })
                    }
                  />
                  <SoundPreference
                    color="bg-slate-500"
                    label={t("widgetSoundCancelled")}
                    kind="cancelled"
                    checked={widgetPreferences.soundCancelled}
                    disabled={setWidgetPreferences.isPending}
                    volume={soundVolumeDraft}
                    onChange={(soundCancelled) =>
                      setWidgetPreferences.mutate({
                        ...widgetPreferences,
                        soundCancelled,
                      })
                    }
                  />
                </div>
              </div>
            )}

            {widgetPreferences?.enabled && (
              <div className="space-y-4 border-t border-border/60 pt-4">
                <div className="space-y-2">
                  <p className="text-xs font-medium text-muted-foreground">
                    {t("widgetDisplayMode")}
                  </p>
                  <div className="flex gap-2">
                    {(["standard", "strip"] as const).map((mode) => (
                      <Button
                        key={mode}
                        variant={
                          widgetPreferences.mode === mode
                            ? "default"
                            : "outline"
                        }
                        size="sm"
                        className="flex-1"
                        disabled={setWidgetPreferences.isPending}
                        onClick={() =>
                          setWidgetPreferences.mutate({
                            ...widgetPreferences,
                            mode,
                          })
                        }
                      >
                        {t(
                          mode === "standard"
                            ? "widgetModeStandard"
                            : "widgetModeStrip"
                        )}
                      </Button>
                    ))}
                  </div>
                </div>

                <WidgetToggle
                  label={t("widgetAlwaysOnTop")}
                  checked={widgetPreferences.alwaysOnTop}
                  disabled={setWidgetPreferences.isPending}
                  onChange={(alwaysOnTop) =>
                    setWidgetPreferences.mutate({
                      ...widgetPreferences,
                      alwaysOnTop,
                    })
                  }
                />
                <WidgetToggle
                  label={t("widgetAutoSnap")}
                  checked={widgetPreferences.autoSnap}
                  disabled={setWidgetPreferences.isPending}
                  onChange={(autoSnap) =>
                    setWidgetPreferences.mutate({
                      ...widgetPreferences,
                      autoSnap,
                    })
                  }
                />
              </div>
            )}

            <div className="border-t border-border/60 pt-4">
              <p className="mb-2 text-xs font-medium text-muted-foreground">
                {t("widgetColorLegendTitle")}
              </p>
              <div className="grid grid-cols-2 gap-x-4 gap-y-2 sm:grid-cols-3">
                <WidgetColorMeaning
                  color="bg-sky-500"
                  label={t("widgetColorRunning")}
                />
                <WidgetColorMeaning
                  color="bg-amber-500"
                  label={t("widgetColorWaiting")}
                />
                <WidgetColorMeaning
                  color="bg-red-500"
                  label={t("widgetColorError")}
                />
                <WidgetColorMeaning
                  color="bg-emerald-500"
                  label={t("widgetColorCompleted")}
                />
                <WidgetColorMeaning
                  color="bg-slate-500"
                  label={t("widgetColorInactive")}
                />
              </div>
              <p className="mt-3 text-[11px] leading-relaxed text-muted-foreground">
                {t("widgetVisibilityNote")}
              </p>
            </div>
          </section>

          <div className="border-t" />

          {/* Section 2: Monitor Endpoints */}
          <section className="space-y-4">
            <div className="flex items-center gap-2">
              <Satellite className="h-4 w-4 text-muted-foreground" />
              <h3 className="text-sm font-semibold">
                {t("monitorEndpointTitle")}
              </h3>
            </div>
            <MonitorEndpointsBody />
          </section>
        </div>
      </SheetContent>
    </Sheet>
  );
}

/* ─── Helper sub-components ─── */

function WidgetColorMeaning({
  color,
  label,
}: {
  color: string;
  label: string;
}) {
  return (
    <div className="flex items-center gap-2 text-xs text-muted-foreground">
      <span
        className={cn(
          "h-2.5 w-2.5 shrink-0 rounded-full ring-2 ring-background",
          color
        )}
      />
      <span>{label}</span>
    </div>
  );
}

function WidgetToggle({
  label,
  checked,
  disabled,
  onChange,
}: {
  label: string;
  checked: boolean;
  disabled: boolean;
  onChange: (checked: boolean) => void;
}) {
  return (
    <div className="flex items-center justify-between gap-4">
      <p className="text-sm text-muted-foreground">{label}</p>
      <Switch
        checked={checked}
        disabled={disabled}
        onCheckedChange={onChange}
        aria-label={label}
      />
    </div>
  );
}

function SoundPreference({
  color,
  label,
  kind,
  checked,
  disabled,
  volume,
  onChange,
}: {
  color: string;
  label: string;
  kind: MonitorSoundKind;
  checked: boolean;
  disabled: boolean;
  volume: number;
  onChange: (checked: boolean) => void;
}) {
  const { t } = useTranslation();

  function preview() {
    v2Api.previewMonitorSound(kind, volume).catch((error) => {
      toast.error(t("widgetSoundPreviewFailed"), { description: String(error) });
    });
  }

  return (
    <div className="flex min-h-9 items-center gap-2 rounded-md px-2 transition-colors hover:bg-muted/50">
      <span
        className={cn(
          "h-2.5 w-2.5 shrink-0 rounded-full ring-2 ring-background",
          color
        )}
      />
      <span className="min-w-0 flex-1 truncate text-xs text-muted-foreground">
        {label}
      </span>
      <Button
        type="button"
        variant="ghost"
        size="sm"
        className="h-7 px-2 text-xs"
        onClick={preview}
        aria-label={t("widgetSoundPreviewLabel", { state: label })}
      >
        {t("widgetSoundPreview")}
      </Button>
      <Switch
        checked={checked}
        disabled={disabled}
        onCheckedChange={onChange}
        aria-label={label}
      />
    </div>
  );
}
