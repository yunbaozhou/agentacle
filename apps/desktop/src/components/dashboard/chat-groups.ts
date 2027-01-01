type Item = { id: string; prompt?: unknown; unsent?: boolean; s: { pinned?: boolean } };

export function visibleSessions<T extends { id: string }>(rows: T[], active: string, pages: number) {
  const limit = 5 + pages * 10;
  const visible = rows.slice(0, limit);
  const selected = rows.findIndex(row => row.id === active);
  if (selected >= limit) visible.push(rows[selected]);
  return { visible, remaining: rows.length - visible.length };
}

// Input is newest first, so insertion order also ranks folders by last activity.
export function sessionGroups<T extends Item>(
  rows: T[], hidden: Set<string>, folderFor: (item: T) => string | undefined,
) {
  type Section = { id: string; label?: string; path?: string; rows: T[] };
  const groups = new Map<string, Section>();
  function append(row: T, label?: string, path?: string) {
    const id = label ?? JSON.stringify(["project", path]);
    let group = groups.get(id);
    if (!group) {
      group = { id, label, path, rows: [] };
      groups.set(id, group);
    }
    group.rows.push(row);
  }
  for (const row of rows) {
    const status = row.prompt ? "decisions" : hidden.has(row.id) ? "removed" : row.s.pinned ? "pinned" : undefined;
    const path = folderFor(row);
    // Recent is a flat view of the same rows, independent of their home folders.
    if (!status && !row.unsent) append(row, "otherSessions");
    if (status) append(row, status);
    else if (path) append(row, undefined, path);
    else if (row.unsent) append(row, "new");
  }
  const rank = (id: string) => {
    if (id === "pinned") return 0;
    if (id === "otherSessions") return 1;
    if (id === "decisions") return 2;
    return id === "removed" ? 4 : 3;
  };
  return [...groups.values()].sort((a, b) => rank(a.id) - rank(b.id));
}
