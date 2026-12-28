import { useEffect, useRef } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { v2Api, type ChatTarget, type SessionInput, type SessionKey } from "@/lib/v2-api";

// What an agent's prompts ask for: confirm, cancel, move, pick a numbered
// entry, answer yes or no.
const keys: Array<{ label: string; hint: string; key?: SessionKey; text?: string }> = [
  { label: "⏎", hint: "keyEnter", key: "enter" },
  { label: "Esc", hint: "keyEscape", key: "escape" },
  { label: "↑", hint: "keyUp", key: "up" },
  { label: "↓", hint: "keyDown", key: "down" },
  { label: "Tab", hint: "keyTab", key: "tab" },
  { label: "⇧Tab", hint: "keyShiftTab", key: "shift-tab" },
  { label: "1", hint: "keyChoice", text: "1" },
  { label: "2", hint: "keyChoice", text: "2" },
  { label: "3", hint: "keyChoice", text: "3" },
  { label: "y", hint: "keyYes", text: "y" },
  { label: "n", hint: "keyNo", text: "n" },
];

/** The terminal a conversation is running in, mirrored as text, with the few
 *  keys needed to answer it. The agent's reply still lands in that terminal
 *  and in the conversation's history; this is only a window onto it. */
export function LiveTerminal({ target, id, fill, onEnded }: {
  target: ChatTarget; id: string; fill?: boolean; onEnded: () => void;
}) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const screenKey = ["chat-live-screen", id];
  const pre = useRef<HTMLPreElement>(null);
  const pinned = useRef(true);
  const screen = useQuery({
    queryKey: screenKey, queryFn: () => v2Api.chatLiveScreen(target),
    refetchInterval: query => query.state.status === "error" ? false : 900,
    // A terminal that went away does not come back under the same id.
    retry: false,
    gcTime: 0,
  });
  useEffect(() => { pinned.current = true; }, [id]);
  // Keep the newest output in view unless the user scrolled up to read.
  useEffect(() => {
    const el = pre.current;
    if (el && pinned.current) el.scrollTop = el.scrollHeight;
  }, [screen.data?.revision, id]);
  const ended = screen.isError;
  useEffect(() => { if (ended) onEnded(); }, [ended]);
  const press = useMutation({
    mutationFn: (input: SessionInput) => v2Api.chatLiveInput(target, input),
    onSuccess: () => {
      pinned.current = true;
      // The terminal reacts within a moment; look sooner than the next poll.
      for (const delay of [120, 500]) {
        setTimeout(() => void client.invalidateQueries({ queryKey: screenKey }), delay);
      }
    },
    onError: err => {
      toast.error(t("chat." + (typeof err === "string" && /^[a-zA-Z]+$/.test(err) ? err : "liveEnded"),
        { defaultValue: t("chat.liveEnded") }));
      void client.invalidateQueries({ queryKey: screenKey });
    },
  });
  const lines = screen.data?.lines ?? [];
  const off = ended || press.isPending || !lines.some(line => line.trim());
  return <section className="sc-term" data-fill={!!fill} aria-label={t("chat.terminal")}>
    <pre ref={pre} tabIndex={0} aria-live="off" onScroll={e => {
      const el = e.currentTarget;
      pinned.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
    }}>{ended ? t("chat.liveEnded") : screen.isPending ? t("loading") : lines.length ? lines.join("\n") : t("chat.terminalBlank")}</pre>
    <div className="sc-term-keys" role="group" aria-label={t("chat.liveKeys")}>
      {keys.map(({ label, hint, key, text }) =>
        // A choice is typed, not pasted: a menu reacts to a key press.
        <button key={label} type="button" disabled={off} title={t("chat." + hint, { value: label })}
          aria-label={t("chat." + hint, { value: label })}
          onClick={() => press.mutate(key ? { keys: [key] } : { keystrokes: text })}>{label}</button>)}
      <button type="button" className="sc-term-stop" disabled={off} title={t("chat.keyInterrupt")}
        onClick={() => press.mutate({ keys: ["ctrl-c"] })}>Ctrl+C</button>
    </div>
    <small>{t("chat.terminalHint")}</small>
  </section>;
}
