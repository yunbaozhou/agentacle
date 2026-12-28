import { useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronRight, FileDiff, Pencil, Terminal } from "lucide-react";
import type { ChatActivity } from "@/lib/v2-api";

export function ActivitySummary({ items }: { items: ChatActivity[] }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const counts = new Map<string, number>();
  const changes = items.filter(item => item.change);
  const actions = items.filter(item => item.kind !== "change");
  for (const { kind } of actions) {
    if (kind !== "edit" || !changes.length) counts.set(kind, (counts.get(kind) ?? 0) + 1);
  }
  if (changes.length) counts.set("change", new Set(changes.map(item => item.change?.file)).size);
  const Icon = changes.length || counts.has("edit") ? Pencil : Terminal;
  return <details className="sc-activity" onToggle={event => setOpen(event.currentTarget.open)}>
    <summary><Icon size={14}/><span>{Array.from(counts, ([kind, count]) =>
      t("chat.actions." + kind, { count })).join(t("chat.actions.separator"))}</span><ChevronRight size={13}/></summary>
    {open && <ol>{items.map(({ kind, labels, change }, i) =>
      <li key={i}>{change ? change.file : labels?.length
        ? labels.map(label => t("traceView.actions." + label)).join(t("chat.actions.separator"))
        : t("chat.actions." + kind, { count: 1 })}</li>)}</ol>}
  </details>;
}

export function FileChange({ change }: { change: NonNullable<ChatActivity["change"]> }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const title = <><FileDiff size={18}/><span>{t("chat.editedFile", { file: change.file })}</span>
    <b className="sc-added">+{change.added}</b><b className="sc-removed">−{change.removed}</b></>;
  return change.diff ? <details className="sc-change" onToggle={event => setOpen(event.currentTarget.open)}>
    <summary>{title}<span>{t(open ? "chat.hideChanges" : "chat.viewChanges")}</span></summary>
    {open && <pre>{change.diff.replace(/\n$/, "").split("\n").map((line, i) =>
      <code key={i} className={line.startsWith("+") ? "sc-added" : "sc-removed"}>{line}</code>)}</pre>}
  </details> : <div className="sc-change"><div>{title}</div></div>;
}
