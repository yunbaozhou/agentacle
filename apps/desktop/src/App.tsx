import { lazy, Suspense, useState, useEffect, useCallback } from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { toast } from "sonner";
import { useQueryClient } from "@tanstack/react-query";
import { AppShell } from "@/components/layout/app-shell";
import { pages } from "@/components/layout/sidebar";
import { Workbench } from "@/components/dashboard/workbench";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";

// Only the workbench is needed at startup; every other page is fetched the
// first time it is opened.
const page = <M extends Record<K, React.ComponentType<any>>, K extends keyof M>(
  load: () => Promise<M>,
  name: K,
) => lazy(() => load().then((module) => ({ default: module[name] })));
const AgentsPage = page(() => import("@/components/agents/agents-page"), "AgentsPage");
const ProvidersPage = page(() => import("@/components/providers/providers-page"), "ProvidersPage");
const RuntimesPage = page(() => import("@/components/runtimes/runtimes-page"), "RuntimesPage");
const LogsPage = page(() => import("@/components/logs/logs-page"), "LogsPage");
const SettingsPage = page(() => import("@/components/settings/settings-page"), "SettingsPage");
const AnalyticsPage = page(() => import("@/components/analytics/analytics-page"), "AnalyticsPage");
const HelpPage = page(() => import("@/components/help/help-page"), "HelpPage");
import { receiveNavigation, type Destination } from "@/lib/workbench";

import { useTheme } from "@/hooks/use-theme";
import { v2Api } from "@/lib/v2-api";
import type { PageId } from "@/types";

export default function App() {
  useTheme();
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  const [activePage, setActivePage] = useState<PageId>(() => {
    // The value may be a page that no longer exists (the old accounts page).
    const saved = localStorage.getItem("agentacle-last-page");
    if (saved === "accounts") return "providers";
    return (saved as PageId | null) || "dashboard";
  });
  const [providerAgentFilter, setProviderAgentFilter] = useState<string>();



  const [target, setTarget] = useState<Destination>();
  const handleNavigate = useCallback((page: PageId) => {
    setTarget(undefined);
    setActivePage(page);
    localStorage.setItem("agentacle-last-page", page);
  }, []);

  useEffect(() => receiveNavigation((destination) => {
    handleNavigate(destination.page);
    setTarget(destination);
    if (destination.page === "providers" || destination.page === "runtimes") {
      setProviderAgentFilter(destination.scope?.agentId);
    }
  }), [handleNavigate]);

  // Listen for tray runtime switch events
  useEffect(() => {
    const unlisten = listen<string>("tray-runtime-switched", (event) => {
      const runtimeName = event.payload;
      toast.success(t("trayRuntimeSwitched", { name: runtimeName }));
      // Invalidate runtime queries to refresh the list
      queryClient.invalidateQueries({ queryKey: ["v2", "runtimes"] });
    });

    return () => {
      unlisten.then(fn => fn());
    };
  }, [t, queryClient]);

  // Sync locale to Rust backend on app startup and keep <html lang> in sync
  useEffect(() => {
    const currentLocale = i18n.language;
    v2Api.setLocale(currentLocale).catch(() => {
      // Best-effort, ignore errors
    });
    document.documentElement.lang = currentLocale;
  }, [i18n.language]);

  const handleNavigateToProviders = useCallback(
    (agentId?: string) => {
      setProviderAgentFilter(agentId);
      handleNavigate("providers");
    },
    [handleNavigate]
  );

  // Keyboard shortcuts: Cmd/Ctrl + page index
  useEffect(() => {
    function handleKeyDown(e: KeyboardEvent) {
      if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey) {
        if(document.querySelector("dialog[open], [role=dialog], [role=alertdialog]"))return;
        const idx = parseInt(e.key, 10);
        if (idx >= 1 && idx <= 8) {
          e.preventDefault();
          handleNavigate(pages[idx - 1].id);
        }
      }
    }
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [handleNavigate]);

  useEffect(() => {
    const unlisten = getCurrentWebviewWindow().listen("chat-providers", () => {
      setProviderAgentFilter(undefined);
      handleNavigate("providers");
    });
    return () => { void unlisten.then(fn => fn()); };
  }, [handleNavigate]);

  return (
    <AppShell activePage={activePage} onNavigate={handleNavigate}>
      <Suspense fallback={null}>
      {activePage === "dashboard" && (
        <Workbench scope={target?.scope} onChat={(session, create) => {
          void v2Api.openChat(session, create).catch(() => toast.error(t("wb.openFailed")));
        }} />
      )}
      {activePage === "agents" && (
        <AgentsPage
          onAddProvider={(agentId) => {handleNavigateToProviders(agentId);setTarget({page:"providers",createConnection:true})}}
          onNavigateProviders={(agentId) => handleNavigateToProviders(agentId)}
        />
      )}
      {activePage === "providers" && (
        <ProvidersPage initialAgentId={providerAgentFilter} initialAdd={target?.createConnection} onAgentChange={setProviderAgentFilter} />
      )}
      {activePage === "runtimes" && <RuntimesPage initial={target} initialAgentId={providerAgentFilter} onAgentChange={setProviderAgentFilter} />}
      {activePage === "analytics" && <AnalyticsPage target={target} />}
      {activePage === "logs" && <LogsPage target={target} />}
      {activePage === "help" && <HelpPage />}

      {activePage === "settings" && <SettingsPage plugins={target?.section==="plugins"} />}
      </Suspense>


    </AppShell>
  );
}
