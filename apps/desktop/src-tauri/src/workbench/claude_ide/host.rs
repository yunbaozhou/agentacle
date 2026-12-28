use std::collections::HashMap;

// PROCESSENTRY32W, including the pointer-sized heap field on 64-bit Windows.
#[repr(C)]
struct Entry {
    size: u32,
    usage: u32,
    pid: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent: u32,
    priority: i32,
    flags: u32,
    exe: [u16; 260],
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
    fn Process32FirstW(handle: isize, entry: *mut Entry) -> i32;
    fn Process32NextW(handle: isize, entry: *mut Entry) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
    fn GetProcessTimes(
        handle: isize,
        created: *mut u64,
        exit: *mut u64,
        kernel: *mut u64,
        user: *mut u64,
    ) -> i32;
    fn CloseHandle(handle: isize) -> i32;
}

pub(super) fn started(pid: u32) -> Option<u64> {
    unsafe {
        let process = OpenProcess(0x1000, 0, pid); // PROCESS_QUERY_LIMITED_INFORMATION
        if process == 0 {
            return None;
        }
        let (mut created, mut exit, mut kernel, mut user) = (0, 0, 0, 0);
        let ok = GetProcessTimes(process, &mut created, &mut exit, &mut kernel, &mut user);
        CloseHandle(process);
        (ok != 0 && exit == 0).then_some(created)
    }
}

type Tree = HashMap<u32, (u32, String)>;

fn snapshot() -> Tree {
    let mut tree = Tree::new();
    unsafe {
        let handle = CreateToolhelp32Snapshot(2, 0); // TH32CS_SNAPPROCESS
        if handle == -1 {
            return tree;
        }
        let mut entry: Entry = std::mem::zeroed();
        entry.size = std::mem::size_of::<Entry>() as u32;
        let mut ok = Process32FirstW(handle, &mut entry);
        while ok != 0 {
            let end = entry
                .exe
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.exe.len());
            tree.insert(
                entry.pid,
                (
                    entry.parent,
                    String::from_utf16_lossy(&entry.exe[..end]).to_ascii_lowercase(),
                ),
            );
            ok = Process32NextW(handle, &mut entry);
        }
        CloseHandle(handle);
    }
    tree
}

pub(super) enum Host {
    Terminal(u32),
    Editor,
}

pub(super) fn resolve(pid: u32, created: u64) -> Option<Host> {
    let tree = snapshot();
    if started(pid)? != created || !matches!(tree.get(&pid)?.1.as_str(), "claude.exe" | "node.exe")
    {
        return None;
    }
    walk(&tree, pid, created, started)
}

fn walk(
    tree: &Tree,
    mut pid: u32,
    mut time: u64,
    start: impl Fn(u32) -> Option<u64>,
) -> Option<Host> {
    for _ in 0..32 {
        let (parent, exe) = tree.get(&pid)?;
        match exe.as_str() {
            "windowsterminal.exe" => return Some(Host::Terminal(pid)),
            "code.exe" => return Some(Host::Editor),
            "explorer.exe" | "agentacle-desktop.exe" => return None,
            _ => {}
        }
        // Classic console hosts are children of the console creator.
        let mut consoles = tree
            .iter()
            .filter(|(_, (owner, name))| *owner == pid && name == "conhost.exe");
        if let (Some((&id, _)), None) = (consoles.next(), consoles.next()) {
            if start(id).is_some_and(|t| t >= time) && super::terminal_window(id).is_some() {
                return Some(Host::Terminal(id));
            }
        }
        let parent_start = start(*parent)?;
        if parent_start > time {
            return None;
        }
        pid = *parent;
        time = parent_start;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_shells_and_reused_parents() {
        let tree = Tree::from([
            (1, (2, "claude.exe".into())),
            (2, (3, "powershell.exe".into())),
            (3, (4, "herdr.exe".into())),
            (4, (0, "windowsterminal.exe".into())),
        ]);
        assert!(matches!(
            walk(&tree, 1, 10, |_| Some(5)),
            Some(Host::Terminal(4))
        ));
        assert!(walk(&tree, 1, 10, |_| Some(11)).is_none());
        assert!(walk(&tree, 1, 10, |_| None).is_none());
    }
}
