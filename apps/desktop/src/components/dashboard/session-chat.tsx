import { type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Channel } from "@tauri-apps/api/core";
import { useTranslation } from "react-i18next";
import { Activity, Ellipsis, FolderOpen, FolderInput, ListChecks, ListPlus, Pencil, Pin, PinOff, Trash2, Archive, ArchiveRestore, ArrowDown, ArrowUp, Check, ChevronDown, ChevronRight, ChevronsDownUp, ChevronsUpDown, ExternalLink, FileText, Folder, GitBranch, Layers3, LayoutDashboard, List, MessagesSquare, Paperclip, Plus, RefreshCw, Search, ShieldCheck, Square, Terminal, X } from "lucide-react";
import * as Popover from "@radix-ui/react-popover";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { getAgentLogo } from "@/lib/agent-logos";
import appIcon from "@/assets/agentacle-logos/octopus-v6-coral.svg";
import runningIcon from "@/assets/agentacle-logos/octopus-v6-running.svg";
import { ComposerPet } from "../composer-pet";
import { ChatText, ChatWorkspace, CopyText, RequestAttachments } from "./chat-text";
import { ChatImageLightbox } from "./chat-image-lightbox";
import { sessionGroups, visibleSessions } from "./chat-groups";
import { canAutoApprove, followUpRoute, manualCards, startWorkbuddyTask, syncApprovals, waitingForReply } from "./chat-waiting";
import { ActivitySummary, FileChange } from "./chat-activity";
import type { ChatActivity, ChatPlan } from "@/lib/v2-api";
import { LiveTerminal } from "./live-terminal";
import { CodexQuestions, SessionDecision } from "./session-decision";
import { SessionTimeline } from "./session-timeline";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogTitle } from "@/components/ui/dialog";
import { acceptFiles, attachmentError, attachmentName, imageLimit, imageSrc, maxFiles, readAttachment } from "@/lib/chat-attachments";
import { useMonitorSnapshotQuery } from "@/lib/query/v2-hooks";
import { useTheme } from "@/hooks/use-theme";
import { loadSessions, readKeys, removedKey, traceLabelsKey } from "./session-inventory";
import { fingerprint, labelsKey } from "@/lib/session-labels";
import { openFromWidget, sessionLabel } from "@/lib/workbench";
import { v2Api, type ChatAttachment, type ChatMessage, type ChatProgress, type ChatSession, type ChatTarget, type WorkbenchSession } from "@/lib/v2-api";
import { SessionTrace } from "../logs/session-trace";
import type { TraceSession } from "@/lib/session-trace";
import "./session-chat.css";

import { agentNames as names, targetKey as keyOf } from "./work-activity";
// WorkBuddy may normalize the selected path when indexing a new session.
const creationKey = (s: ChatTarget) => s.agentId === "workbuddy" ? "workbuddy:" + s.sessionId : keyOf(s);
const historyKey = (key: string) => ["chat-history", key];
const stopMatching = (error: string | null) => error === "workbuddyManual" || error === "workbuddyExpired";


const projectsKey = "agentacle-chat-projects";

