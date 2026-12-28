import { useEffect, useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { MessagesSquare, ShieldCheck } from "lucide-react";
import { toast } from "sonner";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Switch } from "@/components/ui/switch";
import { useRuntimeOptions } from "@/lib/query/v2-hooks";
import { v2Api, type RuntimeOptions } from "@/lib/v2-api";

/** Budgets are entered in units of 10,000 tokens: the numbers people budget
 *  with are millions, and nobody wants to count zeros. */
const BUDGET_UNIT = 10_000;

function Row({
  title,
  description,
  children,
}: {
  title: string;
  description?: string;
  children: React.ReactNode;
}) {
  return (
    <div className="flex items-start justify-between gap-4">
      <div className="min-w-0 space-y-0.5">
        <p className="text-sm font-medium">{title}</p>
        {description && <p className="text-xs text-muted-foreground">{description}</p>}
      </div>
      <div className="shrink-0">{children}</div>
    </div>
  );
}

/** A number box that saves when the user leaves it, not on every keystroke. */
function BudgetInput({
  label,
  value,
  onCommit,
  disabled,
}: {
  label: string;
  value: number | null;
  onCommit: (tokens: number | null) => void;
  disabled?: boolean;
}) {
  const { t } = useTranslation();
  const shown = value == null ? "" : String(value / BUDGET_UNIT);
  const [draft, setDraft] = useState(shown);
  useEffect(() => setDraft(shown), [shown]);
  const commit = () => {
    const amount = Number(draft);
    const next = draft.trim() && Number.isFinite(amount) && amount > 0 ? Math.round(amount * BUDGET_UNIT) : null;
    if (next !== value) onCommit(next);
    else setDraft(shown);
  };
  return (
    <label className="flex items-center gap-2 text-xs text-muted-foreground">
      <input
        className="rd-field w-28 text-right text-sm text-foreground"
        inputMode="decimal"
        aria-label={label}
        placeholder={t("sc.budgetPlaceholder")}
        value={draft}
        disabled={disabled}
        onChange={(e) => setDraft(e.target.value.replace(/[^\d.]/g, ""))}
        onBlur={commit}
        onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
      />
      {t("sc.budgetUnit")}
    </label>
  );
}

export function RuntimeOptionsCard() {
  const { t } = useTranslation();
  const client = useQueryClient();
  const { data: options } = useRuntimeOptions();
  const save = useMutation({
    mutationFn: (next: RuntimeOptions) => v2Api.setRuntimeOptions(next),
    onSuccess: (saved) => {
      client.setQueryData(["v2", "runtime-options"], saved);
      toast.success(t("sc.saved"));
    },
    onError: () => toast.error(t("wb.failed")),
  });
  const busy = !options || save.isPending;
  const update = (patch: Partial<RuntimeOptions>) => options && save.mutate({ ...options, ...patch });
  const guard = (patch: Partial<RuntimeOptions["guardrails"]>) =>
    options && update({ guardrails: { ...options.guardrails, ...patch } });

  return (
    <>
      <Card>
        <CardHeader className="pb-3">
          <CardTitle className="flex items-center gap-2 text-base">
            <MessagesSquare className="h-4 w-4 text-muted-foreground" />
            {t("sc.title")}
          </CardTitle>
          <p className="text-xs text-muted-foreground">{t("sc.settingsDesc")}</p>
        </CardHeader>
        <CardContent className="space-y-4">
          <Row title={t("sc.bridge")} description={t("sc.bridgeDesc")}>
            <Switch
              aria-label={t("sc.bridge")}
              checked={options?.sessionBridge ?? false}
              disabled={busy}
              onCheckedChange={(sessionBridge) => update({ sessionBridge })}
            />
          </Row>
          <Row title={t("sc.recordText")} description={t("sc.recordTextDesc")}>
            <Switch
              aria-label={t("sc.recordText")}
              checked={options?.recordPromptText ?? true}
              disabled={busy}
              onCheckedChange={(recordPromptText) => update({ recordPromptText })}
            />
          </Row>
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="pb-3">
          <CardTitle className="flex items-center gap-2 text-base">
            <ShieldCheck className="h-4 w-4 text-muted-foreground" />
            {t("sc.guardrails")}
          </CardTitle>
          <p className="text-xs text-muted-foreground">{t("sc.guardrailsDesc")}</p>
        </CardHeader>
        <CardContent className="space-y-4">
          <Row title={t("sc.dailyBudget")}>
            <BudgetInput
              label={t("sc.dailyBudget")}
              value={options?.guardrails.dailyTokenBudget ?? null}
              disabled={busy}
              onCommit={(dailyTokenBudget) => guard({ dailyTokenBudget })}
            />
          </Row>
          <Row title={t("sc.projectBudget")}>
            <BudgetInput
              label={t("sc.projectBudget")}
              value={options?.guardrails.projectDailyTokenBudget ?? null}
              disabled={busy}
              onCommit={(projectDailyTokenBudget) => guard({ projectDailyTokenBudget })}
            />
          </Row>
          <Row title={t("sc.loopGuard")} description={t("sc.loopGuardDesc")}>
            <Switch
              aria-label={t("sc.loopGuard")}
              checked={options?.guardrails.loopGuard ?? false}
              disabled={busy}
              onCheckedChange={(loopGuard) => guard({ loopGuard })}
            />
          </Row>
          {options?.guardrails.loopGuard && (
            <Row title={t("sc.loopThreshold")}>
              <input
                className="rd-field w-20 text-right text-sm"
                type="number"
                min={3}
                max={100}
                aria-label={t("sc.loopThreshold")}
                defaultValue={options.guardrails.loopThreshold ?? 10}
                disabled={busy}
                onBlur={(e) => {
                  const loopThreshold = Math.min(100, Math.max(3, Number(e.target.value) || 10));
                  if (loopThreshold !== (options.guardrails.loopThreshold ?? 10)) guard({ loopThreshold });
                }}
              />
            </Row>
          )}
        </CardContent>
      </Card>
    </>
  );
}
