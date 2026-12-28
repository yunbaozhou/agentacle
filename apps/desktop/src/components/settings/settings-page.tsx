import { useState, useEffect, useMemo } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import type { LucideIcon } from "lucide-react";
import {
  ChevronRight,
  Download,
  Info,
  Minimize2,
  Monitor,
  Moon,
  Palette,
  Sun,
  Upload,
} from "lucide-react";
import { toast } from "sonner";
import { getVersion } from "@tauri-apps/api/app";

import { PageHeader } from "@/components/layout/page-header";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Switch } from "@/components/ui/switch";
import {
  Tooltip,
  TooltipTrigger,
  TooltipContent,
  TooltipProvider,
} from "@/components/ui/tooltip";
import { PluginCompatCard } from "@/components/settings/plugin-compat";
import { MonitoringConfigDrawer } from "@/components/settings/monitoring-config-drawer";
import { RuntimeOptionsCard } from "@/components/settings/runtime-options-card";
import { CcSwitchImportCard } from "@/components/settings/cc-switch-import-card";
import { useTheme } from "@/hooks/use-theme";
import { api } from "@/lib/api";
import { v2Api } from "@/lib/v2-api";
import {
  useCloseBehaviorQuery,
  useSetCloseBehaviorMutation,
  useWidgetPreferencesQuery,
  useSetWidgetPreferencesMutation,
  useMonitorEndpointsQuery,
} from "@/lib/query/v2-hooks";
import { cn } from "@/lib/utils";

