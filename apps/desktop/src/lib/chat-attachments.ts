import type { ChatAttachment } from "./v2-api";

const textTypes = "txt md mdx csv tsv json jsonl js jsx ts tsx vue css scss html xml yaml yml toml py rs go java kt c h cpp hpp cs sql rb php sh ps1 swift dart log diff patch".split(" ");
const imageTypes = ["png", "jpg", "jpeg", "webp"];
export const acceptFiles = [...textTypes, "pdf", "docx", "xlsx", ...imageTypes].map(type => "." + type).join(",");
const mb = 1_000_000;
const textLimit = 1024 * 1024;
const encoder = new TextEncoder();
// Native clients receive extracted text and re-encoded images, not the original documents.
export const maxFiles = 20;
export const imageLimit = (agent?: string) => agent === "claude" ? 10 : 20;
const utf8 = new TextDecoder("utf-8", { fatal: true });

async function pdfText(bytes: Uint8Array) {
  const [pdf, worker] = await Promise.all([
    import("pdfjs-dist"),
    import("pdfjs-dist/build/pdf.worker.min.mjs?url"),
  ]);
  pdf.GlobalWorkerOptions.workerSrc = worker.default;
  const task = pdf.getDocument({ data: bytes, useWorkerFetch: false, disableFontFace: true, verbosity: 0 });
  try {
    const doc = await task.promise;
    if (doc.numPages > 1000) throw "pdfPages";
    let text = "";
    for (let i = 1; i <= doc.numPages; i++) {
      const page = await doc.getPage(i);
      const { items } = await page.getTextContent();
      text += items.map(item => "str" in item ? item.str + (item.hasEOL ? "\n" : " ") : "").join("") + "\n";
      page.cleanup();
      if (text.length > textLimit) throw "textLimit";
    }
    return text;
  } finally { await task.destroy(); }
}

function elements(root: Document | Element, tag: string) {
  return Array.from(root.getElementsByTagNameNS("*", tag));
}

async function officeText(bytes: Uint8Array, word: boolean) {
  const { Unzip, UnzipInflate } = await import("fflate");
  const docs = new Map<string, Document>();
  let budget = 16 * mb;
  let sheets = 0;
  const zip = new Unzip(entry => {
    if (word ? entry.name !== "word/document.xml" :
      !/^xl\/(sharedStrings|worksheets\/sheet\d+)\.xml$/.test(entry.name)) return;
    if ((entry.originalSize ?? 0) > budget) throw "officeLimit";
    if (entry.name.startsWith("xl/worksheets/") && ++sheets > 100) throw "sheetLimit";
    const decoder = new TextDecoder();
    let xml = "";
    entry.ondata = (error, chunk, done) => {
      if (error) throw "fileRead";
      budget -= chunk.length;
      if (budget < 0) throw "officeLimit";
      xml += decoder.decode(chunk, { stream: !done });
      if (!done) return;
      if (/<!DOCTYPE|<!ENTITY/i.test(xml)) throw "fileRead";
      const doc = new DOMParser().parseFromString(xml, "application/xml");
      if (doc.querySelector("parsererror")) throw "fileRead";
      docs.set(entry.name, doc);
    };
    entry.start();
  });
  zip.register(UnzipInflate);
  for (let i = 0; i < bytes.length; i += 4096) {
    zip.push(bytes.subarray(i, i + 4096), i + 4096 >= bytes.length);
  }
  const runs = (el: Element) => elements(el, "t").map(t => t.textContent).join("");
  if (word) {
    const doc = docs.get("word/document.xml");
    if (!doc) throw "fileRead";
    return elements(doc, "p").map(runs).join("\n");
  }
  const strings = docs.get("xl/sharedStrings.xml");
  const shared = strings ? elements(strings, "si").map(runs) : [];
  let result = "";
  for (const [path, doc] of docs) {
    if (!path.startsWith("xl/worksheets/")) continue;
    result += "[" + path.slice(14, -4) + "]\n";
    for (const row of elements(doc, "row")) {
      for (const cell of elements(row, "c")) {
        const raw = elements(cell, "v")[0]?.textContent ?? "";
        const type = cell.getAttribute("t");
        const value = type === "s" ? shared[Number(raw)] : type === "inlineStr" ? runs(cell) : raw;
        if (value) result += (cell.getAttribute("r") ?? "") + "=" + value + "\t";
        if (result.length > textLimit) throw "textLimit";
      }
      result += "\n";
    }
  }
  return result;
}

