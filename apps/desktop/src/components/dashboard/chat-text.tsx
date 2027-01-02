import { createContext, isValidElement, memo, useCallback, useContext, useLayoutEffect, useRef, useState } from "react";
import { FileCode2, FileText, FolderOpen, ImageIcon, X } from "lucide-react";
import { v2Api, type ChatTarget } from "@/lib/v2-api";
import type { ReactNode } from "react";
import Markdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { Check, Copy } from "lucide-react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { localReference } from "./chat-reference";
import { ChatImageLightbox } from "./chat-image-lightbox";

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

type Preview = { path: string; text: string; line: number; target?: ChatTarget };
const ReferenceTarget = createContext<{
  target: ChatTarget;
  begin: () => (file: Preview) => void;
} | undefined>(undefined);

export function ChatWorkspace({ session, target, children }: {
  session: string; target?: ChatTarget; children: ReactNode;
}) {
  const { t } = useTranslation();
  const [preview, setPreview] = useState<Preview & { id: number }>();
  const [width, setWidth] = useState(46);
  const request = useRef(0);
  const close = useCallback(() => {
    request.current++;
    setPreview(undefined);
  }, []);
  useLayoutEffect(close, [session, close]);
  function begin() {
    const id = ++request.current;
    return (file: Preview) => {
      if (id === request.current) setPreview({ ...file, id });
    };
  }
  function resize(percent: number) {
    setWidth(Math.max(30, Math.min(60, Math.round(percent))));
  }
  return <div className="sc-workspace" onKeyDown={e => {
    if (preview && e.key === "Escape" && !e.defaultPrevented && !e.nativeEvent.isComposing &&
        e.currentTarget.contains(e.target as Node)) close();
  }}>
    <ReferenceTarget.Provider value={target && { target, begin }}>
    <main>{children}</main>
    {preview && <>
      <div className="sc-reader-grip" role="separator" aria-label={t("filePreview")} tabIndex={0}
        aria-orientation="vertical" aria-valuemin={30} aria-valuemax={60} aria-valuenow={width}
        onPointerDown={e => {
          if (e.button === 0) e.currentTarget.setPointerCapture(e.pointerId);
        }}
        onPointerMove={e => {
          if (!e.currentTarget.hasPointerCapture(e.pointerId)) return;
          const bounds = e.currentTarget.parentElement!.getBoundingClientRect();
          resize(100 * (bounds.right - e.clientX) / bounds.width);
        }}
        onDoubleClick={() => setWidth(46)}
        onKeyDown={e => {
          if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
          e.preventDefault();
          resize(width + (e.key === "ArrowLeft" ? 2 : -2));
        }}/>
      <section className="sc-reader" aria-label={t("filePreview")} style={{width: width + "%"}}>
        <FileReaderPanel key={preview.id} {...preview} close={close}/>
      </section>
    </>}
    </ReferenceTarget.Provider>
  </div>;
}

function Reference({ href = "", children }: { href?: string; children?: ReactNode }) {
  const context = useContext(ReferenceTarget);
  const target = context?.target;
  const { t } = useTranslation();
  const [loading, setLoading] = useState(false);
  const external = /^https?:\/\//i.test(href);
  const local = external ? undefined : localReference(href);
  if (!target || (!external && !local)) {
    return <span>{children}</span>;
  }
  async function open() {
    if (!target || !context || loading) return;
    const show = local && context.begin();
    setLoading(true);
    try {
      const text = await v2Api.chatReference(target, local?.path ?? href, external);
      if (local && text != null) show?.({...local, text, target});
    } catch {
      if (!local) toast.error(t("chat.linkFailed"));
      else toast.error(t("chat.fileFailed"), {
        action: { label: t("chat.openFolder"), onClick: () => {
          void v2Api.chatOpenFolder(target, local.path).catch(() => toast.error(t("chat.fileMissing")));
        } },
      });
    }
    finally { setLoading(false); }
  }
  return <button type="button" className="sc-reference" title={href} onClick={open} disabled={loading} aria-busy={loading}>
      {/* A linked Markdown image should only activate the outer link. */}
      <ReferenceTarget.Provider value={undefined}>{children}</ReferenceTarget.Provider>
      {loading && <span role="status"> · {t("loading")}</span>}
    </button>;
}

export function RequestAttachments({ parts, images }: { parts: string[]; images?: (string | null)[] }) {
  const context = useContext(ReferenceTarget);
  const { t } = useTranslation();
  const [preview, setPreview] = useState<{ src: string; name: string }>();
  let imageIndex = 0;
  return <div className="sc-request-files">
    {parts.map((name, i) => {
      if (i % 2) return null;
      const body = parts[i + 1]?.replace(/^\r?\n/, "");
      const image = !body?.trim() && /\.(png|jpe?g|webp|gif)$/i.test(name) ? images?.[imageIndex++] : null;
      const text = image || body;
      const available = !!text?.trim() && (!!context || !!image);
      return <button key={i} type="button" disabled={!available} title={available ? name : t("chat.attachmentUnavailable")}
        onClick={() => {
          if (image) setPreview({ src: image, name });
          else if (context && text) context.begin()({ path: name, text, line: 0 });
        }}>
        {image ? <img src={image} alt="" loading="lazy" decoding="async"/> : <FileText size={15}/>}
        <span>{name}</span>
        {!available && <small>{t("chat.attachmentUnavailable")}</small>}
      </button>;
    })}
    {preview && <ChatImageLightbox src={preview.src} name={preview.name} close={() => setPreview(undefined)}/>}
  </div>;
}

