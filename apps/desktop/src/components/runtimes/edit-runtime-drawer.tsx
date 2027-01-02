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
  quickName?: string;
  onClose: () => void;
  onSaved: () => void;
}

export function EditRuntimeDrawer({
  open,
  agentId,
  agentName,
  runtime,
  defaultProviderInstanceId,
  quickName,
  onClose,
  onSaved,
}: EditRuntimeDrawerProps) {
  if (!agentId) return null;

  return (
    <Sheet open={open} onOpenChange={(isOpen) => { if (!isOpen) onClose(); }}>
      <SheetContent
        side="right"
        hideClose
        aria-describedby={undefined}
        className="max-w-2xl overflow-hidden p-0"
      >
        <AddRuntimeForm
          agentId={agentId}
          agentName={agentName}
          runtime={runtime}
          defaultProviderInstanceId={defaultProviderInstanceId}
          quickName={quickName}
          onClose={onClose}
          onSaved={onSaved}
        />
      </SheetContent>
    </Sheet>
  );
}
