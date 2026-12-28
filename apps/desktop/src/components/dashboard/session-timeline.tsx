import { useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { Bookmark } from "lucide-react";
import type { ChatMessage } from "@/lib/v2-api";

interface TimelineProps {
  scroll: RefObject<HTMLDivElement>;
  messages: ChatMessage[];
  session: string;
  fingerprint: (key: string) => Promise<string>;
  attachmentMarker: RegExp;
  bookmarks?: string[];
  onChange: (bookmarks: string[]) => void;
}

function historyTurns(messages: ChatMessage[], attachmentMarker: RegExp) {
  const turns: { index: number; title: string; answer: string; identity: string }[] = [];
  const occurrences = new Map<string, number>();
  messages.forEach((message, index) => {
    if (message.role === "user") {
      const [body, file] = message.content.split(attachmentMarker, 2);
      // A transcript can start partway through a conversation. Absolute row
      // numbers shift, and some agents omit timestamps or repeat a prompt.
      const key = JSON.stringify([message.at, message.content]);
      const occurrence = occurrences.get(key) ?? 0;
      occurrences.set(key, occurrence + 1);
      turns.push({ index, title: (body.trim() || file || "").slice(0, 160), answer: "", identity: key + occurrence });
    } else if (!message.progress && !message.thinking && !message.widget) {
      const turn = turns[turns.length - 1];
      if (turn && !turn.answer) turn.answer = message.content.trim().slice(0, 400);
    }
  });
  return turns;
}

export function SessionTimeline({ scroll, messages, session, fingerprint, attachmentMarker, bookmarks = [], onChange }: TimelineProps) {
  const { t } = useTranslation();
  const turns = useMemo(() => historyTurns(messages, attachmentMarker), [messages, attachmentMarker]);
  const labels = useMemo(() => turns.map((turn, i) => t("chat.turn", { number: i + 1, title: turn.title })), [turns, t]);
  const saved = useMemo(() => new Set(bookmarks), [bookmarks]);
  const ticks = useRef<HTMLDivElement>(null);
  const hoverTimer = useRef<number>();
  const pointer = useRef<{ x: number; y: number }>();
  const [active, setActive] = useState(0);
  const [preview, setPreview] = useState<{ index: number; top: number }>();
  const [ids, setIds] = useState<string[]>([]);

  useEffect(() => {
    let cancelled = false;
    setIds([]);
    setPreview(undefined);
    void Promise.all(turns.map(turn => fingerprint(session + turn.identity)))
      .then(values => { if (!cancelled) setIds(values); })
      .catch(() => { if (!cancelled) setIds([]); });
    return () => {
      cancelled = true;
      window.clearTimeout(hoverTimer.current);
    };
  }, [turns, session, fingerprint]);

  useLayoutEffect(() => {
    const history = scroll.current;
    if (!history || !turns.length) return;
    const prompts = history.querySelectorAll<HTMLElement>("[data-turn]");
    const follow = () => {
      const line = history.getBoundingClientRect().top + 32;
      let start = 0, end = Math.min(turns.length, prompts.length);
      if (history.scrollTop > 0 && history.scrollTop + history.clientHeight >= history.scrollHeight - 1) {
        start = end - 1;
      }
      while (start + 1 < end) {
        const mid = Math.floor((start + end) / 2);
        if (prompts[mid].getBoundingClientRect().top <= line) start = mid;
        else end = mid;
      }
      setActive(Math.max(0, start));
    };
    const observer = new ResizeObserver(follow);
    observer.observe(history);
    observer.observe(history.firstElementChild!);
    history.addEventListener("scroll", follow);
    return () => {
      observer.disconnect();
      history.removeEventListener("scroll", follow);
    };
  }, [scroll, turns]);

  useLayoutEffect(() => {
    const list = ticks.current;
    const tick = list?.children[active] as HTMLElement | undefined;
    if (!list || !tick || list.matches(":hover")) return;
    if (tick.offsetTop < list.scrollTop || tick.offsetTop + tick.offsetHeight > list.scrollTop + list.clientHeight) {
      list.scrollTop = tick.offsetTop - list.clientHeight / 2;
    }
  }, [active, turns]);

  if (!turns.length) return null;
  function show(index: number, tick: HTMLElement) {
    window.clearTimeout(hoverTimer.current);
    const list = ticks.current!;
    const center = list.offsetTop + tick.offsetTop - list.scrollTop + tick.offsetHeight / 2;
    const top = Math.max(56, Math.min(center, list.parentElement!.clientHeight - 56));
    setPreview({ index, top });
  }
  function hover(index: number, tick: HTMLElement, x: number, y: number) {
    // Allow diagonal travel to the card without delaying near-vertical sweeps.
    const prev = pointer.current;
    const towardsCard = prev && prev.x - x > Math.max(3, Math.abs(prev.y - y) / 2);
    pointer.current = { x, y };
    window.clearTimeout(hoverTimer.current);
    if (preview && towardsCard) hoverTimer.current = window.setTimeout(() => show(index, tick), 80);
    else show(index, tick);
  }
  function cancelHover() {
    pointer.current = undefined;
    window.clearTimeout(hoverTimer.current);
  }
  function jump(index: number) {
    const history = scroll.current;
    const target = history?.querySelector<HTMLElement>(`[data-turn="${turns[index].index}"]`);
    if (history && target) {
      history.scrollTop += target.getBoundingClientRect().top - history.getBoundingClientRect().top - 16;
    }
  }
  const turn = preview && turns[preview.index];
  const id = preview && ids[preview.index];
  const marked = !!id && saved.has(id);
  const label = t(marked ? "chat.removeBookmark" : "chat.addBookmark");
  return <div className="sc-timeline" role="navigation" aria-label={t("chat.timeline")}
    onMouseLeave={() => setPreview(undefined)}
    onBlur={e => {
      if (!e.currentTarget.contains(e.relatedTarget)) {
        cancelHover();
        setPreview(undefined);
      }
    }}
    onKeyDown={e => {
      if (e.key === "Escape") {
        cancelHover();
        (ticks.current?.children[preview?.index ?? active] as HTMLElement)?.focus();
        setPreview(undefined);
      }
    }}>
    <div className="sc-ticks" ref={ticks} data-preview={!!preview} onMouseLeave={cancelHover}
      onMouseMove={e => {
        if (pointer.current && e.clientX > pointer.current.x) pointer.current = { x: e.clientX, y: e.clientY };
      }}
      onWheel={() => { cancelHover(); setPreview(undefined); }}>
      {turns.map((item, i) => <button key={item.index} type="button"
        tabIndex={(preview?.index ?? active) === i ? 0 : -1}
        aria-label={labels[i]}
        aria-current={active === i ? "location" : undefined}
        data-marked={saved.has(ids[i])}
        data-distance={preview && Math.abs(preview.index - i) <= 2 ? Math.abs(preview.index - i) : undefined}
        onMouseEnter={e => hover(i, e.currentTarget, e.clientX, e.clientY)}
        onFocus={e => show(i, e.currentTarget)}
        onClick={() => jump(i)}
        onKeyDown={e => {
          const next = e.key === "ArrowUp" ? i - 1 : e.key === "ArrowDown" ? i + 1 :
            e.key === "Home" ? 0 : e.key === "End" ? turns.length - 1 : undefined;
          if (next === undefined) return;
          e.preventDefault();
          (ticks.current?.children[next] as HTMLElement)?.focus();
        }}/>)}
    </div>
    {preview && turn && <div className="sc-turn-preview" style={{ transform: `translateY(${preview.top}px)` }}>
      <div>
        <button className="sc-turn-text" tabIndex={-1} onClick={() => jump(preview.index)}>
          <strong>{turn.title || t("chat.you")}</strong>
          {turn.answer && <span>{turn.answer}</span>}
        </button>
        <button className="sc-icon" title={label} aria-label={label} aria-pressed={marked} disabled={!id}
          onClick={() => id && onChange(marked ? bookmarks.filter(value => value !== id) : [...bookmarks, id])}>
          <Bookmark size={15} fill={marked ? "currentColor" : "none"}/>
        </button>
      </div>
    </div>}
  </div>;
}