const StaticHtml = memo(function StaticHtml({ text, name }: { text: string; name: string }) {
  // Parse without a browsing context, preserving body styles but removing navigation.
  const doc = document.implementation.createHTMLDocument();
  doc.documentElement.innerHTML = text;
  doc.querySelectorAll("meta,base,link,script,iframe,object,embed,animate,set").forEach(el => el.remove());
  doc.querySelectorAll("a,area").forEach(el => {
    el.removeAttribute("href");
    el.removeAttribute("xlink:href");
  });
  const policy = doc.createElement("meta");
  policy.httpEquiv = "Content-Security-Policy";
  policy.content = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'";
  doc.head.prepend(policy);
  return <iframe title={name} sandbox="" referrerPolicy="no-referrer" className="min-h-0 flex-1 w-full bg-white"
    srcDoc={"<!doctype html>" + doc.documentElement.outerHTML}/>;
});

const FileReaderPanel = memo(function FileReaderPanel({path,text,line,target,close}: Preview & {close:()=>void}) {
  const { t } = useTranslation();
  const markdown = /\.(md|markdown|mdx|mdown)$/i.test(path);
  const html = /\.html?$/i.test(path);
  const image = /\.(png|jpe?g|gif|webp|svg)$/i.test(path) && /^data:image\/(png|jpeg|gif|webp|svg\+xml);base64,/.test(text);
  const [source, setSource] = useState(!(markdown || html) || !!line);
  const [failed, setFailed] = useState(false);
  const [enlarged, setEnlarged] = useState(false);
  const name = path.split(/[\\/]/).pop() || path;
  const Icon = image ? ImageIcon : markdown ? FileText : FileCode2;
  return <>
      <header>
        <Icon size={21} className="text-primary"/>
        <div className="min-w-0 flex-1">
          <h2 className="truncate text-sm" title={name}>{name}</h2>
          {target && <div className="truncate text-xs text-muted-foreground" title={path}>{path}</div>}
        </div>
        {target && <button type="button" title={t("chat.openFolder")} aria-label={t("chat.openFolder")}
          onClick={() => void v2Api.chatOpenFolder(target, path).catch(() => toast.error(t("chat.fileMissing")))}>
          <FolderOpen size={15}/>
        </button>}
        {!image && <CopyText text={text}/>}
        <button type="button" title={t("chat.close")} aria-label={t("chat.close")} onClick={close}><X size={16}/></button>
      </header>
      <div className="sc-reader-tools">
        {(markdown || html) && [false,true].map(raw => <button key={String(raw)} aria-pressed={source === raw}
          onClick={() => setSource(raw)}>{t(raw ? "fileSource" : "filePreview")}</button>)}
        <span className="ml-auto font-mono">{name.split(".").pop()?.toUpperCase()}{!image && " · UTF-8"}</span>
      </div>
      {image ? <div className="flex flex-1 min-h-0 items-center justify-center p-4">
        {failed ? <p role="alert">{t("chat.fileFailed")}</p> :
          <img className="max-h-full max-w-full object-contain cursor-zoom-in select-none" src={text} alt={name}
            title={t("chat.enlargeImage")} role="button" tabIndex={0} aria-haspopup="dialog"
            onClick={() => setEnlarged(true)} onError={() => setFailed(true)}
            onKeyDown={e => {
              if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                setEnlarged(true);
              }
            }}/>}
        {enlarged && <ChatImageLightbox src={text} name={name} close={() => setEnlarged(false)}/>}
      </div> : source ? <SourceText text={text} line={line}/> :
        html ? <StaticHtml text={text} name={name}/> :
        <div className="sc-reader-doc"><ChatText text={text}/></div>}
  </>;
});

const tokens = /(\/\/.*|^\s*#.*|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\b(?:fn|pub|let|const|var|function|return|if|else|for|while|async|await|use|import|export|from|class|def|struct|enum|type|interface|match|impl|true|false|null|None|self|new|yield|try|catch|throw|\d+)\b)/g;

function SourceText({text,line}: {text:string; line:number}) {
  const lines = text.length > 150000 ? null : text.split(/\r?\n/);
  return <pre className="sc-reader-code" tabIndex={0}
    ref={el => { if (el && line) el.scrollTop = Math.max(0, line - 5) * 22; }}>
    {!lines || lines.length > 4000 ? text : lines.map((value,i) => <span key={i} data-line={i+1} aria-current={line === i+1}>
      {value.split(tokens).map((part,j) => j%2 === 0 ? part :
        <span key={j} className={/^\s*(#|\/\/)/.test(part) ? "text-muted-foreground italic" :
          /^["']/.test(part) ? "text-emerald-700 dark:text-emerald-400" : "text-primary font-semibold"}>{part}</span>)}
    </span>)}
  </pre>;
}

const components: Components = {
  // Transcripts must not navigate the webview or load external resources.
  img: ({ src, alt }) => typeof src === "string" && !/^https?:|^data:/i.test(src)
    ? <Reference href={src}>{alt || src.split(/[\\/]/).pop()}</Reference> : alt || null,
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
