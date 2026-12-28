import { useMutation, useQuery } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { Button } from "@/components/ui/button";
import { v2Api } from "@/lib/v2-api";

export function ClaudeDesktopProfile({ t }: { t: TFunction }) {
  const status = useQuery({
    queryKey: ["v2", "claude-desktop-profile"],
    queryFn: () => v2Api.claudeDesktopProfile("status"),
    retry: false,
  });
  const action = useMutation({
    mutationFn: (op: "apply" | "restore") => v2Api.claudeDesktopProfile(op),
    onSettled: async () => { await status.refetch(); },
  });
  const data = status.data;
  const blocked = !data?.supported || data.managedPolicy || status.isError;
  const ready = !blocked && !!data.address && data.models.length > 0;
  const error = status.error ?? action.error;
  return (
    <section className="space-y-2 border-t border-border pt-4" aria-busy={status.isLoading || action.isPending}>
      <h3 className="text-sm font-medium">{t("claudeDesktopProfileTitle")}</h3>
      <p className="text-xs text-muted-foreground">{t("claudeDesktopProfileDescription")}</p>
      {status.isLoading && <p role="status">{t("loading")}</p>}
      {data && !status.isError && (
        <p className="break-all text-xs" role="status">
          {!data.supported ? t("claudeDesktopProfileUnsupported")
            : data.managedPolicy ? t("claudeDesktopProfileMachinePolicy")
            : ready ? [data.address, ...data.models].join(" · ")
            : t("claudeDesktopProfileNotReady")}
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        <Button disabled={!ready || action.isPending} onClick={() => action.mutate("apply")}>
          {t(data?.applied ? "claudeDesktopProfileSync" : "claudeDesktopProfileApply")}
        </Button>
        {data?.applied && (
          <Button variant="outline" disabled={blocked || action.isPending} onClick={() => action.mutate("restore")}>
            {t("claudeDesktopProfileRestore")}
          </Button>
        )}
        {status.isError && (
          <Button variant="outline" disabled={status.isFetching} onClick={() => void status.refetch()}>
            {t("refresh")}
          </Button>
        )}
      </div>
      {action.isSuccess && action.data.restartRequired && !status.isError && (
        <p className="text-xs" role="status">
          {t(action.data.applied ? "claudeDesktopProfileRestart" : "claudeDesktopProfileRestored")}
        </p>
      )}
      {error != null && (
        <p className="text-xs text-destructive" role="alert">
          {t(String(error) === "conflict" ? "claudeDesktopProfileConflict"
            : String(error) === "recovery" ? "claudeDesktopProfileRecovery"
            : "claudeDesktopProfileError")}
        </p>
      )}
    </section>
  );
}