function ModelPicker({ plans, runtimeId, modelId, workbuddy, harness, disabled, choose, configure }: {
  plans: ChatPlan[];
  runtimeId?: string;
  modelId?: string;
  workbuddy: boolean;
  harness?: boolean;
  disabled: boolean;
  choose: (runtimeId?: string, modelId?: string) => void;
  configure?: () => void;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [provider, setProvider] = useState<string | null>(null);
  const [search, setSearch] = useState("");
  const automatic = !harness ? plans.find(p => p.automatic) : undefined;
  const savedPlans = harness ? plans.filter(p => p.id !== p.providerId) : plans;
  const plan = runtimeId ? plans.find(p => p.id === runtimeId) : automatic;
  const showPlans = provider === null && !workbuddy && savedPlans.length > 0;
  const providers = new Map<string, ChatPlan>();
  for (const p of plans) {
    if (harness && p.id !== p.providerId) continue;
    const previous = providers.get(p.providerId);
    if (!previous || p === plan || (previous !== plan && p.isDefault)) providers.set(p.providerId, p);
  }
  const active = providers.get(provider ?? "") ?? plan ?? Array.from(providers.values())[0];
  const selected = plan?.models.find(m => m.id === modelId);
  const defaultLabel = harness ? t("harness.pick") : workbuddy ? t("chat.workbuddyDefault") : t("chat.currentPlan");
  const named = harness && plan && plan.id !== plan.providerId;
  const label = named && selected ? [plan.name, selected.code].join(" · ")
    : modelId ? selected?.name || selected?.code || t("chat.missingPlan")
    : workbuddy ? defaultLabel
    : runtimeId ? plan ? [plan.name, plan.primaryModel].filter(Boolean).join(" · ") : t("chat.missingPlan")
    : automatic?.primaryModel ? t("chat.autoModel", {model:automatic.primaryModel}) : defaultLabel;
  const details = [plan?.provider, !workbuddy && !harness && plan?.name, selected?.code ?? plan?.primaryModel].filter(Boolean).join(" · ");
  const find = t(showPlans ? "chat.findPlan" : "chat.find");
  const query = search.trim().toLowerCase();
  const matches = active?.models.filter(m => [m.name, m.code].some(s => s.toLowerCase().includes(query))) ?? [];
  const matchingPlans = savedPlans.filter(p => [p.name, p.provider, p.primaryModel].some(s => s?.toLowerCase().includes(query)));
  function browse(id: string | null) {
    setProvider(id);
    setSearch("");
  }
  return <Popover.Root open={open && !disabled} onOpenChange={next => {
    setOpen(next);
    if (next) browse(named || (runtimeId && !modelId && !workbuddy) ? null : plan?.providerId ?? plans[0]?.providerId ?? null);
  }}>
    <Popover.Trigger className="sc-trigger" disabled={disabled} title={details || label} aria-label={t("chat.model") + " · " + label}>
      <Layers3 size={14}/><span>{label}</span><ChevronsUpDown size={13}/>
    </Popover.Trigger>
    <Popover.Portal><Popover.Content className="rd-app sc-picker" side="top" align="end" sideOffset={12}
      collisionPadding={12} aria-label={t("chat.model")}>
      <div className="sc-providers">
        {!harness && <button className="sc-default" aria-pressed={workbuddy ? !modelId : !runtimeId}
          onClick={() => { choose(); setOpen(false); }}>
          <b>↺</b><span><strong>{defaultLabel}</strong>{automatic?.primaryModel && <small>{automatic.primaryModel}</small>}</span>
        </button>}
        {!workbuddy && savedPlans.length > 0 && <button aria-pressed={showPlans} onClick={() => browse(null)}>
          <b><Layers3 size={15}/></b><span><strong>{t("chat.myPlans")}</strong>
          <small>{t("chat.planCount", {count:savedPlans.length})}</small></span>
        </button>}
        {providers.size > 0 && <div className="sc-provider-heading">{t("provider")}</div>}
        {Array.from(providers.values()).map(p => <button key={p.providerId} title={p.provider}
          aria-pressed={!showPlans && active?.providerId === p.providerId}
          onClick={() => browse(p.providerId)}>
          <b>{p.provider.slice(0, 1).toUpperCase()}</b>
          <span><strong>{p.provider}</strong><small>{t("chat.count", {count:p.models.length})}</small></span>
        </button>)}
      </div>
      <div className="sc-catalog" key={provider}>
        <header>
          <div><strong>{showPlans ? t("chat.myPlans") : active?.provider ?? t("chat.model")}</strong>
            <small>{showPlans ? t("chat.planCount", {count:matchingPlans.length}) : t("chat.count", {count:matches.length})}</small></div>
          <label className="sc-search"><Search size={15}/><input type="search" value={search} placeholder={find}
            aria-label={find} onChange={e => setSearch(e.target.value)}/></label>
        </header>
        <div className="sc-cards">
          {showPlans ? matchingPlans.map(p => {
            const current = runtimeId === p.id && (harness ? !!selected : !modelId);
            const summary = [p.provider, p.primaryModel].filter(Boolean).join(" · ");
            return <button key={p.id} aria-pressed={current} title={p.name + " · " + summary}
              onClick={() => { choose(p.id, harness ? p.models[0]?.id : undefined); setOpen(false); }}>
              <strong>{p.name}</strong><small>{summary}</small>
              {current && <span>{t("chat.current")}</span>}
            </button>;
          }) : matches.map(m => {
            const current = selected?.id === m.id && active.providerId === plan?.providerId;
            return <button key={m.id} aria-pressed={current} title={m.code}
              onClick={() => { choose(active.id, m.id); setOpen(false); }}>
              <strong>{m.name || m.code}</strong><small>{m.code} · {active.provider}</small>
              {current && <span>{t("chat.current")}</span>}
            </button>;
          })}
        </div>
        {!(showPlans ? matchingPlans : matches).length &&
          <small role="status">{t(showPlans ? "chat.noPlansFound" : query ? "chat.noMatches" : "chat.noModels")}</small>}
        {configure && <button className="sc-connect" onClick={() => { setOpen(false); configure(); }}>{t("chat.configureModels")}</button>}
      </div>
    </Popover.Content></Popover.Portal>
  </Popover.Root>;
}

type Label = { alias?: string; pinned?: boolean; group?: string; runtimeId?: string; modelId?: string };
type SavedLabel = Label & { bookmarks?: string[] };
type LabeledSession = ChatSession & Label & { token: string };
function readLabels(): Record<string, SavedLabel> {
  try { return JSON.parse(localStorage.getItem(labelsKey) ?? "{}") ?? {}; }
  catch { return {}; }
}
function temporaryChat(s: ChatSession) {
  return /^agt-chat-[a-zA-Z0-9]{16}$/.test(s.projectName);
}
function automaticFolder(s: ChatSession) {
  if (temporaryChat(s)) return true;
  return s.agentId === "workbuddy" && /^\d{4}[-_]\d{2}[-_]\d{2}(?:[-_ T]\d{2}[-_:]\d{2}[-_:]\d{2})?$/.test(s.projectName);
}
function Logo({ id }: { id: string }) {
  const logo = getAgentLogo(id);
  return logo ? <img src={logo} alt="" className="rd-project-logo" /> :
    <span className="sc-initial">{(names[id] ?? id).slice(0, 2).toUpperCase()}</span>;
}

type DisplayMessage = ChatMessage & { author?: string; work?: ChatMessage[]; blocks?: ChatMessage[]; started?: number };

interface Thread {
  deferred?: { selection: string };
  choosing?: boolean;
  runtimeId?: string;
  modelId?: string;
  created?: ChatTarget;
  workbuddyModel?: string;
  workbuddyStart?: "opening" | number;
  files?: ChatAttachment[];
  reading?: boolean;
  draft?: string;
  fresh?: boolean;
  autoApprove?: boolean;
  error?: string;
  attempt?: ChatProgress & { images?: string[] };
  queued?: { prompt: string; occurrence: number; at: number; images?: string[] }[];
  started?: number;
  steps?: { offset: number; item: ChatActivity }[];
  // Typed into the conversation's terminal; shown until the agent records it.
  sent?: { prompt: string; after: number; at: number }[];
  sending?: boolean;
  awaitingSince?: number;
  // The user opened or closed the terminal view; otherwise it follows need.
  terminal?: boolean;
  submittingQueue?: boolean;
  run?: string;
  progress?: ChatProgress & { images?: string[] };
  last?: ChatMessage[];
  outcome?: "completed" | "cancelled" | "failed";
  updated?: number;
}

const users = (messages: ChatMessage[]) => messages.filter(m => m.role === "user");

function draftTitle(thread?: Thread) {
  if (!thread?.fresh) return;
  // Only use the desktop's masked echo, never unsent input or attachment bodies.
  const echo = thread.progress?.prompt ?? thread.last?.[0]?.content;
  const text = echo?.split(/••••••|(?:^|\n)\s*\[Attachment:/, 1)[0].trim().replace(/\s+/g, " ");
  if (!text || text.startsWith("<") || text.startsWith("# AGENTS.md")) return;
  const chars = Array.from(text);
  return chars.length > 160 ? chars.slice(0, 160).join("") + "…" : text;
}

// How long a typed message is shown as pending when the history never
// reports it back (a cancelled prompt, a history that is cut off).
const sentTimeout = 120_000;


function decisionPhase(status: { health: string; phase: string } | undefined, thread?: Thread) {
  if (thread?.run && !thread.submittingQueue) {
    const card = manualCards(thread)?.[0];
    return card && (card.kind === "question" ? "waiting_for_input" : "waiting_for_permission");
  }
  if (status?.health !== "amber") return;
  if (status.phase === "waiting_for_permission" || status.phase === "waiting_for_input") return status.phase;
}

function executionLabel(thread: Thread, external?: WorkbenchSession) {
  if (thread.run) {
    if (thread.submittingQueue || manualCards(thread)?.length || thread.outcome) return;
    const progress = thread.progress;
    if (progress?.activity) return "chat." + progress.activity;
    return progress?.tool ? "chat.tool" : progress?.answer ? "chat.generating" : "chat.thinking";
  }
  // Availability of native resume is independent of the original agent's activity.
  if (thread.fresh || external?.health !== "blue") return;
  if (thread.outcome && (thread.updated ?? 0) >= Date.parse(external.lastActivityAt)) return;
  if (external.phase === "running_tool") return "chat.tool";
  if (external.phase === "retrying") return "widgetPhase.retrying";
  return "widgetPhase.running";
}

// A native CLI may flush the prompt before the answer, or both after it exits.
function withPending(history: ChatMessage[], pair?: ChatMessage[]) {
  if (!pair) return history;
  for (let i = history.length - 1; i >= 0; i--) {
    if (history[i].role !== "user" || history[i].content !== pair[0].content) continue;
    if (i === history.length - 1) return [...history, pair[1]];
    const parts = [];
    let j = i + 1;
    for (; j < history.length && history[j].role === "assistant"; j++) {
      if (!history[j].widget && !history[j].thinking) parts.push(history[j].content);
    }
    // Some CLIs combine multiple assistant events into one final response.
    const answer = pair[1].content.trim();
    if (parts.join("\n\n") === answer || parts.join("") === answer || parts[parts.length - 1] === answer) return history;
    const prefix = parts.join("\n\n");
    if (j === history.length && answer.startsWith(prefix)) {
      if (i + parts.length + 1 === j && !history.slice(i + 1).some(m => m.activities?.length)) {
        return [...history.slice(0, i + 1), pair[1]];
      }
      return [...history, { ...pair[1], content: answer.slice(prefix.length).trimStart() }];
    }
    break;
  }
  return [...history, ...pair];
}

function liveKind(activity: string): ChatActivity["kind"] {
  switch (activity) {
    case "command": return "command";
    case "reading": return "read";
    case "editing": return "edit";
    case "searching": return "search";
    default: return "tool";
  }
}

function progressSteps(thread: Thread, progress: ChatProgress): Thread["steps"] {
  const items: ChatActivity[] = [...(progress.changes ?? [])];
  if (progress.activity && progress.activity !== "thinking" && progress.activity !== thread.progress?.activity) {
    items.push({ kind: liveKind(progress.activity) });
  }
  if (!items.length) return thread.steps;
  // Consecutive tools can share an answer offset. Only file changes outlive a step.
  const changes = thread.steps?.filter(step => step.item.change) ?? [];
  return [...changes, ...items.map(item => ({ offset: progress.answer.length, item }))].slice(-256);
}

function liveBlocks(answer: string, steps: Thread["steps"]): ChatMessage[] | undefined {
  if (!steps?.length) return;
  const blocks: ChatMessage[] = [];
  let start = 0;
  for (const { offset, item } of steps) {
    const end = Math.min(answer.length, Math.max(offset, start));
    const prev = blocks[blocks.length - 1];
    if (prev?.activities && start === end) prev.activities.push(item);
    else blocks.push({ role: "assistant", content: answer.slice(start, end), activities: [item] });
    start = end;
  }
  if (start < answer.length) blocks.push({ role: "assistant", content: answer.slice(start) });
  return blocks;
}

function conversation(messages: DisplayMessage[]) {
  const rows: Array<DisplayMessage & { index: number }> = [];
  // Keep all commentary in its original order for turns with inline actions.
  let inline = false;
  messages.forEach((m, index) => {
    if (!index || m.role === "user") {
      inline = !!m.activities?.length;
      for (let i = index + 1; !inline && i < messages.length && messages[i].role !== "user"; i++) {
        inline = !!messages[i].activities?.length;
      }
    }
    if (m.role === "user") {
      rows.push({ ...m, index });
      if (m.activities?.length) rows.push({
        role: "assistant", index: index + 0.5, content: "", started: m.at,
        blocks: [{ role: "assistant", content: "", activities: m.activities }],
      });
      return;
    }
    let row = rows[rows.length - 1];
    if (row?.role !== "assistant" || row.author !== m.author) {
      row = { role: "assistant", author: m.author, started: row?.role === "user" ? row.at : undefined, index, content: "" };
      rows.push(row);
    }
    row.at = m.at ?? row.at;
    if (!m.progress && !m.thinking) row.content += (row.content ? "\n\n" : "") + m.content;
    const blocks = m.progress && !m.thinking && !inline ? (row.work ??= []) : (row.blocks ??= []);
    const last = blocks[blocks.length - 1];
    if (last?.activities || m.activities) blocks.push({ ...m });
    else if (last?.thinking && m.thinking) last.thinking += "\n\n" + m.thinking;
    else if (last && !last.thinking && !m.thinking && !last.widget && !m.widget) last.content += "\n\n" + m.content;
    else blocks.push({ ...m });
  });
  return rows;
}

function DeepThinking({ text }: { text: string }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  return <details className="sc-thinking" onToggle={e => setOpen(e.currentTarget.open)}>
    <summary>{t("chat.deepThinking")}<ChevronRight size={13}/></summary>
    {open && <div className="sc-thinking-body" tabIndex={0}><ChatText text={text}/></div>}
  </details>;
}

function ChatBlockContent({ blocks }: { blocks: ChatMessage[] }) {
  return <div className="sc-blocks">{blocks.map(({ content, widget, thinking }, i) => {
    if (thinking) return <DeepThinking key={i} text={thinking}/>;
    if (!widget) return content && <ChatText key={i} text={content}/>;
    const labels = content.split("\n");
    return <div className="sc-result" key={i}>
      <svg viewBox={widget.viewBox.join(" ")} role="img" aria-label={content}>
        {widget.shapes.map((s, j) => s.kind === "rect"
          ? <rect key={j} data-tone={s.tone} x={s.x} y={s.y} width={s.width} height={s.height} rx={s.rx}/>
          : <text key={j} data-tone={s.tone} x={s.x} y={s.y} className={s.heading ? "sc-heading" : undefined}
              dominantBaseline={s.middle ? "central" : undefined} textAnchor={s.centered ? "middle" : undefined}>
              {labels[s.line]}
            </text>)}
      </svg>
    </div>;
  })}</div>;
}

function ChatBlocks({ blocks, status }: { blocks: ChatMessage[]; status?: string }) {
  if (!blocks.some(b => b.activities?.length)) return <ChatBlockContent blocks={blocks}/>;
  const active = status && ["chat.tool", "chat.command", "chat.reading", "chat.editing", "chat.searching"].includes(status);
  return <div className="sc-blocks">{blocks.map((block, i) => {
    const summary = active && i === blocks.length - 1 ? block.activities?.filter(item => !item.change) : undefined;
    const visible = block.content || block.thinking || block.widget;
    if (!visible && !summary?.length) return null;
    return <div key={i}>
      {visible && <ChatBlockContent blocks={[block]}/>}
      {!!summary?.length && <ActivitySummary items={summary}/>}
    </div>;
  })}
    {blocks.flatMap(b => b.activities ?? []).map((item, i) =>
      item.change && <FileChange key={"change-" + i} change={item.change}/>)}
  </div>;
}

function workDuration(start?: number, end?: number) {
  if (start == null || end == null || end <= start) return "";
  const seconds = Math.ceil((end - start) / 1000);
  return seconds < 60 ? seconds + "s" : Math.floor(seconds / 60) + "m" + seconds % 60 + "s";
}

function RunElapsed({ started }: { started: number }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);
  if (now < started) return null;
  return <span className="sc-elapsed" aria-hidden="true">{workDuration(started, now) || "0s"}</span>;
}

const attachmentMarker = /(?:^|\n\n)\[Attachment: ([^\n]+)\](?=\n|$)/;

function Message({ message, name, agent, status, original, onTrace }: {
  message: DisplayMessage; name: string; agent?: string; status?: string;
  original?: { label: string; open: () => void };
  onTrace?: () => void;
}) {
  const { t } = useTranslation();
  const user = message.role === "user";
  const [body, ...parts] = user ? message.content.split(attachmentMarker) : [message.content];
  const content = message.blocks ? <ChatBlocks blocks={message.blocks} status={status}/> : body && <ChatText text={body} user={user}/>;
  if (!user && !status && !body && !message.work?.length && !message.blocks?.some(b =>
    b.content || b.thinking || b.widget || b.activities?.some(item => item.change))) return null;
  return <article className={"sc-message sc-" + message.role}>
    <header>
      {message.role === "assistant" && <span className="sc-author">{agent ? <Logo id={agent}/> : <GitBranch size={15}/>}</span>}
      {user ? t("chat.you") : name}
    </header>
    {message.work && <details className="sc-work">
      <summary>{t("chat.completedExecution")} {workDuration(message.started, message.at)}<ChevronRight size={13}/></summary>
      <ChatBlocks blocks={message.work}/>
    </details>}
    {parts.length ? <div className="sc-sent">
      {content}
      <RequestAttachments parts={parts} images={message.images}/>
    </div> : content}
    {status && <div className="sc-status" data-thinking={status === "chat.thinking"}>
      {/* The running octopus signals active work even in reduced-motion mode. */}
      <img src={runningIcon} width={48} alt=""/>
      <span role="status">{t(status)}</span>
      {message.started != null && <RunElapsed started={message.started}/>}
    </div>}
    {message.content && <div className="sc-meta">
      {!user && original && <button type="button" title={original.label} aria-label={original.label} onClick={original.open}>
        <ExternalLink size={14}/>
      </button>}
      <CopyText text={message.content}/>
      {!status && message.blocks?.some(b => b.activities?.length) && workDuration(message.started, message.at)}
      {onTrace && <button className="sc-trace" onClick={onTrace}><Activity size={13}/>{t("chat.trace")}</button>}
      {message.at != null && <time dateTime={new Date(message.at).toISOString()}>
        {new Date(message.at).toLocaleString(undefined,{year:"numeric",month:"2-digit",day:"2-digit",hour:"2-digit",minute:"2-digit",second:"2-digit",hourCycle:"h23"})}
      </time>}
    </div>}
  </article>;
}

function SessionRows<T extends { id: string }>({ rows, active, children }: {
  rows: T[]; active: string; children: (item: T) => ReactNode;
}) {
  const { t } = useTranslation();
  const [pages, setPages] = useState(0);
  const { visible, remaining } = visibleSessions(rows, active, pages);
  return <>
    {visible.map(children)}
    {(remaining > 0 || pages > 0) && <div className="sc-session-pages">
      {remaining > 0 && <button type="button" onClick={() => setPages(n => n + 1)}>
        <ChevronRight size={13} className="rotate-90"/>{t("chat.showMore", { remaining })}
      </button>}
      {pages > 0 && <button type="button" onClick={() => setPages(0)}>
        <ChevronRight size={13} className="-rotate-90"/>{t("chat.showLess")}
      </button>}
    </div>}
  </>;
}

// Closing hides this window. Drafts stay in memory only.
export function SessionChat() {
  useTheme();
  const { t, i18n } = useTranslation();
  const client = useQueryClient();
  const [selected, select] = useState<string>();
  const [ready, setReady] = useState(false);
  const [search, filter] = useState("");
  const [searchOpen, showSearch] = useState(false);
  const [labels, setLabels] = useState(readLabels);
  const [menu, setMenu] = useState("");
  const [batch, setBatch] = useState<Set<string>>();
  const [action, setAction] = useState<{ kind: "rename" | "group" | "erase"; rows: LabeledSession[] }>();
  const [value, setValue] = useState("");
  const [deleting, setDeleting] = useState(false);
  const [agentFilter, setAgentFilter] = useState("");
  const [collapsed, setCollapsed] = useState<Record<string, boolean>>({ all: true, otherSessions: false });
  const [selectionGroup, setSelectionGroup] = useState("");
  const [openRequest, setOpenRequest] = useState(0);
  const [removed, setRemoved] = useState(() => readKeys(removedKey));
  const [folders, setFolders] = useState(() => readKeys(projectsKey));
  const [collapsedMatches, setCollapsedMatches] = useState<Record<string, boolean>>({});
  const query = search.trim().toLowerCase();
  const [showList, setList] = useState(false);
  const [threads, setThreads] = useState<Record<string, Thread>>({});
  const sentApprovals = useRef(new Set<string>());
  useEffect(() => {
    sentApprovals.current = syncApprovals(threads, sentApprovals.current, (id, run, request) => {
      void v2Api.chatDecide(run, request, "accept", []).catch(() => {
        setThreads(prev => {
          const thread = prev[id];
          if (thread?.run !== run || !thread.autoApprove ||
              !thread.progress?.cards?.some(card => card.id === request)) return prev;
          return { ...prev, [id]: { ...thread, autoApprove: false, error: "autoApproveFailed" } };
        });
      });
    });
  }, [threads]);
  const dispatched = useRef<Thread["deferred"]>();
  const [checking, setChecking] = useState<{
    key: string; selection: string; route: "queue" | "defer"; draft?: string; files?: ChatAttachment[]; ready?: boolean;
  }>();
  const [refreshing, setRefreshing] = useState(false);
  const [opening, setOpening] = useState(false);
  const scroll = useRef<HTMLDivElement>(null);
  const pinned = useRef(true);
  const [away, setAway] = useState(false);
  const activeRow = useRef<HTMLButtonElement>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const picker = useRef<HTMLInputElement>(null);
  const [preview, setPreview] = useState<ChatAttachment>();
  const [traceOpen, setTraceOpen] = useState<false | { session: TraceSession; focusAt?: number }>(false);
  const [creating, setCreating] = useState(false);
  const [project, setProject] = useState<ChatSession>();
  const [temporary, setTemporary] = useState(false);
  const [picking, setPicking] = useState("");
  const [drafts, setDrafts] = useState<ChatSession[]>([]);
  const [dragging, setDragging] = useState(false);
  const sessions = useQuery({
    queryKey: ["chat-sessions"], queryFn: () => loadSessions(),
    // Terminals come and go without this window doing anything.
    refetchInterval: 5000,
  });
  useEffect(() => {
    if (!sessions.data) return;
    let cancelled = false;
    const labeled = sessions.data.filter(s => s.traceProjectId && (removed.has(s.fingerprint) || labels[s.fingerprint]?.alias));
    void Promise.all(labeled.map(async s => {
      const token = await fingerprint(keyOf({ ...s, projectId: s.traceProjectId! }));
      return [token, s.fingerprint];
    })).then(entries => {
      if (cancelled) return;
      const value = JSON.stringify(Object.fromEntries(entries));
      if (localStorage.getItem(traceLabelsKey) !== value) localStorage.setItem(traceLabelsKey, value);
    }).catch(() => { /* Workbench falls back to native metadata. */ });
    return () => { cancelled = true; };
  }, [sessions.data,removed,labels]);
  // Discovery can see the first transcript before the CLI finishes (even on error).
  const creatingIds = new Map<string, string>();
  for (const [source, thread] of Object.entries(threads)) {
    if (thread.created) creatingIds.set(creationKey(thread.created), source);
  }
  const rows: LabeledSession[] = [...drafts, ...(sessions.data ?? []).filter(s => !creatingIds.has(creationKey(s)))].map(s => {
    const token = "fingerprint" in s ? String(s.fingerprint) : s.sessionId;
    // Keep bookmark fingerprints out of session targets sent to the desktop bridge.
    const { bookmarks: _bookmarks, ...label } = labels[token] ?? {};
    return { ...s, ...label, token, title: label.alias || draftTitle(threads[keyOf(s)]) || s.title };
  });
  const groupedPaths = new Set(drafts.map(s => s.projectId));
  useEffect(() => {
    if (!sessions.data) return;
    for (const [source, thread] of Object.entries(threads)) {
      const target = thread.created;
      if (thread.run || !target) continue;
      const created = sessions.data.find(s => creationKey(s) === creationKey(target));
      if (!created || (thread.workbuddyStart && keyOf(created) !== keyOf(target))) continue;
      const destination = keyOf(created);
      const draft = drafts.find(d => keyOf(d) === source);
      if (draft) setDrafts(prev => prev.filter(d => keyOf(d) !== source));
      const label = draft && labels[draft.sessionId];
      if (label || thread.runtimeId) {
        const next = { ...labels, [created.fingerprint]: thread.workbuddyStart
          ? { ...label, ...labels[created.fingerprint] }
          : { ...label, runtimeId: thread.runtimeId, modelId: thread.modelId } };
        if (draft) delete next[draft.sessionId];
        saveLabels(next);
      }
      setThreads(prev => {
        const current = prev[source];
        if (current?.created !== target || current.run) return prev;
        const next = { ...prev };
        if (draft) delete next[source];
        else next[source] = { workbuddyModel: current.workbuddyModel, queued: current.queued, sent: current.sent };
        // A native task may already have a draft or run in the destination tab.
        if (current.workbuddyStart) return next;
        next[destination] = {
          workbuddyModel: current.workbuddyModel, draft: current.draft, files: current.files,
          deferred: current.deferred, autoApprove: current.autoApprove,
          error: current.error === "notIndexed" ? undefined : current.error, last: current.last,
          updated: current.updated, outcome: current.outcome,
        };
        return next;
      });
      select(current => current === source ? destination : current);
      break;
    }
  }, [sessions.data, threads, drafts, labels]);
  for (const s of sessions.data ?? []) {
    if (!s.terminal && !automaticFolder(s) && (folders.has(s.folder) || /^(?:[A-Za-z]:[\\/]|\/|\\\\)/.test(s.projectId))) groupedPaths.add(s.projectId);
  }
  const checked = rows.filter(s => s.claudeDesktop !== "missing" && batch?.has(keyOf(s)));
  const hidden = new Set<string>();
  for (const s of sessions.data ?? []) if (removed.has(s.fingerprint)) hidden.add(keyOf(s));
  for (const s of drafts) if (removed.has(s.sessionId)) hidden.add(keyOf(s));
  // A terminal row becomes its conversation once the agent names it; keep
  // the user on the terminal they were looking at.
  const terminalOf = useRef<string>();
  const pendingDesktop = useRef<{ key: string; id: string }>();
  useEffect(() => {
    if (!selected || !sessions.data) return;
    if (drafts.some(s => keyOf(s) === selected)) {
      terminalOf.current = undefined;
      return;
    }
    const current = sessions.data.find(s => keyOf(s) === selected);
    // A newly available transcript may group a subdirectory under its repository.
    if (!current && pendingDesktop.current?.key === selected) {
      const linked = sessions.data.find(s => s.claudeDesktop === "linked" && s.sessionId === pendingDesktop.current?.id);
      if (linked) select(keyOf(linked));
      return;
    }
    pendingDesktop.current = current?.claudeDesktop === "missing" ? { key: selected, id: current.sessionId } : undefined;
    if (current) terminalOf.current = current.terminalId ?? undefined;
    else {
      const moved = terminalOf.current && sessions.data.find(s => s.terminalId === terminalOf.current);
      if (moved) select(keyOf(moved));
    }
  }, [selected, sessions.data, drafts]);
  const monitor = useMonitorSnapshotQuery();
  const live = new Map(monitor.data?.sessions?.map(s => [keyOf(s), s]));
  for (const session of monitor.data?.sessions ?? []) {
    const draft = creatingIds.get(creationKey(session));
    if (draft) live.set(draft, session);
  }
  useEffect(() => {
    let disposed = false;
    const receive = async () => {
      if (disposed) return;
      const target = await v2Api.chatTarget();
      if (disposed) return;
      if (target && "create" in target) {
        setTraceOpen(false);
        setProject(undefined);
        setTemporary(false);
        setCreating(true);
      } else if (target) {
        setCreating(false);
        setTraceOpen(false);
        terminalOf.current = target.sessionId.startsWith("cli-session-") ? target.sessionId : undefined;
        select(keyOf(target));
        setSelectionGroup("");
        setOpenRequest(n => n + 1);
        setAgentFilter("");
        filter("");
        setList(false);
      }
      void client.invalidateQueries({ queryKey: ["chat-sessions"] });
    };
    const failed = () => toast.error(i18n.t("chat.unavailable"));
    const unlisten = getCurrentWebviewWindow().listen("chat-open", () => void receive().catch(failed));
    const onHide = getCurrentWebviewWindow().listen("chat-hidden", () => {
      setChecking(undefined);
      setThreads(prev => Object.fromEntries(Object.entries(prev).map(([id, thread]) =>
        [id, thread.deferred || thread.autoApprove
          ? { ...thread, deferred: undefined, autoApprove: undefined } : thread])));
    });
    void unlisten.then(receive).catch(failed).finally(() => { if (!disposed) setReady(true); });
    function locale(event: StorageEvent) {
      if (event.key === "agentacle-locale" && event.newValue) void i18n.changeLanguage(event.newValue);
    }
    window.addEventListener("storage", locale);
    return () => {
      disposed = true;
      window.removeEventListener("storage", locale);
      void unlisten.then(fn => fn()).catch(() => {});
      void onHide.then(fn => fn()).catch(() => {});
    };
  }, [client, i18n]);

  const visibleKey = selected && (creatingIds.get(selected) ?? selected);
  const row = !ready ? undefined : visibleKey ? rows.find(s => keyOf(s) === visibleKey) : rows.find(s => !hidden.has(keyOf(s)));
  const key = row ? keyOf(row) : "";
  const missingDesktop = row?.claudeDesktop === "missing";
  const newProject = drafts.some(s => keyOf(s) === key);
  useEffect(() => { if (key && !selected) select(key); }, [key, selected]);
  const state: Thread = threads[key] ?? {};
  const handoff = state.workbuddyStart;
  const matching = typeof handoff === "number";
  const match = useQuery<ChatTarget | null, string>({
    queryKey: ["workbuddy-match", key, handoff],
    queryFn: () => matching && row && state.draft
      ? v2Api.chatWorkbuddyMatch(row, handoff, state.draft) : null,
    enabled: query => matching && !state.created && !stopMatching(query.state.error),
    retry: false, gcTime: 0,
    refetchInterval: query => query.state.status === "error" ? false : 5000,
    refetchOnWindowFocus: true,
  });
  useEffect(() => {
    const target = match.data;
    // Wait until the normal inventory can display the task before consuming the draft.
    if (!matching || !target || match.isError || !sessions.data?.some(s => keyOf(s) === keyOf(target))) return;
    setThreads(prev => prev[key]?.workbuddyStart === handoff && !prev[key].created
      ? { ...prev, [key]: { ...prev[key], created: target } } : prev);
  }, [key, handoff, matching, match.data, match.isError, sessions.data]);
  const external = live.get(key);
  const cards = manualCards(state);
  const canEnableAutoApproval = row?.agentId === "codex" && !!cards?.some(canAutoApprove);
  const accessLabel = t("decision.access") + " · " + t(state.autoApprove ? "decision.autoApproveEnabled" : "decision.manualApproval");
  const history = useQuery({
    queryKey: historyKey(key), queryFn: () => v2Api.chatHistory(row!),
    enabled: !!row && !missingDesktop && !state.run, retry: false,
    refetchInterval: query => !state.fresh && (state.deferred || state.awaitingSince) ? 1000 :
      query.state.data?.codexQuestion && !state.fresh ? 1800 :
      !state.fresh && (external?.health === "blue" || external?.health === "amber" ||
      ["busy", "codexLocked", "workbuddyOpen"].includes(query.state.data?.reason ?? "") ||
      state.queued?.length || state.sent?.length) ? 5000 : false,
    refetchOnWindowFocus: true,
  });
  const view = missingDesktop ? undefined : history.data;
  // A short turn in Desktop can start and finish between monitor polls.
  const desktopActivity = row?.claudeDesktop === "linked" ? row.lastActivityAt : undefined;
  const previousActivity = useRef<{ key: string; at?: string }>();
  useEffect(() => {
    const previous = previousActivity.current;
    if (state.run) return;
    previousActivity.current = { key, at: desktopActivity };
    if (desktopActivity && previous?.key === key && previous.at !== desktopActivity && !state.fresh) {
      void client.invalidateQueries({ queryKey: historyKey(key) });
    }
  }, [client, key, desktopActivity, state.run, state.fresh]);
  const decision = !state.fresh && !state.run
    ? decisionPhase(monitor.isError ? undefined : external) ?? (view?.codexQuestion ? "waiting_for_input" : undefined)
    : undefined;
  // The conversation is running in a terminal `agt` bridges: messages are
  // typed there instead of starting a second process.
  const liveLink = !!view?.live && !state.fresh;
  const questions = !state.run && !state.fresh && !liveLink && !history.isError && row?.agentId === "codex"
    ? view?.codexQuestions : undefined;
  const externalRequest = decision && !questions?.length ? decision : undefined;
  useEffect(() => {
    if (!view || !state.queued?.length || state.run || state.fresh) return;
    const remaining = state.queued.filter(q =>
      view.messages.filter(m => m.role === "user" && m.content === q.prompt).length < q.occurrence);
    if (remaining.length !== state.queued.length) {
      setThreads(prev => ({ ...prev, [key]: { ...prev[key], queued: remaining } }));
    }
  }, [view, key, state.queued, state.run, state.fresh]);
  useEffect(() => {
    const sent = state.sent;
    if (!view || !sent?.length) return;
    const prune = () => {
      const recorded = users(view.messages);
      const remaining = sent.filter(q => recorded.length <= q.after &&
        recorded[recorded.length - 1]?.content !== q.prompt && Date.now() - q.at < sentTimeout);
      if (remaining.length !== sent.length) {
        setThreads(prev => ({ ...prev, [key]: { ...prev[key], sent: remaining } }));
      }
    };
    prune();
    // An unchanged history does not re-run this effect; the timeout must.
    const timer = setTimeout(prune, Math.max(0, sent[0].at + sentTimeout - Date.now()) + 50);
    return () => clearTimeout(timer);
  }, [view, key, state.sent]);
  const hasView = !!view;
  useLayoutEffect(() => {
    const el = scroll.current;
    if (!el) return;
    const observer = new ResizeObserver(() => {
      if (pinned.current) el.scrollTop = el.scrollHeight;
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [hasView]);
  useEffect(() => {
    if (key && !state.run && !state.fresh) {
      void client.invalidateQueries({ queryKey: historyKey(key) });
    }
  }, [client, key, row?.terminalId, row?.lastActivityAt, external?.phase, external?.lastActivityAt, state.run, state.fresh]);
  const modelOptions = row?.agentId === "workbuddy" && !liveLink ? view?.workbuddyModels ?? [] : [];
  const selectedModel = state.workbuddyModel ?? view?.workbuddyModel ?? (state.fresh ? "" : undefined);
  const model = selectedModel && modelOptions.includes(selectedModel) ? selectedModel : undefined;
  const needsModel = modelOptions.length > 0 && !model && selectedModel !== "";
  const errorCode = state.error ?? (!state.fresh && !state.run
    ? !model && view?.workbuddyLogin ? "workbuddyLogin" : view?.failure : undefined);
  const binding = !state.fresh && !state.choosing ? view?.route : undefined;
  const harness = row?.agentId === "deepseek-harness";
  const automaticHarness = harness && state.fresh && !state.choosing && !state.runtimeId
    ? view?.plans?.find(p => p.automatic) : undefined;
  const modelId = state.fresh || state.choosing ? state.modelId ?? automaticHarness?.models[0]?.id
    : binding ? binding.modelId ?? undefined : row?.modelId;
  const historyMessages = state.fresh ? [] : view?.messages ?? [];
  const tail = historyMessages[historyMessages.length - 1];
  const since = state.awaitingSince;
  const waitingForAgent = waitingForReply(state, view, external, !!decision || history.isError);
  useEffect(() => {
    if (since == null) return;
    const clear = () => setThreads(prev => prev[key]?.awaitingSince === since
      ? { ...prev, [key]: { ...prev[key], awaitingSince: undefined } } : prev);
    const remaining = since + sentTimeout - Date.now();
    if (!waitingForAgent || remaining <= 0) return clear();
    const timer = setTimeout(clear, remaining);
    return () => clearTimeout(timer);
  }, [key, since, waitingForAgent]);
  const repeatedError = tail?.role === "assistant" && (
    (state.error === "workbuddyLogin" && tail.content.startsWith("Authentication required. Please use /login")) ||
    (state.error === "forbidden" && tail.content.startsWith("Failed to authenticate. API Error: 403"))
  );
  const source = repeatedError ? historyMessages.slice(0, -1) : historyMessages;
  const messages: DisplayMessage[] = withPending(source, state.last);
  const name = row ? names[row.agentId] ?? row.agentId : "";
  const agents = [...new Set([...rows.map(s => s.agentId), "deepseek-harness"])].sort();
  const activeAgent = agents.includes(agentFilter) ? agentFilter : "";
  const filtered = rows.filter(s => (!activeAgent || s.agentId === activeAgent) &&
    [names[s.agentId], s.claudeDesktop && "Claude Desktop", s.title, s.group, s.projectName, s.projectId, s.sessionId].join(" ").toLowerCase().includes(query))
    .map(s => {
      const id = keyOf(s);
      const thread = threads[id];
      const status = live.get(id);
      const prompt = id === key && decision ? decision : decisionPhase(monitor.isError ? undefined : status, thread);
      const activity = Date.parse(status?.lastActivityAt ?? s.lastActivityAt);
      const date = new Date(Math.max(activity, thread?.updated ?? 0));
      const recent = (thread?.updated ?? 0) >= activity;
      const outcome = recent ? thread?.outcome : status ? undefined : s.outcome;
      const waiting = recent && thread?.queued?.length && !outcome && !thread.run;
      const signal = waiting ? "amber" : thread?.run ? "blue" : outcome === "failed" ? "red" : outcome === "completed" ? "green" :
        outcome === "cancelled" ? "gray" : status?.health ?? "gray";
      const phase = waiting ? "queued" : thread?.run ? "running" : outcome ?? status?.phase ?? "unknown";
      const unsent = !!thread?.fresh && !thread.updated;
      return { s, id, date, unsent, signal: prompt ? "amber" : signal, phase: prompt ?? phase, prompt };
    }).sort((a,b) => b.date.getTime() - a.date.getTime());
  const groups = sessionGroups(filtered, hidden, ({ s }) => s.group ? "custom:" + s.group :
    !automaticFolder(s) && groupedPaths.has(s.projectId) ? s.projectId : undefined);
  const active = groups.find(group => group.id === selectionGroup && group.rows.some(item => item.id === key))
    ?? groups.find(group => group.rows.some(item => item.id === key));
  const activeGroup = active?.id ?? "";
  const folds = query || activeAgent ? collapsedMatches : collapsed;
  const updateFolds = query || activeAgent ? setCollapsedMatches : setCollapsed;
  const isExpanded = (id: string) => !(folds[id] ?? folds.all);
  // Reveal on navigation or regrouping, without undoing manual folds on polling.
  useLayoutEffect(() => {
    if (!activeGroup) return;
    updateFolds(prev => (prev[activeGroup] ?? prev.all) ? { ...prev, [activeGroup]: false } : prev);
  }, [key, openRequest, activeGroup, updateFolds]);
  const rowVisible = !!activeGroup && isExpanded(activeGroup);
  useLayoutEffect(() => {
    if (rowVisible) activeRow.current?.scrollIntoView({ block: "nearest" });
  }, [key, openRequest, activeGroup, rowVisible, showList, activeAgent]);
  const anyExpanded = groups.some(group => isExpanded(group.id));
  const foldLabel = t(anyExpanded ? "chat.collapseAll" : "chat.expandAll");
  function toggleFold(id: string) {
    updateFolds(prev => ({ ...prev, [id]: !(prev[id] ?? prev.all) }));
  }
  function sectionHeader({id: folder, path, label, rows: children}: {id: string; path?: string; label?: string; rows: typeof filtered}) {
    const open = isExpanded(folder);
    if (label) return <h2>
      <button type="button" className="sc-group" aria-expanded={open} onClick={() => toggleFold(folder)}>
        <ChevronRight size={14} className={open ? "rotate-90" : ""} aria-hidden="true"/>
        {t("chat." + label)}
        <span className="ml-auto tabular-nums">{children.length}</span>
      </button>
    </h2>;
    if (!path) return null;
    const custom = children[0].s.group;
    const source = children.find(item => !item.s.terminal && item.s.claudeDesktop !== "missing")?.s;
    const title = custom || children[0].s.projectName;
    return <div className="sc-folder">
      <button className="sc-group" aria-expanded={open} title={path}
        onClick={() => toggleFold(folder)}>
        <ChevronRight size={13} className={open ? "rotate-90" : ""}/>
        <Folder size={14}/><strong>{title}</strong>
        <span className="ml-auto tabular-nums">{children.length}</span>
      </button>
      {!custom && source && <>
        <button className="sc-icon" title={t("chat.newIn", { path })}
          aria-label={t("chat.newIn", { path })} onClick={() => createIn(source)}><Plus size={15}/></button>
        <button className="sc-icon" title={t("chat.openFolder")} aria-label={t("chat.openFolder")}
          onClick={() => void v2Api.chatOpenProject(source).catch(() => toast.error(t("chat.directory")))}>
          <FolderOpen size={15}/>
        </button>
      </>}
    </div>;
  }
  const running = !!state.run;
  const workbuddy = !state.fresh && row?.agentId === "workbuddy" && view?.reason === "workbuddyOpen";
  const loginFallback = !state.fresh && row?.agentId === "workbuddy" && !liveLink && errorCode === "workbuddyLogin";
  const route = followUpRoute(view, !!state.fresh, running, row?.agentId === "codex", liveLink);
  const queue = route === "queue";
  const defer = route === "defer" && !state.submittingQueue;
  const runtimeId = state.fresh || state.choosing ? state.runtimeId ?? automaticHarness?.id : binding?.runtimeId ?? row?.runtimeId;
  const plans = view?.plans ?? [];
  const plan = plans.find(p => p.id === runtimeId && (!binding || binding.providerId === p.providerId));
  const picked = plan?.models.find(m => m.id === modelId);
  const workbuddyPlans: ChatPlan[] = modelOptions.length ? [{
    id: "workbuddy", name, providerId: "workbuddy", provider: name, isDefault: true,
    models: modelOptions.map(id => ({ id, name: id, code: id })),
  }] : [];
  const files = state.files ?? [];
  const nativeNew = row?.agentId === "workbuddy" && newProject && state.fresh && !running && !state.created && !state.deferred;
  const canOpenNative = nativeNew && !handoff && !!state.draft?.trim() && !files.length &&
    !state.reading && !state.sending && !checking && !history.isError;
  const hasImage = files.some(f => f.kind === "image");
  const vision = row?.agentId === "codex" || row?.agentId === "claude";
  const limits = { max: maxFiles, image: imageLimit(row?.agentId) };
  const fileError = liveLink && hasImage ? "liveImages" : hasImage && !vision ? "vision" : attachmentError(files, row?.agentId);
  const deliveryPlan = runtimeId ? plan : plans.find(p => p.automatic);
  const selection = JSON.stringify([view?.cwd, row?.agentId, deliveryPlan?.id, deliveryPlan?.providerId,
    modelId, picked?.code ?? deliveryPlan?.primaryModel, model]);
  const canSend = !handoff && !!view && (!harness || !!picked) && !needsModel && !history.isError && !state.submittingQueue && !state.sending && !state.reading && !fileError &&
    (!!state.draft?.trim() || (!defer && !!files.length)) && (!defer || running || !files.length) &&
    (liveLink || queue || ((!runtimeId || !!plan) && (!modelId || !!picked))) &&
    (liveLink || defer || (state.fresh ? view.fresh : !view.reason || queue));
  // Shown when asked for, and unasked when the terminal is waiting on the user.
  const terminalShown = liveLink && (state.terminal ?? (view?.terminal || external?.health === "amber"));
  const canReturn = external?.action === "openThread" || external?.action === "terminal";
  function sessionTarget(id: string, blocked: boolean) {
    const target = live.get(id);
    return !blocked && !threads[id]?.run && !threads[id]?.fresh && target?.action !== "unavailable"
      ? target : undefined;
  }
  const currentTarget = sessionTarget(key, !!decision || workbuddy);
  const decisionTarget = decision && !liveLink && canReturn ? external : undefined;
  const originalTarget = currentTarget ?? decisionTarget ?? (row && (workbuddy || loginFallback) && !history.isError
    ? { ...row, action: "openThread" as const } : undefined);
  function openTarget(target: ChatTarget & Pick<WorkbenchSession, "action">) {
    void v2Api.openSession(target).catch(() => false).then(ok => {
      if (!ok) toast.error(t("wb.openFailed"));
    });
  }
  const original = originalTarget && {
    label: originalTarget.action === "openThread" ? t("chat.openOriginal", { name }) : t("wb." + originalTarget.action),
    open: () => openTarget(originalTarget),
  };

  function patch(value: Partial<Thread>) {
    setThreads(prev => ({ ...prev, [key]: { ...prev[key], ...value } }));
  }
  async function attach(selectedFiles: File[]) {
    if (handoff || !selectedFiles.length || !key || state.reading || running || state.deferred) return;
    if (workbuddy) return toast.info(t("chat.workbuddyFiles"));
    patch({ reading: true });
    try {
      const next = files.slice();
      const errors = new Map<string, string[]>();
      for (const [index, file] of selectedFiles.entries()) {
        if (next.length === maxFiles) {
          toast.error(t("chat.skippedFiles", { ...limits, skipped: selectedFiles.length - index }));
          break;
        }
        try {
          const item = await readAttachment(file, row?.agentId);
          const error = attachmentError([...next, item], row?.agentId);
          if (error) throw error;
          next.push(item);
        } catch (err) {
          const code = typeof err === "string" && /^[a-zA-Z]+$/.test(err) ? err : "fileRead";
          const names = errors.get(code) ?? [];
          names.push(attachmentName(file));
          errors.set(code, names);
        }
      }
      patch({ files: next });
      for (const [code, names] of errors) {
        toast.error(t("chat." + code, { ...limits, defaultValue: t("chat.fileRead") }), {
          description: names.slice(0, 3).join(" · ") + (names.length > 3 ? " +" + (names.length - 3) : ""),
        });
      }
    } finally { patch({ reading: false }); }
  }
  function choose(s: ChatSession, group = "") {
    setSelectionGroup(group);
    select(keyOf(s));
    setList(false);
    setTraceOpen(false);
  }
  function saveLabels(next: Record<string, SavedLabel>, bookmarking = false) {
    try {
      const saved = Object.entries(next).filter(([token]) => !token.startsWith("draft-"));
      localStorage.setItem(labelsKey, JSON.stringify(Object.fromEntries(saved)));
    } catch {
      toast.error(t(bookmarking ? "chat.bookmarkFailed" : "chat.removeFailed"));
      if (bookmarking) return;
    }
    setLabels(next);
  }
  function saveBookmarks(token: string, bookmarks: string[]) {
    const next = { ...labels };
    const label: SavedLabel = { ...next[token], bookmarks };
    if (!bookmarks.length) delete label.bookmarks;
    if (Object.keys(label).length) next[token] = label;
    else delete next[token];
    saveLabels(next, true);
  }
  function updateLabels(targets: LabeledSession[], change?: Label) {
    const next = { ...labels };
    for (const s of targets) {
      if (change) next[s.token] = { ...next[s.token], ...change };
      else delete next[s.token];
    }
    saveLabels(next);
    setMenu("");
    setBatch(undefined);
  }
  function archive(targets: LabeledSession[], restore = false) {
    const next = new Set(removed);
    for (const s of targets) {
      if (restore) next.delete(s.token);
      else next.add(s.token);
    }
    try {
      localStorage.setItem(removedKey, JSON.stringify([...next].filter(value => !value.startsWith("draft-"))));
    } catch { return toast.error(t("chat.removeFailed")); }
    setRemoved(next);
    setMenu("");
    setBatch(undefined);
    if (restore) {
      setCollapsed({});
      setCollapsedMatches({});
      choose(targets[0]);
    } else if (targets.some(s => keyOf(s) === key)) {
      select(filtered.find(item => !next.has(item.s.token))?.id);
      setTraceOpen(false);
    }
  }
  function edit(kind: "rename" | "group" | "erase", targets: LabeledSession[]) {
    setMenu("");
    setValue(kind === "group" ? targets[0].group ?? "" : "");
    setAction({ kind, rows: targets });
  }
  async function applyEdit() {
    if (!action || deleting) return;
    if (action.kind !== "erase") {
      const text = value.trim();
      updateLabels(action.rows, action.kind === "rename" ? {alias:text} : {group:text});
      setAction(undefined);
      return;
    }
    const s = action.rows[0];
    const id = keyOf(s);
    setDeleting(true);
    try {
      if (!s.sessionId.startsWith("draft-")) await v2Api.chatDelete(s);
      await client.cancelQueries({queryKey:["chat-sessions"]});
      client.setQueryData<Awaited<ReturnType<typeof loadSessions>>>(["chat-sessions"], prev => prev?.filter(item => keyOf(item) !== id));
      client.removeQueries({queryKey:historyKey(id)});
      setDrafts(prev => prev.filter(d => keyOf(d) !== id));
      setThreads(prev => { const next = {...prev}; delete next[id]; return next; });
      updateLabels([s]);
      if (key === id) { select(undefined); setTraceOpen(false); }
      setAction(undefined);
      void client.invalidateQueries({queryKey:["chat-sessions"]});
    } catch (err) { toast.error(t(err === "busy" ? "chat.deleteBusy" : "chat.deleteFailed")); }
    finally { setDeleting(false); }
  }
  function createIn(source?: ChatSession) {
    setTemporary(false);
    setProject(source?.terminal || source?.claudeDesktop === "missing" ? undefined : source);
    setCreating(true);
  }
  async function pickProject(agent: string, useTemporary = temporary) {
    setPicking(agent);
    try {
      const draft = await v2Api.chatPickProject(agent, useTemporary ? undefined : project, useTemporary);
      if (!draft) return;
      if (!useTemporary) {
        const chosen = new Set(folders).add(await fingerprint(draft.projectId));
        setFolders(chosen);
        try { localStorage.setItem(projectsKey, JSON.stringify([...chosen])); } catch { /* memory only */ }
      }
      setDrafts(prev => [draft, ...prev]);
      setThreads(prev => ({ ...prev, [keyOf(draft)]: {fresh:true} }));
      setAgentFilter("");
      filter("");
      setCreating(false);
      choose(draft);
    } catch (error) {
      toast.error(t(error === "workbuddyMissing" ? "chat.workbuddyMissing" : error === "missing" ? "chat.missing" : "chat.directory"));
    } finally {
      setPicking("");
    }
  }
  useLayoutEffect(() => {
    pinned.current = true;
    setChecking(undefined);
    setAway(false);
    setPreview(undefined);
    setDragging(false);
  }, [key, state.fresh, showList]);
  useLayoutEffect(() => {
    const el = scroll.current;
    if (el && pinned.current) el.scrollTop = el.scrollHeight;
  }, [showList, key, messages.length, state.progress, state.run, state.sending, state.sent, state.queued, state.last, state.error, external?.health, view]);

  async function refresh() {
    setRefreshing(true);
    try {
      client.setQueryData(["chat-sessions"], await loadSessions(true));
      if (matching && !stopMatching(match.error)) {
        await match.refetch();
        return;
      }
      if (row && !missingDesktop && !running) {
        const result = await history.refetch();
        if (result.data && !result.error && !state.fresh && withPending(result.data.messages, state.last) === result.data.messages) {
          patch({ last: undefined, error: undefined, attempt: undefined });
        }
      }
    } catch { toast.error(t("chat.unavailable")); }
    finally { setRefreshing(false); }
  }

  async function newWorkbuddy() {
    if (!row || !canOpenNative || !state.draft) return;
    patch({ workbuddyStart: "opening", error: undefined, attempt: undefined });
    const result = await startWorkbuddyTask(state.draft,
      text => navigator.clipboard.writeText(text), () => v2Api.chatWorkbuddyNew(row));
    const since = typeof result === "number" ? result : undefined;
    setThreads(prev => prev[key]?.workbuddyStart === "opening"
      ? { ...prev, [key]: { ...prev[key], workbuddyStart: since } } : prev);
    if (typeof result === "number") {
      toast.success(t("chat.workbuddyNewCopied"), { position: "top-center" });
    } else {
      toast.error(t("chat." + result));
      if (result === "copyFailed" && input.current?.dataset.thread === key) input.current.select();
    }
  }

  async function openWorkbuddy() {
    if (!row || !(workbuddy || loginFallback) || opening) return;
    setOpening(true);
    const draft = state.draft ?? "";
    const notification = { position: "top-center", id: "workbuddy-open" } as const;
    try {
      if (draft.trim()) {
        try {
          await navigator.clipboard.writeText(draft);
        } catch {
          toast.error(t("chat.copyFailed"), notification);
          input.current?.select();
          return;
        }
      }
      const opened = await v2Api.openSession({ ...row, action: "openThread" }).catch(() => false);
      if (!opened) toast.error(t(draft.trim() ? "chat.workbuddyOpenFailed" : "wb.openFailed"), notification);
      else if (draft.trim()) toast.success(t("chat.workbuddyCopied"), notification);
    } finally { setOpening(false); }
  }

  async function sendLive() {
    if (!row || !view || !canSend) return;
    setPreview(undefined);
    const prompt = state.draft?.trim() ?? "";
    pinned.current = true;
    const started = Date.now();
    patch({ sending: true, awaitingSince: undefined, draft: "", error: undefined, attempt: undefined, last: undefined, outcome: undefined });
    try {
      const echo = await v2Api.chatLiveSend({
        target: row, prompt, attachments: files, attachmentsConfirmed: !!files.length,
      });
      const sent = state.sent ?? [];
      patch({
        files: undefined, updated: Date.now(), awaitingSince: view.terminal ? undefined : started,
        // A bare terminal has no history to confirm against; it shows the screen instead.
        sent: view.terminal ? undefined : [...sent, { prompt: echo, after: users(source).length + sent.length, at: Date.now() }],
      });
      void client.invalidateQueries({ queryKey: ["chat-live-screen", key] });
    } catch (err) {
      patch({ error: typeof err === "string" && /^[a-zA-Z]+$/.test(err) ? err : "liveEnded", draft: prompt });
      void history.refetch();
    } finally {
      patch({ sending: undefined });
      if (input.current?.dataset.thread === key) input.current.focus();
    }
  }

  // Keep a single text follow-up in memory. Never transfer it to another writer,
  // retry a failed turn, or dispatch after a provider or directory change.
  useEffect(() => {
    const item = state.deferred;
    if (!item || dispatched.current === item || running || state.created || history.isFetching) return;
    if (state.fresh || !view || item.selection !== selection || history.isError || liveLink || queue || files.length ||
        state.error || state.outcome === "cancelled" || state.outcome === "failed") {
      patch({ deferred: undefined, error: state.error ?? "deferPaused" });
      return;
    }
    if (view.reason === "busy" || decision) return;
    if (!view.completedAt || !canSend) {
      patch({ deferred: undefined, error: "deferPaused" });
      return;
    }
    dispatched.current = item;
    void send("deferred");
  }, [state.deferred, running, state.created, history.isFetching, history.isError, view,
    selection, liveLink, queue, files.length, state.error, state.outcome, decision, canSend, key]);

  // Re-evaluate the route with the refreshed query, never the pre-await render.
  useEffect(() => {
    if (!checking?.ready || checking.key !== key) return;
    setChecking(undefined);
    if (checking.draft !== state.draft || checking.files !== state.files || checking.selection !== selection ||
        checking.route !== route || running || !canSend || state.deferred) {
      patch({ error: checking.route === "queue" && route === "send" && canSend ? "queueChanged" : "deferPaused" });
      return;
    }
    void send("checked");
  }, [checking, key]);

  async function send(trigger: "composer" | "deferred" | "checked" = "composer") {
    const dispatch = trigger === "deferred";
    if (checking && trigger !== "checked") return;
    if (state.deferred && !dispatch) return;
    if (trigger === "composer" && !running && canSend && (route === "defer" || route === "queue")) {
      const request = { key, selection, route, draft: state.draft, files: state.files } as const;
      setChecking(request);
      const result = await history.refetch();
      if (!result.isSuccess) {
        setChecking(current => current !== request ? current : undefined);
        setThreads(prev => prev[request.key]
          ? { ...prev, [request.key]: { ...prev[request.key], error: "unavailable" } }
          : prev);
      } else setChecking(current => current !== request ? current : { ...request, ready: true });
      return;
    }
    if (defer && canSend) {
      patch({ deferred: { selection }, error: undefined });
      if (!running) void history.refetch();
      return;
    }
    if (liveLink) return sendLive();
    if (!row || !view?.cwd || !canSend) return;
    setPreview(undefined);
    const run = crypto.randomUUID();
    const prompt = state.draft?.trim() ?? "";
    const events = new Channel<ChatProgress>();
    const images = files.filter(file => file.kind === "image").map(imageSrc);
    events.onmessage = progress => setThreads(prev => prev[key]?.run === run
      ? { ...prev, [key]: { ...prev[key],
        created: state.fresh && progress.sessionId ? { ...row, sessionId: progress.sessionId } : prev[key].created,
        steps: progressSteps(prev[key], progress),
        progress: {
          ...progress, images, prompt: progress.prompt ?? prev[key].progress?.prompt,
          cards: progress.cards ?? prev[key].progress?.cards,
        } } } : prev);
    pinned.current = true;
    const started = Date.now();
    const created = state.fresh && ["workbuddy", "claude"].includes(row.agentId) ? { ...row, sessionId: run } : undefined;
    patch({ run, started, created, awaitingSince: undefined, ...(automaticHarness && { runtimeId, modelId }),
      ...(state.fresh && { autoApprove: undefined }),
      deferred: undefined, steps: [], submittingQueue: queue, outcome: undefined, draft: "", updated: Date.now(), error: undefined, attempt: undefined, progress: undefined });
    try {
      const reply = await v2Api.chatSend({
        target: row, prompt, runId: run, fresh: !!state.fresh,
        workbuddyModel: model, runtimeId: queue ? undefined : runtimeId, modelId: queue ? undefined : modelId,
        providerId: queue ? undefined : plan?.providerId,
        afterCompletion: dispatch ? view.completedAt : undefined,
        queueConfirmed: queue,
        attachments: files, attachmentsConfirmed: !!files.length,
        trustedCwd: view.cwd,
      }, events);
      if (reply.queued) {
        const queued = state.queued ?? [];
        // Match the history projection for large extracted documents.
        const content = new TextEncoder().encode(reply.prompt).length > 64 * 1024
          ? Array.from(reply.prompt).slice(0, 16000).join("") : reply.prompt;
        const occurrence = source.filter(m => m.role === "user" && m.content === content).length
          + queued.filter(q => q.prompt === content).length + 1;
        patch({ files: undefined, progress: undefined, awaitingSince: started, queued: [...queued, { prompt: content, occurrence, at: started, images }] });
        return;
      }
      const pair: ChatMessage[] = [{ role: "user", content: reply.prompt, at: started, images }, { role: "assistant", content: reply.answer, at: Date.now() }];
      patch({ files: undefined, progress: undefined, updated: Date.now(), outcome: "completed",
        choosing: reply.routeSaveFailed, error: reply.routeSaveFailed ? "routeSaveFailed" : undefined });
      patch({ last: pair });
      try {
          if (state.fresh && reply.sessionId) {
            const target = { ...row, sessionId: reply.sessionId };
            patch({ created: target, workbuddyModel: selectedModel });
            const updated = await loadSessions(true);
            client.setQueryData(["chat-sessions"], updated);
            if (!updated.some(s => creationKey(s) === creationKey(target))) patch({ error: "notIndexed" });
          } else if (!state.fresh) {
            const latest = await v2Api.chatHistory(row);
            client.setQueryData(historyKey(key), latest);
            if (model && latest.workbuddyModel === model) patch({workbuddyModel:undefined});
            if (withPending(latest.messages, pair) === latest.messages) {
              patch({ last: undefined });
            }
          } else patch({ error: "notIndexed" });
      } catch { patch({ error: "notIndexed" }); }
    } catch (err) {
      if (err !== "workbuddyLogin" && err !== "forbidden" && err !== "login" && err !== "gatewayLogin") {
        setThreads(prev => ({ ...prev, [key]: { ...prev[key], attempt: prev[key].progress?.answer ? prev[key].progress : undefined } }));
      }
      if (err === "codexLocked" || err === "queueChanged" || err === "workbuddyModelChanged" || err === "workbuddyLogin" || err === "runtimeUnavailable") void history.refetch();
      setThreads(prev => ({ ...prev, [key]: { ...prev[key],
        error: typeof err === "string" && /^[a-zA-Z]+$/.test(err) ? err : "failed",
        draft: prev[key]?.draft || prompt, deferred: undefined,
        files: prev[key]?.draft ? undefined : prev[key]?.files,
        outcome: err === "stopped" ? "cancelled" : "failed", updated: Date.now() } }));
      if (created) {
        try { client.setQueryData(["chat-sessions"], await loadSessions(true)); }
        catch { /* The next discovery poll can still reconcile this draft. */ }
      }
    } finally {
      patch({ run: undefined, progress: undefined, submittingQueue: undefined });
      if (input.current?.dataset.thread === key) input.current.focus();
    }
  }

  const reason = state.fresh && view?.fresh ? null : view?.reason;
  const phase = executionLabel(state, decision || monitor.isError ? undefined : external);
  const status = waitingForAgent || (!running && phase === "widgetPhase.running" && view?.thinking) ? "chat.thinking" : phase;
  const pending = state.run ? state.progress : status ? undefined : state.attempt;
  const last = messages[messages.length - 1];
  const display = conversation(messages);
  if (pending?.prompt && (running || last?.role !== "user" || last.content !== pending.prompt)) {
    display.push({ role: "user", content: pending.prompt, images: pending.images, at: state.started, index: messages.length });
  }
  if (pending?.answer || (!waitingForAgent && status && (running || display[display.length - 1]?.role !== "assistant"))) {
    display.push({
      role: "assistant", content: pending?.answer ?? "", at: state.updated, index: messages.length + 1,
      blocks: liveBlocks(pending?.answer ?? "", running ? state.steps : undefined),
      started: running ? state.started : last?.at,
    });
  }
  return <div className="rd-app sc-window" data-list={showList}
    onDragOver={e => {
      e.preventDefault();
      if (e.dataTransfer.types.includes("Files") && !running && !workbuddy && !handoff) setDragging(true);
    }}
    onDragLeave={e => { if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDragging(false); }}
    onDrop={e => {
      e.preventDefault();
      setDragging(false);
      if (!showList) void attach(Array.from(e.dataTransfer.files));
    }}>
        <Dialog open={!!action} onOpenChange={open => { if (!open && !deleting) setAction(undefined); }}>
          {action && <DialogContent hideClose className="sc-create" {...(action.kind !== "erase" && {"aria-describedby":undefined})}>
            <DialogTitle className="pr-0">{t("chat."+action.kind)}</DialogTitle>
            {action.kind === "erase" ? <>
              <div className="space-y-1 rounded-md bg-muted px-3 py-2 text-xs text-muted-foreground [overflow-wrap:anywhere]">
                <p className="text-sm font-medium text-foreground">{action.rows[0].title || action.rows[0].projectName}</p>
                <p>{action.rows[0].projectId}</p>
                <p className="font-mono">{action.rows[0].sessionId}</p>
              </div>
              <DialogDescription>
                {t(action.rows[0].sessionId.startsWith("draft-") ? "chat.eraseDraft" : "chat.eraseHint")}
              </DialogDescription>
            </> : <input className="sc-edit" autoFocus maxLength={100} value={value} aria-label={t("chat."+action.kind)}
              onChange={e => setValue(e.target.value)} onKeyDown={e => { if (e.key === "Enter" && !e.nativeEvent.isComposing) void applyEdit(); }}/>}
            <DialogFooter>
              <Button size="sm" variant="outline" disabled={deleting} onClick={() => setAction(undefined)}>{t("chat.cancel")}</Button>
              <Button size="sm" disabled={deleting} variant={action.kind === "erase" ? "destructive" : "default"}
                onClick={() => void applyEdit()}>{t(action.kind === "erase" ? "chat.erase" : "chat.apply")}</Button>
            </DialogFooter>
          </DialogContent>}
        </Dialog>
        {preview?.kind === "image" && <ChatImageLightbox src={imageSrc(preview)} name={preview.name} close={() => setPreview(undefined)}/>}
        <Dialog open={creating} onOpenChange={open => { if (!picking) setCreating(open); }}>
          <DialogContent className="sc-create">
            <DialogTitle>{t("chat.create")}</DialogTitle>
            {!project && <label className="flex items-center gap-2 text-sm">
              <input type="checkbox" checked={temporary} disabled={!!picking} onChange={e => setTemporary(e.target.checked)}/>
              {t("chat.temporaryChat")}
            </label>}
            <DialogDescription className="break-all">{project ? project.projectId : t(temporary ? "chat.temporaryHint" : "chat.pickProject")}</DialogDescription>
            {project && <Button variant="outline" size="sm" disabled={!!picking} onClick={() => setProject(undefined)}>
              <Folder size={14}/>{t("chat.otherFolder")}
            </Button>}
            <div className="sc-create-options">
              {["codex", "claude", "workbuddy", "deepseek-harness"].map(id => <button type="button" key={id} disabled={!!picking}
                onClick={() => void pickProject(id)}>
                <Logo id={id}/><strong>{names[id]}</strong>
                {picking === id ? <RefreshCw size={15} className="animate-spin"/> : <ChevronRight size={15}/>}
              </button>)}
            </div>
          </DialogContent>
        </Dialog>
        <aside>
          <div className="sc-rail">
            <button className="sc-home" title={t("dashboard")} aria-label={t("dashboard")} onClick={() => {
              openFromWidget();
              void v2Api.showAgentacle().catch(() => toast.error(t("wb.openFailed")));
            }}><LayoutDashboard size={19}/></button>
          <div className="sc-agents" role="group" aria-label={t("agents")}>
            {["", ...agents].map(id => {
              const label = id ? names[id] ?? id : t("deck.allAgents");
              return <button key={id} type="button" aria-pressed={activeAgent===id} title={label} aria-label={label}
                onClick={() => { setAgentFilter(id); setCollapsedMatches({}); }}>
                {id ? <Logo id={id}/> : <Layers3 size={18}/>}
              </button>;
            })}
          </div>
          </div>
          <div className="sc-list">
          <div className="sc-bar">
            <img src={appIcon} width={32} height={32} alt=""/><h1>{t("chat.title")}</h1>
            <button className="sc-icon sc-narrow ml-auto" onClick={() => setList(false)} aria-label={t("chat.close")}><X size={16}/></button>
          </div>
          <div className="sc-list-actions">
            <button type="button" className="sc-new-session" onClick={() => createIn(row && groupedPaths.has(row.projectId) ? row : undefined)}>
              <Plus size={16}/>{t("chat.create")}
            </button>
            <button className="sc-icon" aria-expanded={searchOpen} title={t("wb.search")} aria-label={t("wb.search")}
              onClick={() => {showSearch(!searchOpen); filter("");}}><Search size={16}/></button>
            <button className="sc-icon" disabled={refreshing} title={t("wb.refresh")} aria-label={t("wb.refresh")} onClick={refresh}>
              <RefreshCw size={16} className={refreshing ? "animate-spin" : ""}/>
            </button>
            <button type="button" className="sc-icon" title={foldLabel} aria-label={foldLabel}
              disabled={!filtered.length} onClick={() => updateFolds({ all: anyExpanded })}>
              {anyExpanded ? <ChevronsDownUp size={16}/> : <ChevronsUpDown size={16}/>}
            </button>
          </div>
          {searchOpen && <label className="sc-search"><Search size={15}/><input autoFocus type="search" placeholder={t("wb.search")} aria-label={t("wb.search")} value={search}
            onKeyDown={e => { if (e.key === "Escape") {filter("");showSearch(false);} }}
            onChange={e => { filter(e.target.value); setCollapsedMatches({}); }}/>
            <button aria-label={t("chat.close")} onClick={() => {filter("");showSearch(false);}}><X size={14}/></button></label>}
          {batch && <div className="sc-batch"><b>{checked.length}</b>
            <button disabled={!checked.length} onClick={() => edit("group",checked)}>{t("chat.group")}</button>
            <button disabled={!checked.length} onClick={() => archive(checked)}>{t("chat.archive")}</button>
            <button onClick={() => setBatch(undefined)}>{t("chat.cancel")}</button></div>}
          <nav key={activeAgent}>
            {groups.map(group => {
              return <div key={group.id} data-group={group.label} className={group.path ? "sc-project" : undefined}>
                {sectionHeader(group)}
                {isExpanded(group.id) && <SessionRows rows={group.rows} active={key} key={query}>{({ s, id, signal, phase, prompt }) => {
                  const label = t(phase === "queued" ? "chat.queued" : phase === "failed" ? "chat.errorLabel" : "widgetPhase." + phase, {defaultValue: phase});
                  const badge = phase === "waiting_for_permission" ? t("chat.approvalBadge") :
                    phase === "waiting_for_input" ? t("chat.inputBadge") :
                    phase === "queued" ? t("chat.queuedBadge") :
                    signal === "red" ? t("chat.errorLabel") :
                    signal === "blue" ? label : undefined;
                  const busy = !!(prompt || threads[id]?.run || threads[id]?.deferred || threads[id]?.sending || threads[id]?.reading);
                  const canTrace = !threads[id]?.fresh && !s.terminal && !(id === key && view?.terminal);
                  const target = id === key ? currentTarget : sessionTarget(id, !!prompt);
                  const title = s.title || (temporaryChat(s) ? t("chat.temporaryChat") : automaticFolder(s) ? sessionLabel(s.sessionId) : s.projectName);
                  const menuKey = JSON.stringify([group.id, id]);
                  const canOpenMenu = !batch && s.claudeDesktop !== "missing";
                  const projectName = group.label && !automaticFolder(s) && groupedPaths.has(s.projectId)
                    ? s.projectName : undefined;
                  return <div className="sc-item" key={id} data-menu={menu === menuKey}
                    onContextMenu={event => {
                      if (!canOpenMenu) return;
                      event.preventDefault();
                      setMenu(menuKey);
                    }}>
                    {batch && <input type="checkbox" aria-label={title} checked={batch.has(id)} disabled={busy || s.claudeDesktop === "missing"}
                      onChange={() => { const next = new Set(batch); if (next.has(id)) next.delete(id); else next.add(id); setBatch(next); }}/>}
                    <Tooltip>
                      <TooltipTrigger asChild>
                        <button className="sc-select" ref={id === key && group.id === activeGroup ? activeRow : undefined}
                          aria-current={id === key} onClick={() => choose(s, group.id)}
                          data-signal={signal} data-phase={phase}>
                          <span className="sc-avatar"><Logo id={s.agentId}/>
                            <span className="sc-light" key={phase} role="img" aria-label={label}/>
                          </span>
                          <strong>{s.claudeDesktop && <span className="sc-desktop">Desktop</span>}{title}</strong>
                          {badge ? <span className="sc-status-badge">{badge}</span> :
                            projectName && projectName !== title && <span className="sc-recent-project">{projectName}</span>}
                        </button>
                      </TooltipTrigger>
                      <TooltipContent side="right" sideOffset={8} collisionPadding={10}
                        className="max-w-[min(32rem,var(--radix-tooltip-content-available-width))] whitespace-pre-wrap [overflow-wrap:anywhere]">
                        <div className="line-clamp-[10] font-medium">{title}</div>
                        <div className="mt-1 text-xs text-muted-foreground">{[s.projectId, s.sessionId, label].filter(Boolean).join("\n")}</div>
                      </TooltipContent>
                    </Tooltip>
                    {canOpenMenu && <Popover.Root open={menu === menuKey}
                      onOpenChange={open => setMenu(current => open ? menuKey : current === menuKey ? "" : current)}>
                      <Popover.Trigger asChild><button className="sc-icon sc-more" aria-label={t("chat.more")}><Ellipsis size={17}/></button></Popover.Trigger>
                      <Popover.Portal><Popover.Content className="rd-app sc-menu" side="right" sideOffset={16} align="start" collisionPadding={10}
                        onCloseAutoFocus={event => { if (action) event.preventDefault(); }}>
                        <button onClick={() => updateLabels([s],{pinned:!s.pinned})}>{s.pinned ? <PinOff/> : <Pin/>}{t(s.pinned ? "chat.unpin" : "chat.pin")}</button>
                        <button onClick={() => edit("rename",[s])}><Pencil/>{t("chat.rename")}</button>
                        {(canTrace || target) && <>
                          <hr/>
                          {canTrace && <button onClick={() => {setMenu(""); setTraceOpen({ session: s });}}>
                            <Activity/>{t("chat.trace")}</button>}
                          {target && <button onClick={() => {setMenu(""); openTarget(target);}}>
                            <ExternalLink/>{t("wb." + target.action)}</button>}
                        </>}
                        <hr/>
                        <button onClick={() => edit("group",[s])}><FolderInput/>{t("chat.group")}<ChevronRight className="ml-auto"/></button>
                        <button disabled={s.terminal} onClick={() => {setMenu(""); void v2Api.chatOpenFolder(s).catch(() => toast.error(t("chat.directory")));}}>
                          <FolderOpen/>{t("chat.openFolder")}</button>
                        <button disabled={busy} onClick={() => {setMenu("");setBatch(new Set([id]));}}><ListChecks/>{t("chat.batch")}</button>
                        <hr/>
                        <button disabled={busy} onClick={() => archive([s],hidden.has(id))}>{hidden.has(id) ? <ArchiveRestore/> : <Archive/>}
                          {t(hidden.has(id) ? "chat.restore" : "chat.archive")}</button>
                        <button disabled={busy || !!s.terminalId} className="sc-danger" onClick={() => edit("erase",[s])}><Trash2/>{t("chat.erase")}</button>
                      </Popover.Content></Popover.Portal>
                    </Popover.Root>}
                  </div>;
                }}</SessionRows>}
              </div>;
            })}
            {!filtered.length && <div className="rd-empty">
              {t(sessions.isPending ? "loading" : sessions.isError ? "chat.unavailable" : "wb.none")}
              {activeAgent === "deepseek-harness" && !sessions.isPending && !sessions.isError && !query &&
                <Button size="sm" variant="outline" onClick={() => createIn()}>
                  <Logo id={activeAgent}/>{t("chat.create")}
                </Button>}
            </div>}
          </nav>
          </div>
        </aside>
        <ChatWorkspace session={key} target={row}>
          <div className="sc-bar">
            <button className="sc-icon sc-narrow" onClick={() => setList(true)} aria-label={t("chat.title")}><List size={18}/></button>
            {row && <><span className="sc-avatar" data-running={!!status} title={status && t(status)}><Logo id={row.agentId}/></span><div className="min-w-0 mr-auto">
              <strong>{row.title || (state.fresh ? t("chat.new") : row.projectName)}</strong>
              <small title={view?.cwd}>{row.claudeDesktop && !state.fresh ? "Claude Desktop · Code" : name} · {temporaryChat(row) ? t("chat.temporaryChat") : view?.cwd ?? row.projectId}</small>
            </div></>}
            {row?.claudeDesktop && view && !state.fresh && <Button size="sm" variant="ghost"
              onClick={() => setTraceOpen({ session: row })}><Activity size={14}/>{t("chat.trace")}</Button>}
            {row && view && !newProject && state.fresh && !running && <Button disabled={!!picking || state.reading} size="sm" variant="ghost" onClick={() => {
              if (temporaryChat(row)) return void pickProject(row.agentId, true);
              patch({ fresh: false, runtimeId: undefined, modelId: undefined, created: undefined,
                autoApprove: undefined, last: undefined, error: undefined, attempt: undefined });
            }}>{t("chat.back")}</Button>}
            {liveLink && !view?.terminal && <Button size="sm" variant="ghost" aria-pressed={terminalShown}
              title={t("chat.liveHint")} onClick={() => patch({ terminal: !terminalShown })}>
              <Terminal size={14}/>{t("chat.terminal")}
            </Button>}
          </div>
          {!row || !view ? cards?.length ? null : <div className="rd-empty m-auto"><MessagesSquare size={28}/>
            {missingDesktop ? <p className="max-w-sm">{t("chat.desktopMissing")}</p> :
              t(!ready || sessions.isPending || (row && history.isPending) ? "loading" : sessions.isError || selected ? "chat.unavailable" : "chat.empty")}
            <Button size="sm" onClick={() => createIn()}><Plus size={14}/>{t("chat.create")}</Button>
            <Button variant="outline" size="sm" onClick={refresh}>{t("wb.refresh")}</Button>
          </div> : view.terminal ? <div className="sc-history"><div className="sc-column sc-term-page">
              <LiveTerminal fill target={row} id={key} onEnded={() => void refresh()}/>
              {state.error && <p className="sc-error" role="alert">{t("chat." + state.error, { ...limits, defaultValue: t("chat.failed") })}</p>}
            </div></div> : <div className="sc-transcript">
            <div ref={scroll} className="sc-history" onScroll={e => {
              const el = e.currentTarget;
              pinned.current = el.scrollHeight - el.scrollTop - el.clientHeight < 65;
              setAway(!pinned.current);
            }}>
              <div className="sc-column">
                {view.partial && !state.fresh && <p className="sc-note">{t("chat.partial")}</p>}
                {matching && state.draft ? <div className="sc-confirm">
                  <div className="flex items-center justify-between"><b>{t("chat.workbuddyNew")}</b>
                    <CopyText text={state.draft}/></div>
                  {state.draft}
                </div> : !display.length && <div className="rd-empty"><MessagesSquare size={26}/>{t(state.fresh ? temporaryChat(row) ? "chat.temporaryHint" : "chat.newHint" : "chat.noText")}</div>}
                {display.map((m,i) => <div key={key + ":" + m.index} data-turn={m.role === "user" ? m.index : undefined}>
                  <Message message={m} name={m.author ?? name} agent={m.author ? undefined : row.agentId}
                    original={original}
                    onTrace={!state.fresh && !row.terminal ? () => setTraceOpen({ session: row, focusAt: m.at ?? undefined }) : undefined}
                    status={!waitingForAgent && i === display.length - 1 ? status : undefined}/>
                </div>)}
                {!state.fresh && state.queued?.map((q,i) => <div key={"queued-" + i}>
                  <Message message={{role:"user",content:q.prompt,at:q.at,images:q.images}} name={name}/>
                  <p className="sc-note text-right" role="status">{t("chat.queued")} · {t("chat.codexOwner")}</p>
                </div>)}
                {!state.fresh && state.sent?.map((q,i) => <div key={"sent-" + i}>
                  <Message message={{role:"user",content:q.prompt,at:q.at}} name={name}/>
                  <p className="sc-note text-right" role="status">{t("chat.liveSent")}</p>
                </div>)}
                {waitingForAgent && <Message message={{ role: "assistant", content: "" }} name={name} agent={row.agentId} status="chat.thinking"/>}
                {errorCode && <p className="sc-error" role="alert">{t("chat." + errorCode, { ...limits, defaultValue: t("chat.failed") })}</p>}
                {loginFallback && !workbuddy && <Button size="sm" variant="outline" disabled={opening} onClick={() => void openWorkbuddy()}>
                  <ExternalLink size={14}/>{t(state.draft?.trim() ? "chat.workbuddyCopyOpen" : "chat.workbuddyOpen")}
                </Button>}
              </div>
            </div>
            {!state.fresh && <SessionTimeline key={key} scroll={scroll} messages={view.messages}
              session={row.token} fingerprint={fingerprint} attachmentMarker={attachmentMarker}
              bookmarks={labels[row.token]?.bookmarks} onChange={bookmarks => saveBookmarks(row.token, bookmarks)}/>}
            {away && <button className="sc-latest" onClick={() => {
              if (scroll.current) scroll.current.scrollTop = scroll.current.scrollHeight;
            }}><ArrowDown size={14}/>{t("chat.latest")}</button>}
            </div>}
          {/* Keep run requests above the composer even when cached history has expired. */}
          {row && (!!cards?.length || !!questions?.length || externalRequest) && <div key={key} className="sc-requests sc-column"
            role="region" aria-label={t("chat.decisions")}>
            {externalRequest && <div className="sc-decision">
              <div role="status">
                <strong>{name} · {t(externalRequest === "waiting_for_permission" ? "chat.approvalBadge" : "chat.inputBadge")}</strong>
                {t(liveLink ? "chat.decideHere" : "chat.decideOriginal")}
              </div>
              {liveLink && !terminalShown && <Button size="sm" variant="outline" onClick={() => patch({ terminal: true })}>
                <Terminal size={14}/>{t("chat.terminal")}
              </Button>}
              {decisionTarget && <Button size="sm" variant="outline" onClick={() => openTarget(decisionTarget)}>
                <ExternalLink size={14}/>{decisionTarget.action === "openThread" ?
                  t("chat.openOriginal", { name }) : t("wb." + decisionTarget.action)}
              </Button>}
            </div>}
            {state.run && cards?.map(card => <SessionDecision key={card.id} card={card} run={state.run!} agent={name}/>)}
            {!!questions?.length && <CodexQuestions key={questions.map(q => q.id).join(".")}
              questions={questions} target={row} refresh={() => void history.refetch()}
              open={() => openTarget({ ...row, action: "openThread" })}/>}
          </div>}
          {row && view && <footer><div className="sc-column">
              {history.isError && <p className="sc-error">{t("chat.unavailable")}</p>}
              {terminalShown && !view.terminal && <LiveTerminal target={row} id={key} onEnded={() => void history.refetch()}/>}
              {state.deferred && <div className="sc-confirm flex items-center justify-between gap-2">
                <span role="status">{t("chat.deferred")}</span>
                <Button size="sm" variant="ghost" onClick={() => patch({deferred:undefined})}>{t("chat.cancel")}</Button>
              </div>}
              <ComposerPet running={!!status} />
              <div className="sc-compose" data-drag={dragging}>
              {matching ? <div className="sc-handoff">
                <div role="status">
                  <p>{t(stopMatching(match.error) ? "chat." + match.error :
                    match.isError ? "chat.workbuddyCheckFailed" : "chat.workbuddyWaiting")}</p>
                  <small title={view.cwd}>{view.cwd}</small>
                </div>
                <div className="sc-toolbar">
                  <Button variant="ghost" size="sm" onClick={() => patch({ workbuddyStart: undefined })}>
                    {t("chat.workbuddyCancel")}
                  </Button>
                  {!stopMatching(match.error) &&
                    <Button size="sm" variant="outline" disabled={refreshing || match.isFetching} onClick={refresh}>
                      <RefreshCw size={14} className={refreshing ? "animate-spin" : ""}/>{t("chat.workbuddyCheck")}
                    </Button>}
                </div>
              </div> : <>
                {preview?.kind === "text" && files.includes(preview) && <div className="sc-preview">
                  <button className="sc-icon" aria-label={t("chat.close")} onClick={() => setPreview(undefined)}><X size={15}/></button>
                  <pre>{preview.data}</pre>
                </div>}
                {files.length > 0 && !running && <div className="sc-files">
                  {files.map((file,i) => <div key={i} className="sc-file">
                    <button aria-pressed={preview === file} title={file.name}
                      onClick={() => setPreview(preview === file ? undefined : file)}>
                      {file.kind === "image" ? <img src={imageSrc(file)} alt=""/> : <FileText size={18}/>}
                      <span>{file.name}</span>
                    </button>
                    <button className="sc-icon" disabled={state.reading}
                      aria-label={t("chat.removeFile",{name:file.name})} onClick={() => {
                        if (preview === file) setPreview(undefined);
                        patch({files:files.filter(f => f !== file)});
                      }}><X size={14}/></button>
                  </div>)}
                </div>}
                {fileError && <p role="alert" className="sc-error">{t("chat."+fileError, limits)}</p>}
                {(state.reading || dragging) && <small role="status">{t(state.reading ? "loading" : "chat.drop")}</small>}
                <textarea ref={input} data-thread={key} value={state.draft ?? ""} maxLength={16000} rows={2}
                  readOnly={!!handoff || !!checking || !!state.deferred}
                  onPaste={e => { if (e.clipboardData.files.length) {
                    e.preventDefault();
                    void attach(Array.from(e.clipboardData.files));
                  } }}
                  disabled={!!state.submittingQueue || !!state.sending} placeholder={t(defer ? "chat.deferPlaceholder" : workbuddy ? "chat.workbuddyPlaceholder" : liveLink ? "chat.livePlaceholder" : "chat.placeholder", {name})} aria-label={t("chat.input")}
                  onChange={e=>patch({draft:e.target.value})}
                  onKeyDown={e=>{if(!workbuddy && e.key==="Enter" && !e.shiftKey && !e.nativeEvent.isComposing && e.keyCode!==229){
                    e.preventDefault(); void send();
                  }}}/>
                <div className="sc-toolbar" data-native-new={!!nativeNew}>
                  {workbuddy ? <>
                    <small title={t("chat.workbuddyFiles")}>{t("chat.workbuddyFiles")}</small>
                    <Button className="ml-auto shrink-0" size="sm" disabled={opening || history.isError}
                      onClick={() => void openWorkbuddy()}>
                      <ExternalLink size={14}/>{t(state.draft?.trim() ? "chat.workbuddyCopyOpen" : "chat.workbuddyOpen")}
                    </Button>
                  </> : <>
                  <input key={key} ref={picker} type="file" hidden multiple accept={acceptFiles}
                    onChange={e => { void attach(Array.from(e.target.files ?? [])); e.target.value = ""; }}/>
                  <button className="sc-icon sc-attach" aria-label={t("chat.attach")} title={t("chat.fileRules", limits)}
                    disabled={!!handoff || !!checking || defer || !!state.deferred || state.reading}
                    onClick={() => picker.current?.click()}><Paperclip size={17}/></button>
                  {nativeNew && <span title={t(files.length ? "chat.workbuddyNewFiles" : "chat.workbuddyNewHint")}>
                    <Button size="sm" variant="ghost" disabled={!canOpenNative} onClick={() => void newWorkbuddy()}>
                      <ExternalLink size={14}/>{t(handoff ? "loading" : "chat.workbuddyNew")}
                    </Button>
                  </span>}
                  {(row.agentId === "codex" || row.agentId === "claude") &&
                    <Popover.Root key={"access:" + key}>
                      <Popover.Trigger className="sc-access" data-auto={!!state.autoApprove}
                        title={accessLabel} aria-label={accessLabel}>
                        <ShieldCheck size={16}/><span>{accessLabel}</span><ChevronDown size={13}/>
                      </Popover.Trigger>
                      <Popover.Portal><Popover.Content className="rd-app sc-menu sc-access-menu" side="top" align="start"
                        sideOffset={6} collisionPadding={10} aria-label={t("decision.access")}>
                        <h3>{t("decision.access")}</h3>
                        {[false, true].map(auto => <Popover.Close key={String(auto)} asChild>
                          <button aria-pressed={!!state.autoApprove === auto} disabled={auto && !state.autoApprove && !canEnableAutoApproval} onClick={() => patch({
                            autoApprove: auto,
                            ...(state.error === "autoApproveFailed" && { error: undefined }),
                          })}>
                            <span>{t(auto ? "decision.autoApproveEnable" : "decision.manualApproval")}
                              {auto && <span>{t(state.autoApprove || canEnableAutoApproval ? "decision.autoApprovePrompt" : "decision.autoApproveUnavailable")}</span>}
                            </span>
                            {!!state.autoApprove === auto && <Check aria-hidden="true"/>}
                          </button>
                        </Popover.Close>)}
                      </Popover.Content></Popover.Portal>
                    </Popover.Root>}
                  {checking ? <small role="status">{t("loading")}</small> :
                    state.submittingQueue ? <small role="status">{t("chat.queueSending")}</small> :
                    queue || defer ? null :
                    liveLink ? <small className="sc-live" title={t("chat.liveHint")}><Terminal size={12}/>{t("chat.liveHint")}</small> :
                    reason && !queue ? <small title={t("chat."+reason)}>{t("chat."+reason)}</small> :
                    row.agentId === "workbuddy" && !model && !needsModel && !errorCode &&
                      <small title={t("chat.workbuddySignIn")}>{t("chat.workbuddySignIn")}</small>}
                  {!liveLink && !queue && (harness || row.agentId === "codex" || row.agentId === "claude") && <ModelPicker key={key} workbuddy={false} harness={harness} plans={plans}
                    runtimeId={runtimeId} modelId={modelId} disabled={!!checking || running || !!state.deferred || !!state.sending}
                    configure={() => {
                      openFromWidget({agentId:row.agentId}, "providers");
                      void v2Api.showAgentacle().catch(() => toast.error(t("wb.openFailed")));
                    }}
                    choose={(runtimeId, modelId) => {
                      if (!state.fresh) saveLabels({...labels, [row.token]: {...labels[row.token], runtimeId, modelId}});
                      patch({runtimeId, modelId, choosing:true, error:undefined});
                    }}/>}
                  {workbuddyPlans.length > 0 && <ModelPicker key={key} workbuddy plans={workbuddyPlans}
                    runtimeId="workbuddy" modelId={model} disabled={!!handoff || !!checking || running || !!state.deferred || !!state.sending}
                    choose={(_, id) => patch({workbuddyModel:id ?? "", error:undefined})}/>}
                  {running && !state.submittingQueue && <button className="sc-submit" aria-label={t("chat.stop")} title={t("chat.stop")}
                    onClick={()=>void v2Api.chatStop(state.run!).catch(()=>toast.error(t("chat.failed")))}><Square size={15}/></button>}
                  {!state.submittingQueue && !state.deferred &&
                    <button className="sc-submit" aria-label={t(queue || defer ? "chat.queueConfirm" : "chat.send")}
                      title={queue || defer ? undefined : t("chat.keys")}
                      disabled={!canSend || !!checking} onClick={()=>void send()}>{queue || defer ? <ListPlus size={18}/> : <ArrowUp size={18}/>}</button>}
                  </>}
                </div>
              </>}
              </div>
            </div></footer>}
        </ChatWorkspace>
        {traceOpen && <SessionTrace fromChat session={traceOpen.session}
          focusAt={traceOpen.focusAt} close={() => setTraceOpen(false)}/>}
      </div>;
}