export function SettingsPage({plugins=false}:{plugins?:boolean}) {
  const { t, i18n } = useTranslation();
  const { theme, setTheme } = useTheme();
  const { data: closeBehavior, isLoading: closeBehaviorLoading } = useCloseBehaviorQuery();
  const setCloseBehavior = useSetCloseBehaviorMutation();
  const { data: widgetPreferences } = useWidgetPreferencesQuery();
  const { data: endpoints } = useMonitorEndpointsQuery();
  const [monitoringDrawerOpen, setMonitoringDrawerOpen] = useState(false);

  const monitoringSummary = useMemo(() => {
    const parts: string[] = [];
    if (widgetPreferences?.enabled) parts.push(t("widgetEnable"));
    if (widgetPreferences?.trayStatusEnabled) parts.push(t("widgetTrayStatus"));
    if (widgetPreferences?.soundEnabled) parts.push(t("widgetSoundEnable"));
    if (endpoints && endpoints.length > 0) {
      parts.push(t("monitoringEntryEndpointCount", { count: endpoints.length }));
    }
    return parts.length > 0 ? parts.join(" · ") : t("monitoringEntryEmpty");
  }, [widgetPreferences, endpoints, t]);

  const closeToTray = closeBehavior?.closeToTray ?? true;

  const [appVersion, setAppVersion] = useState("…");
  useEffect(() => {
    getVersion().then(setAppVersion).catch(() => {});
  }, []);

  const setLanguage = (lang: "zh" | "en" | "ja") => {
    i18n.changeLanguage(lang);
    localStorage.setItem("agentacle-locale", lang);
    // Sync locale to Rust backend for tray menu i18n
    v2Api.setLocale(lang).then(() => {
      // Rebuild tray menu with new locale
      v2Api.rebuildTrayMenu();
    }).catch(() => {
      // Best-effort, ignore errors
    });
  };

  const [category,setCategory]=useState(plugins?"deck.plugin":"deck.general");
  return (
    <>
      <PageHeader title={t("settings")} description={t("settingsDesc")} />

<div className="rd-subpage">
<div className="rd-categories">
<button aria-pressed={category==="deck.general"} onClick={()=>setCategory("deck.general")}>{t("deck.general")}</button>
<button aria-pressed={category==="deck.monitor"} onClick={()=>setCategory("deck.monitor")}>{t("deck.monitor")}</button>
<button aria-pressed={category==="sc.settingsTitle"} onClick={()=>setCategory("sc.settingsTitle")}>{t("sc.settingsTitle")}</button>
<button aria-pressed={category==="deck.plugin"} onClick={()=>setCategory("deck.plugin")}>{t("deck.plugin")}</button>
<button aria-pressed={category==="dataBackup"} onClick={()=>setCategory("dataBackup")}>{t("dataBackup")}</button>
<button aria-pressed={category==="deck.about"} onClick={()=>setCategory("deck.about")}>{t("deck.about")}</button>
</div>
<div className="min-w-0 space-y-4">
{category==="deck.general" && <>
        {/* Card 1: Appearance */}
        <Card>
          <CardHeader className="pb-3">
            <CardTitle className="flex items-center gap-2 text-base">
              <Palette className="h-4 w-4 text-muted-foreground" />
              {t("appearance")}
            </CardTitle>
          </CardHeader>
          <CardContent className="space-y-4">
            <div className="space-y-2">
              <p className="text-xs font-medium text-muted-foreground">
                {t("theme")}
              </p>
              <div className="flex gap-2">
                {(
                  [
                    { value: "light", icon: Sun, label: t("lightMode") },
                    { value: "dark", icon: Moon, label: t("darkMode") },
                    { value: "system", icon: Monitor, label: t("systemMode") },
                  ] as const
                ).map((option) => {
                  const Icon = option.icon;
                  return (
                    <Button
                      key={option.value}
                      variant={theme === option.value ? "default" : "outline"}
                      size="sm"
                      onClick={() => setTheme(option.value)}
                      className={cn("flex-1 gap-2")}
                    >
                      <Icon className="h-4 w-4" />
                      {option.label}
                    </Button>
                  );
                })}
              </div>
            </div>

            <div className="space-y-2">
              <p className="text-xs font-medium text-muted-foreground">
                {t("language")}
              </p>
              <div className="flex gap-2">
                {[
                  { value: "zh" as const, label: "中文" },
                  { value: "en" as const, label: "English" },
                  { value: "ja" as const, label: "日本語" },
                ].map((option) => (
                  <Button
                    key={option.value}
                    variant={
                      i18n.language === option.value ? "default" : "outline"
                    }
                    size="sm"
                    onClick={() => setLanguage(option.value)}
                    className="flex-1"
                  >
                    {option.label}
                  </Button>
                ))}
              </div>
            </div>
          </CardContent>
        </Card>
        {/* Card 2: Close Behavior */}
        <Card>
          <CardHeader className="pb-3">
            <CardTitle className="flex items-center gap-2 text-base">
              <Minimize2 className="h-4 w-4 text-muted-foreground" />
              {t("settingsCloseBehavior")}
            </CardTitle>
          </CardHeader>
          <CardContent>
            <div className="flex items-start justify-between gap-4">
              <div>
                <p className="text-sm font-medium">{t("settingsCloseToTray")}</p>
                <p className="text-xs text-muted-foreground">
                  {t("settingsCloseToTrayDesc")}
                </p>
              </div>
              <Switch
                checked={closeToTray}
                disabled={closeBehaviorLoading || setCloseBehavior.isPending}
                onCheckedChange={(checked) => setCloseBehavior.mutate(checked)}
                aria-label={t("settingsCloseToTray")}
              />
            </div>
          </CardContent>
        </Card>

</>}
{category==="sc.settingsTitle" && <RuntimeOptionsCard />}
{category==="deck.monitor" && <>
        <HookControl />
        {/* Monitoring entry row */}
        <Card>
          <CardContent className="p-0">
            <button
              type="button"
              className="flex w-full items-center gap-3 px-4 py-3 text-left transition-colors hover:bg-muted/50"
              onClick={() => setMonitoringDrawerOpen(true)}
            >
              <Monitor className="h-4 w-4 shrink-0 text-muted-foreground" />
              <div className="min-w-0 flex-1">
                <p className="text-sm font-medium">{t("monitoringEntryLabel")}</p>
                <p className="truncate text-xs text-muted-foreground">{monitoringSummary}</p>
              </div>
              <ChevronRight className="h-4 w-4 shrink-0 text-muted-foreground" />
            </button>
          </CardContent>
        </Card>

</>}
{category==="deck.plugin" && <>
        {/* Card 3: Plugin Compatibility (Claude + Codex) */}
        <PluginCompatCard t={t} />

</>}
{category==="dataBackup" && <>
        <CcSwitchImportCard />
        {/* Card 4: Data Backup */}
        <Card>
          <CardHeader className="pb-3">
            <CardTitle className="flex items-center gap-2 text-base">
              <Download className="h-4 w-4 text-muted-foreground" />
              {t("dataBackup")}
              <SectionInfoTooltip content={t("exportDataDesc")} />
            </CardTitle>
          </CardHeader>
          <CardContent>
            <div className="flex gap-2">
              <SnapshotControls />
            </div>
          </CardContent>
        </Card>

</>}
{category==="deck.about" && <>
        {/* Card 6: About */}
        <Card>
          <CardHeader className="pb-3">
            <CardTitle className="flex items-center gap-2 text-base">
              {t("aboutSection")}
              <SectionInfoTooltip
                content={
                  <>
                    <p>{t("securityNote")}</p>
                    <p className="mt-1.5">{t("settingsSafety")}</p>
                  </>
                }
              />
            </CardTitle>
          </CardHeader>
          <CardContent>
            <StatusRow
              icon={Info}
              label={t("appVersion")}
              value={appVersion}
            />
          </CardContent>
        </Card>
</>}
</div></div>

      <MonitoringConfigDrawer
        open={monitoringDrawerOpen}
        onClose={() => setMonitoringDrawerOpen(false)}
      />
    </>
  );
}

/* ─── Section info tooltip (ⓘ icon after section title) ─── */

