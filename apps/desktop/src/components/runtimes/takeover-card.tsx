import { useTranslation } from "react-i18next";
import { useState } from "react";
import { ConfirmDialog } from "@/components/common/confirm-dialog";
import { Bot } from "lucide-react";
import { Switch } from "@/components/ui/switch";
import {
  useTakeoverStatusQuery,
  useSetTakeoverMutation,
} from "@/lib/query/v2-hooks";

/**
 * Agent takeover card — shows whether the bare agent command routes through
 * Agentacle, with a toggle to enable/disable. Replaces the old TakeoverBanner
 * with a card layout (top: title + switch, bottom: description).
 */
export function TakeoverCard() {
  const { t } = useTranslation();
  const { data: status, isLoading } = useTakeoverStatusQuery();
  const [pending, setPending] = useState<boolean | null>(null);
  const setTakeover = useSetTakeoverMutation();

  if (isLoading || !status) return null;

  const enabled = status.enabled;

  return (
    <div className="flex h-full flex-col rounded-lg border border-border/60 bg-muted/30 px-3 py-2.5">
      {/* Top: title + switch */}
      <div className="flex items-center justify-between">
        <div className="flex items-center gap-2">
          <Bot className="h-3.5 w-3.5 text-muted-foreground" />
          <span className="text-sm font-medium">{t("v2TakeoverTitle")}</span>
        </div>
        <Switch
          checked={enabled}
          disabled={setTakeover.isPending}
          onCheckedChange={setPending}
          aria-label={t("v2TakeoverTitle")}
        />
      </div>

      <ConfirmDialog
        open={pending !== null}
        title={t(pending ? "wb.enableCommand" : "wb.disableCommand")}
        description={t("wb.review")}
        cancelLabel={t("cancel")}
        confirmLabel={t("confirm")}
        busy={setTakeover.isPending}
        onCancel={() => setPending(null)}
        onConfirm={() => {
          if (pending !== null) setTakeover.mutate(pending, { onSettled: () => setPending(null) });
        }}
      />

      {/* Bottom: description + secondary info */}
      <div className="mt-2 border-t border-border/40 pt-2">
        <p className="text-xs text-muted-foreground/80">
          {enabled ? t("v2TakeoverHintOn") : t("v2TakeoverHintOff")}
        </p>
      </div>
    </div>
  );
}
