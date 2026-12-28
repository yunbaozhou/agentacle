import { useEffect, useState } from "react";
import { Sheet, SheetContent } from "@/components/ui/sheet";
import { AddRuntimeForm } from "@/components/runtimes/add-runtime-form";
import type { Runtime } from "@/lib/v2-api";

interface EditRuntimeDrawerProps {
  open: boolean;
  agentId: string;
  agentName?: string;
  runtime: Runtime | null;
  /** Pre-select a specific provider instance when adding. */
  defaultProviderInstanceId?: string;
  onClose: () => void;
  onSaved: () => void;
}

/** Width of the sidebar in its expanded state. */
const SIDEBAR_WIDTH = 240;
/** Width of the sidebar in its collapsed state. */
const SIDEBAR_COLLAPSED_WIDTH = 56;

/**
 * A right-side drawer that hosts the add/edit runtime form.
 * Width spans from the right edge to the left sidebar border,
 * keeping the sidebar visible behind a semi-transparent overlay.
 */
export function EditRuntimeDrawer({
  open,
  agentId,
  agentName,
  runtime,
  defaultProviderInstanceId,
  onClose,
  onSaved,
}: EditRuntimeDrawerProps) {
  const [sidebarWidth, setSidebarWidth] = useState(SIDEBAR_WIDTH);

  // Track the sidebar's actual width (it can be toggled via Ctrl+B).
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

  // Also listen for Ctrl+B via polling the DOM attribute (sidebar uses localStorage).
  useEffect(() => {
    const interval = setInterval(() => {
      const stored = localStorage.getItem("agentacle-sidebar-collapsed");
      const next = stored === "true" ? SIDEBAR_COLLAPSED_WIDTH : SIDEBAR_WIDTH;
      setSidebarWidth((prev) => (prev !== next ? next : prev));
    }, 300);
    return () => clearInterval(interval);
  }, []);

  if (!agentId) return null;

  return (
    <Sheet open={open} onOpenChange={(isOpen) => { if (!isOpen) onClose(); }}>
      <SheetContent
        side="right"
        hideClose
        aria-describedby={undefined}
        className="p-0"
        style={{
          width: `calc(100vw - ${sidebarWidth}px)`,
          maxWidth: `calc(100vw - ${sidebarWidth}px)`,
        }}
      >
        <AddRuntimeForm
          agentId={agentId}
          agentName={agentName}
          runtime={runtime}
          defaultProviderInstanceId={defaultProviderInstanceId}
          onClose={onClose}
          onSaved={onSaved}
        />
      </SheetContent>
    </Sheet>
  );
}
