import React from "react";
import { createRoot } from "react-dom/client";
import { QueryClientProvider } from "@tanstack/react-query";
import { TooltipProvider } from "@/components/ui/tooltip";
import { ErrorBoundary } from "@/components/common/error-boundary";
import { queryClient } from "@/lib/query/client";
import { MonitorWidgetApp } from "@/components/monitor-widget/monitor-widget-app";
import { ComposerPet } from "@/components/composer-pet";
import "@/i18n";
import "@/index.css";

// The passive overlay needs no IPC permissions. Only its local fragment changes.
function PetOverlay() {
  const [running, setRunning] = React.useState(false);
  React.useEffect(() => {
    const sync = () => setRunning(location.hash === "#running");
    window.addEventListener("hashchange", sync);
    sync();
    return () => window.removeEventListener("hashchange", sync);
  }, []);
  return <ComposerPet running={running} />;
}

const overlay = new URLSearchParams(location.search).get("window") === "target-overlay";
createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    {overlay ? <PetOverlay /> : <ErrorBoundary>
      <QueryClientProvider client={queryClient}>
        <TooltipProvider delayDuration={300}>
          <MonitorWidgetApp />
        </TooltipProvider>
      </QueryClientProvider>
    </ErrorBoundary>}
  </React.StrictMode>
);
