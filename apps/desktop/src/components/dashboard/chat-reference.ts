export function localReference(href: string) {
  if (!href || /^[#?]/.test(href)) return;
  // Separate URL fragments before decoding so an encoded # stays in the filename.
  const line = Number(href.match(/(?:#L|:)(\d+)(?::\d+|-L?\d+)?$/i)?.[1] ?? 0);
  const raw = href.replace(/[?#].*$|:\d+(?::\d+)?$/, "");
  let path: string;
  try {
    path = decodeURIComponent(raw).replace(/\\/g, "/");
  } catch {
    return;
  }
  if (/^file:/i.test(path)) {
    if (!/^file:(?:\/\/(?:localhost)?\/|\/\/[a-z]:\/|\/(?!\/))/i.test(path)) return;
    path = path.replace(/^file:(?:\/\/(?:localhost(?=\/))?)?/i, "");
  }
  if (!path || path.startsWith("//") || (/^[a-z][\w+.-]*:/i.test(path) && !/^[a-z]:\//i.test(path))) return;
  return { path, line };
}
