import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { v2Api, type PriceBook, type UsagePrice } from "@/lib/v2-api";

const fields = ["inputPerMillion", "outputPerMillion", "cacheReadPerMillion", "cacheWritePerMillion"] as const;

export function UsagePrices() {
  const { t } = useTranslation();
  const book = useQuery({ queryKey: ["usage-prices"], queryFn: v2Api.listUsagePrices });
  return <details open className="rounded-lg border bg-card px-4 py-3 text-xs">
    <summary className="cursor-pointer font-medium text-primary">
      {t("deck.prices")} · {t("meter.byRoute")}
    </summary>
    {book.isError ? <button className="mt-3" onClick={() => void book.refetch()}>{t("wb.failed")} · {t("deck.retry")}</button>
      : book.data ? <Editor book={book.data} /> : t("loading")}
  </details>;
}

function Editor({ book }: { book: PriceBook }) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const providers = new Map(book.options.map(o => [o.id, o.name || o.id]));
  for (const price of book.prices) {
    if (price.providerInstanceId && !providers.has(price.providerInstanceId))
      providers.set(price.providerInstanceId, price.providerInstanceId);
  }
  const [provider, setProvider] = useState(() => book.options[0]?.id ?? "");
  const [model, setModel] = useState("");
  const initial = book.prices.find(p => p.providerInstanceId === provider && !p.modelName);
  const [currency, setCurrency] = useState(initial?.currency ?? "USD");
  const [start, setStart] = useState("");
  const [rates, setRates] = useState(() => fields.map(k => initial ? String(initial[k]) : ""));
  const history = book.prices.filter(p => p.providerInstanceId === provider && (p.modelName ?? "") === model.trim());
  const models = new Set(book.options.filter(o => o.id === provider).map(o => o.model).filter(Boolean));
  book.prices.filter(p => p.providerInstanceId === provider && p.modelName).forEach(p => models.add(p.modelName));
  const save = useMutation({
    mutationFn: v2Api.setUsagePrice,
    onSuccess: async () => {
      await Promise.all([["usage-prices"], ["project-usage"], ["request-analysis"], ["v2", "activity-usage"]]
        .map(queryKey => client.invalidateQueries({ queryKey })));
    },
  });

  function select(id: string, name: string) {
    save.reset();
    setProvider(id);
    setModel(name);
    setStart("");
    const exact = book.prices.find(p => p.providerInstanceId === id && (p.modelName ?? "") === name);
    const inherited = book.prices.find(p => p.providerInstanceId === id && !p.modelName)
      ?? book.prices.find(p => !p.providerInstanceId && !p.modelName);
    const defaults = exact ?? inherited;
    setCurrency(defaults?.currency ?? "USD");
    setRates(fields.map(k => defaults ? String(defaults[k]) : ""));
  }

  return <form className="mt-3 space-y-3" onChange={() => save.reset()} onSubmit={e => {
    e.preventDefault();
    const [input, output, read, write] = rates;
    const price: UsagePrice = {
      providerInstanceId: provider, modelName: model.trim() || null, currency,
      effectiveFrom: start ? new Date(start).toISOString() : new Date().toISOString(),
      inputPerMillion: Number(input), outputPerMillion: Number(output),
      cacheReadPerMillion: Number(read || input), cacheWritePerMillion: Number(write || input),
    };
    save.mutate(price);
  }}>
    <p className="text-muted-foreground">{t("meter.guide")}</p>
    <fieldset disabled={save.isPending} className="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
      <label className="grid gap-1">{t("provider")}
        <select className="rd-field min-w-0" value={provider} onChange={e => select(e.target.value, "")}>
          {[...providers].map(([id, name]) => <option key={id} value={id}>{name} · {id.slice(0, 8)}</option>)}
          <option value="">{t("meter.global")}</option>
        </select>
      </label>
      <label className="grid gap-1">{t("model")}
        <input className="rd-field" list="usage-models" disabled={!provider}
          placeholder={t("meter.default")} value={model} onChange={e => {
            const next = e.target.value;
            setModel(next);
            const exact = book.prices.find(p => p.providerInstanceId === provider && (p.modelName ?? "") === next.trim());
            const inherited = book.prices.find(p => p.providerInstanceId === provider && !p.modelName)
              ?? book.prices.find(p => !p.providerInstanceId && !p.modelName);
            const selected = exact ?? inherited;
            setCurrency(selected?.currency ?? "USD");
            setRates(fields.map(k => selected ? String(selected[k]) : ""));
          }} />
        <datalist id="usage-models">{[...models].map(m => m && <option key={m} value={m} />)}</datalist>
      </label>
      <label className="grid gap-1">{t("meter.currency")}
        <input className="rd-field" required maxLength={3} pattern="[A-Z]{3}" value={currency}
          onChange={e => setCurrency(e.target.value.toUpperCase())} />
      </label>
      <label className="grid gap-1">{t("meter.from")}
        <input type="datetime-local" className="rd-field" value={start} onChange={e => setStart(e.target.value)} />
      </label>
      {fields.map((k, i) => <label key={k} className="grid gap-1">{t("meter." + k)}
        <input className="rd-field" type="number" required={i < 2} step="any" min="0" max="1000000000000"
          placeholder={i >= 2 ? t("meter.same") : "0.00"} value={rates[i]}
          onChange={e => setRates(rates.map((v, n) => n === i ? e.target.value : v))} />
      </label>)}
    </fieldset>
    <div className="flex flex-wrap items-center gap-3">
      <Button type="submit" size="sm" disabled={save.isPending}>{t("meter.save")}</Button>
      {save.isError && <span role="alert" className="text-destructive">{t("meter.failed")}</span>}
      {save.isSuccess && <span role="status">{t("meter.saved")}</span>}
      <span className="text-muted-foreground">{t("meter.dateHelp")}</span>
    </div>
    {!!history.length && <div className="max-h-32 overflow-y-auto border-t pt-2">
      {history.map(p => <div key={p.effectiveFrom} className="flex flex-wrap gap-x-4 py-1 tabular-nums">
        <span>{new Date(p.effectiveFrom).toLocaleString()} · {p.currency}</span>
        {fields.map(k => <span key={k}>{t("meter." + k)} {p[k]}</span>)}
      </div>)}
    </div>}
  </form>;
}
