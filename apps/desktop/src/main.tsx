import React from "react";
import { createRoot } from "react-dom/client";
import { QueryClientProvider } from "@tanstack/react-query";
import { TooltipProvider } from "@/components/ui/tooltip";
import { AppToaster } from "@/components/ui/sonner";
import { ErrorBoundary } from "@/components/common/error-boundary";
import { queryClient } from "@/lib/query/client";
import App from "./App";
import "@/i18n";
import "@/index.css";

// The monitor widget has its own entry (widget.html / widget.tsx).
const surface = new URLSearchParams(window.location.search).get("window");
// Keep transcript parsing out of the workbench startup bundle.
const SessionChat = React.lazy(() => import("@/components/dashboard/session-chat")
  .then(module => ({ default: module.SessionChat })));

createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <ErrorBoundary>
      <QueryClientProvider client={queryClient}>
        <TooltipProvider delayDuration={300}>
          {surface === "session-chat" ? (
            <React.Suspense fallback={<div className="rd-empty" aria-busy="true"><div className="size-5 animate-spin rounded-full border-2 border-primary border-t-transparent"/></div>}>
              <SessionChat />
            </React.Suspense>
          ) : <App />}
          <AppToaster position="bottom-right" closeButton />
        </TooltipProvider>
      </QueryClientProvider>
    </ErrorBoundary>
  </React.StrictMode>
);
