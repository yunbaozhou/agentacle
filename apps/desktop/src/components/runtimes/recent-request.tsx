import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { v2Api } from "@/lib/v2-api";
import { navigate } from "@/lib/workbench";

export function RecentRequest({
  agentId,
  projectId,
}: {
  agentId: string;
  projectId?: string;
}) {
  const { t } = useTranslation();
  const scope = { agentId, projectId };
  const query = useQuery({
    queryKey: ["runtime-evidence", scope],
    queryFn: () => v2Api.listRequestLogs({ limit: 1, scope }),
    refetchInterval: 10000,
  });
  const log = query.data?.[0];
  return (
    <button
      className="mb-3 flex w-full min-w-0 items-center gap-3 rounded-md bg-muted/60 px-4 py-2.5 text-left text-xs hover:bg-muted"
      onClick={() => navigate({ page: "logs", scope })}
    >
      <strong className="shrink-0 font-medium">{t("wb.evidence")}</strong>
      <span className="truncate text-muted-foreground">
        {query.isError ? t("wb.failed") : query.isLoading ? "…" : log
          ? [
              log.projectName,
              log.runtimeName,
              log.providerName,
              log.modelName,
              new Date(log.createdAt).toLocaleString(),
            ]
              .filter(Boolean)
              .join(" · ")
          : t("wb.noEvidence")}
      </span>
      <span className="ml-auto shrink-0 text-primary">{t("logs")} →</span>
    </button>
  );
}
