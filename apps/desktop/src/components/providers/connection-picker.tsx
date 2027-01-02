import { useState } from "react";
import { useTranslation } from "react-i18next";
import { ArrowUpRight, Check, Plus } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from "@/components/ui/sheet";
import { useAllProviderInstancesQuery, useProviderModelsQuery, useUpdateProviderInstanceMutation, useV2AgentsQuery } from "@/lib/query/v2-hooks";
import type { ProviderInstance } from "@/lib/v2-api";
import { navigate } from "@/lib/workbench";
import { addAssignment, connectionBlock } from "./connection-assignment";

export function ConnectionPicker({ agentId, agentName, onClose }: {
  agentId: string; agentName: string; onClose: () => void;
}) {
  const { t } = useTranslation();
  const connections = useAllProviderInstancesQuery();
  const models = useProviderModelsQuery(connections.data);
  const agents = useV2AgentsQuery();
  const update = useUpdateProviderInstanceMutation();
  const [selected, setSelected] = useState<ProviderInstance>();
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState("");
  const busy = checking || update.isPending;
  const items = connections.data ?? [];
  const assigned = items.filter(item => item.agentIds.includes(agentId));
  const available = items.filter(item => !item.agentIds.includes(agentId))
    .sort((a, b) => Number(b.enabled) - Number(a.enabled));
  const current = available.find(item => item.id === selected?.id);
  const canApply = current && !connectionBlock(current, agentId, models.data?.get(current.id));

  async function associate() {
    if (!selected || busy) return;
    setChecking(true);
    setError("");
    try {
      const result = await connections.refetch();
      if (result.isError) throw result.error;
      const latest = result.data?.find(item => item.id === selected.id);
      const requiresModels = agentId === "workbuddy" || agentId === "deepseek-harness";
      const list = requiresModels ? (await models.refetch()).data?.get(selected.id) : undefined;
      const input = addAssignment(selected, latest, agentId, list);
      if (!input) {
        setSelected(undefined);
        setError("connections.changed");
        return;
      }
      await update.mutateAsync(input);
      onClose();
    } catch {
      setError("wb.failed");
    } finally {
      setChecking(false);
    }
  }

  return (
    <Sheet open onOpenChange={open => { if (!open && !busy) onClose(); }}>
      <SheetContent hideClose={busy}>
        <SheetHeader className="pr-6">
          <SheetTitle>{t("agentAddProvider", {agent: agentName})}</SheetTitle>
          <SheetDescription>{t("connections.hint")}</SheetDescription>
        </SheetHeader>
        <Button variant="outline" disabled={busy}
          onClick={() => navigate({page:"providers", scope:{agentId}, createConnection:true})}>
          <Plus />{t("v2AddProvider")}
        </Button>
        <div className="min-h-0 flex-1 space-y-3 overflow-y-auto">
          {connections.isLoading ? t("loading") : connections.isError ? (
            <Button variant="outline" onClick={() => void connections.refetch()}>{t("deck.retry")}</Button>
          ) : !items.length ? <p className="rd-empty">{t("v2NoProviders")}</p> : (
            [available, assigned].map((group, index) => group.length > 0 && (
              <fieldset key={index} disabled={busy} className="min-w-0 space-y-2">
                <legend className="text-xs font-medium text-muted-foreground">
                  {t(index ? "connections.linked" : "connections.reuse")} · {group.length}
                </legend>
                {group.map(item => {
                  const list = models.data?.get(item.id);
                  const reason = !item.enabled ? "v2Disabled" : index ? undefined : connectionBlock(item, agentId, list);
                  const names = item.agentIds.map(id => agents.data?.find(a => a.id === id)?.name ?? id);
                  return (
                    <label key={item.id} className="flex items-center gap-3 rounded-lg border bg-card p-3 has-[:checked]:border-primary has-[:enabled]:cursor-pointer has-[:enabled]:hover:bg-muted/50">
                      {index ? <Check size={16} className="text-primary" /> : (
                        <input type="radio" className="accent-primary" name="connection" disabled={!!reason}
                          checked={selected?.id === item.id && !reason} onChange={() => { setSelected(item); setError(""); }} />
                      )}
                      <span className="min-w-0 flex-1">
                        <strong className="block truncate text-sm font-medium" title={item.name}>{item.name}</strong>
                        <span className="block truncate text-xs text-muted-foreground" title={names.join(" · ")}>{names.join(" · ")}</span>
                        {reason && !models.isLoading && <span className="text-xs text-muted-foreground">{t(reason)}</span>}
                      </span>
                      <span className="text-xs text-muted-foreground">{list ? t("v2ModelCount", {count:list.filter(m => m.enabled).length}) : "…"}</span>
                    </label>
                  );
                })}
              </fieldset>
            ))
          )}
        </div>
        {error && <p role="alert" className="text-sm text-destructive">{t(error)}</p>}
        <SheetFooter>
          <Button variant="ghost" size="sm" disabled={busy} className="mr-auto"
            onClick={() => navigate({page:"providers"})}>{t("deck.connections")}<ArrowUpRight /></Button>
          <Button variant="outline" size="sm" disabled={busy} onClick={onClose}>{t("cancel")}</Button>
          <Button size="sm" disabled={busy || !canApply || connections.isError}
            onClick={() => void associate()}>{t("connections.apply")}</Button>
        </SheetFooter>
      </SheetContent>
    </Sheet>
  );
}
