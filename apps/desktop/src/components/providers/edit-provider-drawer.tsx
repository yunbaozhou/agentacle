import { Sheet, SheetContent } from "@/components/ui/sheet";
import { AddProviderSheet } from "@/components/providers/add-provider-sheet";
import type { ProviderInstance, ProviderTemplate, V2Agent } from "@/lib/v2-api";

interface EditProviderDrawerProps {
  open: boolean;
  agent: V2Agent | null;
  agents: V2Agent[];
  preferredAgent?: string;
  templates: ProviderTemplate[];
  editingInstance: ProviderInstance | null;
  onClose: () => void;
  onSaved: () => void;
}

export function EditProviderDrawer({
  open,
  agent,
  agents,
  preferredAgent,
  templates,
  editingInstance,
  onClose,
  onSaved,
}: EditProviderDrawerProps) {
  if (!agent) return null;

  return (
    <Sheet open={open} onOpenChange={(isOpen) => { if (!isOpen) onClose(); }}>
      <SheetContent
        side="right"
        hideClose
        aria-describedby={undefined}
        className="max-w-4xl overflow-hidden p-0"
      >
        <AddProviderSheet
          agent={agent}
          agents={agents}
          preferredAgent={preferredAgent}
          templates={templates}
          editingInstance={editingInstance}
          onClose={onClose}
          onSaved={onSaved}
        />
      </SheetContent>
    </Sheet>
  );
}