function SectionInfoTooltip({ content }: { content: React.ReactNode }) {
  return (
    <TooltipProvider delayDuration={200}>
      <Tooltip>
        <TooltipTrigger asChild>
          <Info className="ml-0.5 h-3.5 w-3.5 cursor-help text-muted-foreground/50 hover:text-muted-foreground transition-colors" />
        </TooltipTrigger>
        <TooltipContent side="bottom" className="max-w-xs text-xs leading-relaxed">
          {content}
        </TooltipContent>
      </Tooltip>
    </TooltipProvider>
  );
}

/* ─── StatusRow helper ─── */

function StatusRow({
  icon: Icon,
  label,
  value,
  valueClassName,
}: {
  icon: LucideIcon;
  label: string;
  value: string;
  valueClassName?: string;
}) {
  return (
    <div className="flex items-center justify-between gap-3 rounded-md px-3 py-2 transition-colors hover:bg-muted/50">
      <div className="flex min-w-0 items-center gap-2 text-sm text-muted-foreground">
        <Icon className="h-4 w-4 shrink-0" strokeWidth={1.5} />
        <span className="truncate">{label}</span>
      </div>
      <span className={cn("text-sm font-medium", valueClassName)}>{value}</span>
    </div>
  );
}

/* ─── Export / Import buttons ─── */

import { ConfirmDialog } from "@/components/common/confirm-dialog";
import { useQuery, useQueryClient } from "@tanstack/react-query";

export function HookControl({recovery = false}: {recovery?: boolean}) {
  const {t} = useTranslation();
  const {data} = useWidgetPreferencesQuery();
  const update = useSetWidgetPreferencesMutation();
  if (!data || (recovery && !data.projectHooks)) return null;
  return <div className="flex items-center justify-between gap-3 rounded-lg border p-4">
    <div>
      <h3 className="text-sm font-medium">{t("wb.hooks")}</h3>
      <p className="mt-1 text-xs text-muted-foreground">{t("wb.hookHint")}</p>
    </div>
    <Switch aria-label={t("wb.hooks")} checked={data.projectHooks} disabled={update.isPending}
      onCheckedChange={projectHooks => update.mutate({...data,projectHooks},{
        onError:error=>toast.error(t("wb.failed"),{description:String(error)})
      })}/>
  </div>;
}

export function SnapshotControls() {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const list = useQuery({queryKey:["snapshots"],queryFn:api.snapshots});
  const [selected, select] = useState("");
  const [restoring, setRestoring] = useState(false);
  const [busy, setBusy] = useState(false);
  return <div className="w-full space-y-3">
    <p className="text-xs text-muted-foreground">{t("exportDataDesc")}</p>
    <div className="flex flex-wrap items-center gap-2">
      <ExportButton t={t} saved={() => list.refetch()} />
      <select className="max-w-full rounded-md border bg-background p-2 text-xs" value={selected} onChange={e=>select(e.target.value)}>
        <option value="">{t(list.isError ? "wb.failed" : "wb.choose")}</option>
        {list.data?.map(name=><option key={name} value={name}>{name.replace(".sqlite3","")} UTC</option>)}
      </select>
      <Button variant="outline" size="sm" disabled={!selected || busy} onClick={() => setRestoring(true)}>
        <Upload className="mr-1 h-4 w-4"/>{t("importData")}
      </Button>
      <ConfirmDialog
        open={restoring}
        title={t("importData")}
        description={<><span className="mb-2 block font-mono text-xs text-foreground">{selected}</span>{t("wb.restore")}</>}
        tone="danger"
        confirmLabel={t("importData")}
        cancelLabel={t("cancel")}
        busy={busy}
        onCancel={() => setRestoring(false)}
        onConfirm={async () => {
          setBusy(true);
          try {
            await api.importData(selected);
            await qc.invalidateQueries();
            select("");
            toast.success(t("importSuccess"));
          } catch {toast.error(t("wb.rollback"));}
          finally {setBusy(false); setRestoring(false);}
        }}
      />
    </div>
  </div>;
}

function ExportButton({ t, saved }: { t: TFunction; saved: () => void }) {
  const [busy, setBusy] = useState(false);

  async function handleExport() {
    setBusy(true);
    try {
      const backupPath = await api.exportData();
      saved();
      toast.success(t("exportSuccess"), {
        description: backupPath,
        action: {
          label: t("openFolder"),
          onClick: () => api.revealInFolder(backupPath),
        },
      });
    } catch (err) {
      toast.error(t("exportFailed"), {
        description: String(err),
      });
    } finally {
      setBusy(false);
    }
  }

  return (
    <Button
      variant="outline"
      size="sm"
      onClick={handleExport}
      disabled={busy}
      className="flex-1 gap-2"
    >
      <Download className="h-4 w-4" />
      {busy ? t("exporting") : t("exportData")}
    </Button>
  );
}
