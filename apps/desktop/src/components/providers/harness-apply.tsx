import { useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { ConfirmDialog } from "@/components/common/confirm-dialog";
import { Button } from "@/components/ui/button";
import { v2Api, type Model, type ProviderInstance } from "@/lib/v2-api";

export function HarnessApply({ instance, models }: { instance: ProviderInstance; models: Model[] }) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const [open, setOpen] = useState(false);
  const names = models.map((model) => model.modelName);
  const apply = useMutation({
    mutationFn: () => v2Api.applyHarnessModels(instance.id, names, instance.baseUrl),
    onSuccess: (count) => {
      setOpen(false);
      toast.success(t("harness.applied", { count }));
      void qc.invalidateQueries({ queryKey: ["agents"] });
    },
    onError: (err) => {
      const code = String(err);
      toast.error(t(`harness.${["missing", "format", "provider", "rollback"].includes(code) ? code : "write"}`));
    },
  });

  return (
    <>
      <Button size="sm" variant="outline" disabled={!instance.enabled || !names.length || apply.isPending}
        onClick={() => setOpen(true)}>
        {t("harness.apply")}
      </Button>
      <ConfirmDialog
        open={open}
        title={t("harness.apply")}
        description={
          <>
            <span className="mb-1 block break-words text-sm font-medium text-foreground">
              {instance.name} · {t("v2ModelCount", { count: names.length })}
            </span>
            <span className="block break-all font-mono text-xs">{instance.baseUrl}</span>
            <span className="my-3 flex max-h-36 flex-wrap gap-1.5 overflow-auto text-xs text-foreground">
              {names.map(name => <span key={name} className="max-w-full break-words rounded bg-muted px-2 py-1 font-mono">{name}</span>)}
            </span>
            {t("harness.confirm")}
          </>
        }
        busy={apply.isPending}
        confirmLabel={t("harness.apply")}
        cancelLabel={t("cancel")}
        onConfirm={() => apply.mutate()}
        onCancel={() => setOpen(false)}
      />
    </>
  );
}
