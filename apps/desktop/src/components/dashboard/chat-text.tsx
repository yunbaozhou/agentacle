import { createContext, isValidElement, memo, useContext, useState } from "react";
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import { FileCode2, FileText, FolderOpen } from "lucide-react";
import { v2Api, type ChatTarget } from "@/lib/v2-api";
import type { ReactNode } from "react";
import Markdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { Check, Copy } from "lucide-react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

export function CopyText({ text, code = false }: { text: string; code?: boolean }) {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);
  const label = t(code ? "chat.copyCode" : "chat.copyText");
  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch { toast.error(t("chat.copyFailed")); }
  }
  return <button onClick={copy} title={label} aria-label={label}>
    {copied ? <Check size={14}/> : <Copy size={14}/>}
  </button>;
}

export const ReferenceTarget = createContext<ChatTarget | undefined>(undefined);

function Reference({ href = "", children }: { href?: string; children?: ReactNode }) {
  const target = useContext(ReferenceTarget);
  const { t } = useTranslation();
  const [preview, setPreview] = useState<{path:string; text:string; line:number}>();
  const external = /^https?:\/\//i.test(href);
  if (!target || !href || /^[#?]|^\/\//.test(href) ||
      (!external && /^[a-z][\w+.-]*:/i.test(href) && !/^(file:\/\/\/|[a-z]:[\\/])/i.test(href))) {
    return <span>{children}</span>;
  }
  async function open() {
    if (!target) return;
    try {
      const local = external ? "" : decodeURIComponent(href.replace(/^file:\/\//i, ""));
      const line = Number(local.match(/(?:#L|:)(\d+)(?::\d+|-L?\d+)?$/i)?.[1] ?? 0);
      const path = local.replace(/[?#].*$|:\d+(?::\d+)?$/, "");
      const text = await v2Api.chatReference(target, external ? href : path, external);
      if (text != null) setPreview({path, text, line});
    } catch { toast.error(t(external ? "chat.linkFailed" : "chat.fileFailed")); }
  }
  return <>
    <button type="button" className="sc-reference" title={href} onClick={open}>{children}</button>
    {preview && <FileDrawer {...preview} target={target} close={() => setPreview(undefined)}/>}
  </>;
}

function FileDrawer({path,text,line,target,close}: {path:string; text:string; line:number; target:ChatTarget; close:()=>void}) {
  const { t } = useTranslation();
  const markdown = /\.(md|markdown|mdx|mdown)$/i.test(path);
  const [source, setSource] = useState(!markdown || !!line);
  const name = path.split(/[\\/]/).pop() || path;
  const Icon = markdown ? FileText : FileCode2;
  return <Sheet open modal={false} onOpenChange={open => { if (!open) close(); }}>
    <SheetContent className="sc-reader" aria-describedby={undefined}>
      <header>
        <Icon size={21} className="text-primary"/>
        <div className="min-w-0 flex-1">
          <SheetTitle className="truncate text-sm">{name}</SheetTitle>
          <div className="truncate text-xs text-muted-foreground" title={path}>{path}</div>
        </div>
        <button type="button" title={t("chat.openFolder")} aria-label={t("chat.openFolder")}
          onClick={() => void v2Api.chatOpenFolder(target, path).catch(() => toast.error(t("chat.directory")))}>
          <FolderOpen size={15}/>
        </button>
        <CopyText text={text}/>
      </header>
      <div className="sc-reader-tools">
        {markdown && [false,true].map(raw => <button key={String(raw)} aria-pressed={source === raw}
          onClick={() => setSource(raw)}>{t(raw ? "fileSource" : "filePreview")}</button>)}
        <span className="ml-auto font-mono">{name.split(".").pop()?.toUpperCase()} · UTF-8</span>
      </div>
      {source ? <SourceText text={text} line={line}/> :
        <div className="sc-reader-doc"><ChatText text={text}/></div>}
    </SheetContent>
  </Sheet>;
}

const tokens = /(\/\/.*|^\s*#.*|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\b(?:fn|pub|let|const|var|function|return|if|else|for|while|async|await|use|import|export|from|class|def|struct|enum|type|interface|match|impl|true|false|null|None|self|new|yield|try|catch|throw|\d+)\b)/g;

function SourceText({text,line}: {text:string; line:number}) {
  const lines = text.split(/\r?\n/);
  const compact = lines.length > 4000 || text.length > 150000;
  return <pre className="sc-reader-code" tabIndex={0}
    ref={el => { if (el && line) el.scrollTop = Math.max(0, line - 5) * 22; }}>
    {compact ? text : lines.map((value,i) => <span key={i} data-line={i+1} aria-current={line === i+1}>
      {value.split(tokens).map((part,j) => j%2 === 0 ? part :
        <span key={j} className={/^\s*(#|\/\/)/.test(part) ? "text-muted-foreground italic" :
          /^["']/.test(part) ? "text-emerald-700 dark:text-emerald-400" : "text-primary font-semibold"}>{part}</span>)}
    </span>)}
  </pre>;
}

const components: Components = {
  // Transcripts must not navigate the webview or load external resources.
  img: ({ alt }) => alt || null,
  a: Reference,
  table: ({ children }) => <div className="sc-table"><table>{children}</table></div>,
  pre: ({ children }) => {
    if (!isValidElement<{ className?: string; children?: string }>(children)) return <pre>{children}</pre>;
    const language = children.props.className?.match(/language-([^\s]+)/)?.[1];
    const code = String(children.props.children ?? "").replace(/\n$/, "");
    return <div className="sc-code">
      <div><span>{language}</span><CopyText text={code} code/></div>
      <pre>{children}</pre>
    </div>;
  },
};

// Keep previous turns out of the parsing path while the current answer streams.
export const ChatText = memo(function ChatText({ text, user = false }: { text: string; user?: boolean }) {
  return <div className="sc-prose">
    {/* React Markdown escapes raw HTML as text so pasted markup stays visible in user prompts. */}
    <Markdown skipHtml={!user} urlTransform={url => url} remarkPlugins={[remarkGfm]} components={components}>{text}</Markdown>
  </div>;
});