async function imageData(file: File, limit: number) {
  const bitmap = await createImageBitmap(file);
  try {
    const scale = Math.min(1, 2048 / Math.max(bitmap.width, bitmap.height));
    const canvas = document.createElement("canvas");
    canvas.width = Math.max(1, Math.round(bitmap.width * scale));
    canvas.height = Math.max(1, Math.round(bitmap.height * scale));
    const ctx = canvas.getContext("2d");
    if (!ctx) throw "fileRead";
    ctx.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
    let data = canvas.toDataURL("image/png");
    if (data.length > limit) {
      ctx.globalCompositeOperation = "destination-over";
      ctx.fillStyle = "#fff";
      ctx.fillRect(0, 0, canvas.width, canvas.height);
      data = canvas.toDataURL("image/jpeg", 0.9);
    }
    return data.split(",")[1];
  } finally { bitmap.close(); }
}

// The backend rechecks all text. Mask common credential lines before preview, too.
function redact(text: string) {
  return text.replace(/-----BEGIN [^\n]*PRIVATE KEY-----[\s\S]*?(?:-----END [^\n]*PRIVATE KEY-----|$)/gi, "••••••")
    .replace(/^.*(?:sk-|bearer |ghp_|github_pat_|aiza|akia|xoxb-|glpat-|api[_ -]?key|access_token|auth_token|authorization:|password|secret[:=]|token[:=]|[a-z0-9_-]{32}).*$/gim,
      line => line.trimEnd().endsWith(":") || line.trimEnd().endsWith("=") ? "••••••:" : "••••••")
    .replace(/••••••:\r?\n[^\n]*/g, "••••••\n••••••");
}

export function attachmentName(file: File) {
  return redact(file.name).replace(/[\r\n]/g, " ");
}

export async function readAttachment(file: File, agent?: string): Promise<ChatAttachment> {
  if (!file.size) throw "fileEmpty";
  const ext = file.name.split(".").pop()?.toLowerCase() ?? "";
  const name = attachmentName(file);
  if (imageTypes.includes(ext)) {
    if (file.size > 20 * mb) throw "rawImageLimit";
    const data = await imageData(file, imageLimit(agent) * mb);
    if (!data) throw "fileRead";
    return { name, kind: "image", data };
  }
  if (!textTypes.includes(ext) && !["pdf","docx","xlsx"].includes(ext)) throw "fileType";
  if (file.size > 50 * mb) throw "documentLimit";
  if (textTypes.includes(ext) && file.size > textLimit) throw "textLimit";
  const bytes = new Uint8Array(await file.arrayBuffer());
  const text = ext === "pdf" ? await pdfText(bytes) :
    ext === "docx" || ext === "xlsx" ? await officeText(bytes, ext === "docx") : utf8.decode(bytes);
  if (!text.trim() || text.includes("\0") || (ext === "xlsx" && !text.includes("="))) throw "fileRead";
  if (encoder.encode(text).length > textLimit) throw "textLimit";
  return { name, kind: "text", data: redact(text) };
}

export function imageSrc(file: ChatAttachment) {
  return "data:image/" + (file.data.startsWith("iVBOR") ? "png" : "jpeg") + ";base64," + file.data;
}

export function attachmentError(files: ChatAttachment[], agent?: string) {
  if (files.length > maxFiles) return "fileCount";
  let images = 0;
  let text = 0;
  for (const f of files) {
    if (f.kind === "image") {
      if (f.data.length > imageLimit(agent) * mb) return "encodedImageLimit";
      images += f.data.length;
    } else text += encoder.encode(f.data).length;
  }
  if (images > 50 * mb) return "imagesLimit";
  if (text > textLimit) return "textLimit";
  return null;
}
