import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { ArrowDownToLine, RefreshCw } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Dialog, DialogContent, DialogTitle, DialogTrigger } from "@/components/ui/dialog";
import { v2Api } from "@/lib/v2-api";

/**
 * Import the providers a local CC Switch installation already has. Always
 * shown: when nothing is found it says where it looked, because a feature
 * that silently hides gives no way to tell "not installed" from "broken".
 */
export function CcSwitchImportCard({ inDialog = false }: { inDialog?: boolean }) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const scan = useQuery({
    queryKey: ["v2", "cc-switch"], queryFn: () => v2Api.ccSwitchScan(), retry: false,
  });
  const candidates = scan.data?.candidates ?? [];
  const [selected, setSelected] = useState<Set<string>>(new Set());

  // Preselect everything that is not here yet.
  useEffect(() => {
    setSelected(new Set(candidates.filter((c) => !c.alreadyImported).map((c) => c.key)));
  }, [scan.data]);

  const run = useMutation({
    mutationFn: () => v2Api.ccSwitchImport([...selected]),
    onSuccess: (result) => {
      toast.success(t("ccs.done", { count: result.imported }));
      // New providers, models and runtimes: refresh everything derived.
      client.invalidateQueries({ queryKey: ["v2"] });
    },
    onError: () => toast.error(t("wb.failed")),
  });

  const found = scan.data;
  const rescan = (
    <Button size="sm" variant="outline" className="gap-2" disabled={scan.isFetching} onClick={() => void scan.refetch()}>
      <RefreshCw className={"h-3.5 w-3.5" + (scan.isFetching ? " animate-spin" : "")} />
      {t("ccs.rescan")}
    </Button>
  );

  return (
    <Card className={inDialog ? "border-0 shadow-none" : undefined}>
      <CardHeader className={inDialog ? "p-5 pb-3 pr-12" : "pb-3"}>
        <CardTitle className="flex items-center gap-2 text-base">
          <ArrowDownToLine className="h-4 w-4 text-muted-foreground" />
          {t("ccs.title")}
        </CardTitle>
        <p className="text-xs text-muted-foreground">{t("ccs.desc")}</p>
      </CardHeader>
      <CardContent className={inDialog ? "space-y-3 px-5 pb-5" : "space-y-3"}>
        {scan.isPending ? (
          <p className="text-sm text-muted-foreground" aria-busy="true">{t("loading")}</p>
        ) : scan.isError || !found ? (
          <>
            <p className="text-sm" role="alert">{t("ccs.error")}</p>
            {scan.error != null && (
              <p className="break-all text-xs text-muted-foreground">
                {scan.error instanceof Error ? scan.error.message : String(scan.error)}
              </p>
            )}
            {rescan}
          </>
        ) : !found.installed ? (
          <>
            <p className="text-sm">{t("ccs.notFound")}</p>
            <ul className="space-y-0.5 break-all font-mono text-xs text-muted-foreground">
              {found.searched.map((path) => <li key={path}>{path}</li>)}
            </ul>
            {rescan}
          </>
        ) : candidates.length === 0 ? (
          <>
            <p className="text-sm">{t("ccs.nothing", { count: found.skipped })}</p>
            <p className="break-all font-mono text-xs text-muted-foreground">{found.source}</p>
            {rescan}
          </>
        ) : (
          <>
            <ul className="max-h-[45vh] divide-y overflow-y-auto rounded-md border text-sm">
              {candidates.map((candidate) => (
                <li key={candidate.key}>
                  <label className="flex items-center gap-3 px-3 py-2">
                    <input
                      type="checkbox"
                      className="size-4 accent-[hsl(var(--primary))]"
                      checked={selected.has(candidate.key)}
                      disabled={candidate.alreadyImported || run.isPending}
                      onChange={(e) => {
                        const next = new Set(selected);
                        if (e.target.checked) next.add(candidate.key);
                        else next.delete(candidate.key);
                        setSelected(next);
                      }}
                    />
                    <span className="min-w-0 flex-1">
                      <b className="font-medium">{candidate.name}</b>
                      <span className="ml-2 text-xs text-muted-foreground">
                        {candidate.agentId}
                        {candidate.models[0] ? ` · ${candidate.models[0]}` : ""}
                      </span>
                      <span className="block truncate text-xs text-muted-foreground">
                        {candidate.baseUrl}
                      </span>
                    </span>
                    {candidate.alreadyImported && (
                      <span className="text-xs text-muted-foreground">{t("ccs.present")}</span>
                    )}
                  </label>
                </li>
              ))}
            </ul>
            <div className="flex flex-wrap items-center gap-3">
              <Button size="sm" disabled={selected.size === 0 || run.isPending} onClick={() => run.mutate()}>
                {t("ccs.import", { count: selected.size })}
              </Button>
              {rescan}
              {found.skipped > 0 && (
                <span className="text-xs text-muted-foreground">
                  {t("ccs.skipped", { count: found.skipped })}
                </span>
              )}
            </div>
            <p className="break-all font-mono text-xs text-muted-foreground">{found.source}</p>
          </>
        )}
      </CardContent>
    </Card>
  );
}

/** The same import, reachable from where connections are added. */
export function CcSwitchImportButton() {
  const { t } = useTranslation();
  return (
    <Dialog>
      <DialogTrigger asChild>
        <Button size="sm" variant="outline" className="gap-2">
          <ArrowDownToLine className="h-4 w-4" />
          {t("ccs.title")}
        </Button>
      </DialogTrigger>
      <DialogContent className="max-w-xl p-0" aria-describedby={undefined}>
        <DialogTitle className="sr-only">{t("ccs.title")}</DialogTitle>
        <CcSwitchImportCard inDialog />
      </DialogContent>
    </Dialog>
  );
}
