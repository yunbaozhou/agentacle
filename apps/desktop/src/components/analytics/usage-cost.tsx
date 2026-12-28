import { useTranslation } from "react-i18next";
import type { UsageCost } from "@/lib/v2-api";

export function sumCosts(rows: { cost: UsageCost }[]): UsageCost {
  const total: UsageCost = { amounts: {}, priced: 0, unpriced: 0, estimated: 0, missing: 0, legacy: 0 };
  for (const { cost } of rows) {
    for (const key of ["priced", "unpriced", "estimated", "missing", "legacy"] as const)
      total[key] += cost[key];
    for (const [code, amount] of Object.entries(cost.amounts))
      total.amounts[code] = (total.amounts[code] ?? 0) + amount;
  }
  return total;
}

export function Cost({ cost, full = false }: { cost: UsageCost; full?: boolean }) {
  const { t, i18n } = useTranslation();
  const note = (["priced", "unpriced", "estimated", "missing", "legacy"] as const)
    .filter(key => cost[key] && (full || key !== "priced"))
    .map(key => t("meter." + key) + " " + cost[key].toLocaleString()).join(" · ");
  return <span className="inline-flex flex-col tabular-nums">
    {Object.entries(cost.amounts).map(([code, amount]) => (
      <span className="whitespace-nowrap" key={code} title={code + " " + amount}>
        {code} {amount > 0 && amount < 0.000001 ? "<0.000001" :
          amount.toLocaleString(i18n.language, { minimumFractionDigits: 2, maximumFractionDigits: 6 })}
      </span>
    ))}
    {!cost.priced && (full || !note) && "—"}
    {note && <small className="text-xs font-normal text-muted-foreground">{note}</small>}
  </span>;
}
