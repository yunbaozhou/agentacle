import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ArrowRight, FileDiff, MessageCircleQuestion, Terminal } from "lucide-react";
import { Button } from "@/components/ui/button";
import { v2Api, type ChatTarget, type CodexQuestion, type DecisionCard } from "@/lib/v2-api";

function QuestionField({ q, name, busy, value, change, pick }: {
  q: DecisionCard["questions"][number]; name: string; busy: boolean; value: string; change: (value: string) => void;
  pick?: (value: string) => void;
}) {
  const { t } = useTranslation();
  const [custom, setCustom] = useState(!q.options.some(([label]) => value === label));
  return <fieldset disabled={busy}>
    <legend>{q.title}</legend>
    {q.options.map(([label, desc], j) => pick ? <button type="button" key={j}
      className="sc-pick" data-selected={!custom && value === label}
      onClick={() => { setCustom(false); pick(label); }}>
      <span>{label}</span><ArrowRight size={15} aria-hidden="true"/>
    </button> : <label key={j}>
      <input type="radio" name={name} checked={!custom && value === label}
        onChange={() => { setCustom(false); change(label); }}/>
      <span>{label}{desc && <span>{desc}</span>}</span>
    </label>)}
    {q.other && <input type="text" autoComplete="off" maxLength={4000} aria-label={q.title}
      placeholder={t("decision.custom")} value={custom ? value : ""}
      onChange={event => { setCustom(true); change(event.target.value); }}
      onKeyDown={event => {
        if (pick && event.key === "Enter" && !event.nativeEvent.isComposing && !event.repeat && event.currentTarget.value.trim()) {
          event.preventDefault();
          pick(event.currentTarget.value.trim());
        }
      }}/>}
  </fieldset>;
}

export function CodexQuestions({ questions, target, refresh, open }: {
  questions: CodexQuestion[]; target: ChatTarget; refresh: () => void; open: () => void;
}) {
  const { t } = useTranslation();
  const [answers, setAnswers] = useState(() => questions.map(() => ""));
  const [index, setIndex] = useState(0);
  const [status, setStatus] = useState("");
  const busy = status === "sending" || status === "waiting" || status === "expired";
  const question = questions[index];
  const last = index === questions.length - 1;
  useEffect(() => {
    if (status !== "waiting") return;
    const timer = setTimeout(() => setStatus("expired"), 12000);
    return () => clearTimeout(timer);
  }, [status]);

  async function advance(value: string) {
    if (busy) return;
    const next = answers.map((answer, i) => i === index ? value : answer);
    setAnswers(next);
    if (!last) {
      setStatus("");
      setIndex(index + 1);
      return;
    }
    setStatus("sending");
    try {
      await v2Api.chatDecide(target.sessionId, questions.map(q => q.id).join("."), "answer", next, target);
      // Only the transcript confirms delivery. Never optimistically dismiss or resend.
      setStatus("waiting");
    } catch (err) {
      setStatus(err === "invalidDecision" ? "invalid" : err === "codexQuestionUnavailable" ? "unavailable" : "expired");
    }
    refresh();
  }
  return <section className="sc-card" aria-label={t("decision.question")}>
    <h3 aria-live="polite"><MessageCircleQuestion size={16}/>Codex · {t("decision.question")}
      {questions.length > 1 && <span>{index + 1} / {questions.length}</span>}
      {!!question.options.length && <span className="text-xs font-normal text-muted-foreground">
        {t(last ? "decision.pickSend" : "decision.pickNext")}
      </span>}</h3>
    <QuestionField key={question.id} name={question.id} busy={busy} value={answers[index]}
      q={{ title: question.title, options: question.options.map(label => [label, ""]), other: true }}
      pick={advance}
      change={text => {
        setStatus("");
        setAnswers(prev => prev.map((answer, i) => i === index ? text : answer));
      }}/>
    {status && <p role="status" className={status === "sending" || status === "waiting" ? "" : "sc-error"}>
      {t("decision." + status)}
    </p>}
    <div>
      <Button size="sm" variant="ghost" onClick={open}>{t("chat.openOriginal", { name: "Codex" })}</Button>
      {index > 0 && <Button size="sm" variant="outline" disabled={busy}
        onClick={() => { setStatus(""); setIndex(index - 1); }}>{t("decision.previous")}</Button>}
      <Button size="sm" variant="outline" className="ml-auto" disabled={busy}
        onClick={() => void advance("")}>{t("decision.skip")}</Button>
      <Button size="sm" disabled={busy || !answers[index].trim()}
        onClick={() => void advance(answers[index].trim())}>{t(last ? "chat.send" : "decision.next")}</Button>
    </div>
  </section>;
}

export function SessionDecision({ card, run, agent }: { card: DecisionCard; run: string; agent: string }) {
  const { t } = useTranslation();
  const [answers, setAnswers] = useState(() => card.questions.map(() => ""));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const Icon = card.kind === "command" ? Terminal : card.kind === "files" ? FileDiff : MessageCircleQuestion;
  const answer = (index: number, text: string) =>
    setAnswers(prev => prev.map((value, i) => i === index ? text : value));
  async function submit(choice: string) {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      await v2Api.chatDecide(run, card.id, choice, choice === "answer" ? answers : []);
    } catch (err) {
      setError(err === "invalidDecision" ? "invalid" : "expired");
      setBusy(err !== "invalidDecision");
    }
  }
  const title = t("decision." + card.kind);
  return <section className="sc-card" aria-label={title}>
    <h3><Icon size={16}/>{agent} · {title}</h3>
    {card.reason && <p>{card.reason}</p>}
    {card.detail && <pre tabIndex={0}>{card.detail}</pre>}
    {!card.choices.length || (!card.detail && !card.questions.length) ? <p>{t("decision.restricted")}</p> : null}
    {card.questions.map((q, i) => <QuestionField key={i} q={q} name={card.id + "-" + i}
      busy={busy} value={answers[i]} change={text => answer(i, text)}/>)}
    {error && <p className="sc-error" role="alert">{t("decision." + error)}</p>}
    <div>{!card.choices.length && <Button size="sm" variant="outline" disabled={busy}
      onClick={async () => {
        setBusy(true);
        try { await v2Api.chatStop(run); }
        catch { setBusy(false); setError("expired"); }
      }}>{t("decision.cancel")}</Button>}
    {card.choices.map(choice => <Button key={choice} size="sm"
      variant={choice === "accept" || choice === "answer" ? "default" : "outline"}
      disabled={busy || (choice === "answer" && answers.some(text => !text.trim()))}
      onClick={() => void submit(choice)}>{t("decision." + choice)}</Button>)}</div>
  </section>;
}
