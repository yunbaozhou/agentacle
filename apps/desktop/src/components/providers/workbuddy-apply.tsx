import { useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { ConfirmDialog } from "@/components/common/confirm-dialog";
import { Button } from "@/components/ui/button";
import { v2Api, type Model, type ProviderInstance } from "@/lib/v2-api";

export function WorkBuddyApply({ instance, models }: { instance: ProviderInstance; models: Model[] }) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const [open, setOpen] = useState(false);
  const [viaGateway, setViaGateway] = useState(true);
  const names = models.map((model) => model.modelName);
  const apply = useMutation({
    mutationFn: () => v2Api.applyWorkBuddyModels(instance.id, names, viaGateway),
    onSuccess: (count) => {
      setOpen(false);
      toast.success(t("workbuddy.applied", { count }));
      void qc.invalidateQueries({ queryKey: ["agents"] });
    },
    onError: (err) => {
      const code = String(err);
      toast.error(t(`workbuddy.${["missing", "format", "provider", "gateway"].includes(code) ? code : "write"}`));
    },
  });

  return (
    <>
      <Button size="sm" variant="outline" disabled={!instance.enabled || !names.length || apply.isPending}
        onClick={() => { setViaGateway(true); setOpen(true); }}>
        {t("workbuddy.apply")}
      </Button>
      <ConfirmDialog
        open={open}
        title={t("workbuddy.apply")}
        description={
          <>
            <span className="mb-3 block max-h-32 overflow-auto rounded-md bg-muted px-3 py-2 font-mono text-xs text-foreground">
              {instance.name} · {names.join(", ")}
            </span>
            <label className="mb-2 flex items-center gap-2 font-medium text-foreground">
              <input className="rd-check" type="checkbox" checked={viaGateway} disabled={apply.isPending}
                onChange={e => setViaGateway(e.target.checked)} />
              {t("workbuddy.useGateway")}
            </label>
            <span className="mb-2 block">{t(viaGateway ? "workbuddy.proxied" : "workbuddy.direct")}</span>
            {t("workbuddy.confirm")}
          </>
        }
        busy={apply.isPending}
        confirmLabel={t("workbuddy.apply")}
        cancelLabel={t("cancel")}
        onConfirm={() => apply.mutate()}
        onCancel={() => setOpen(false)}
      />
    </>
  );
}
