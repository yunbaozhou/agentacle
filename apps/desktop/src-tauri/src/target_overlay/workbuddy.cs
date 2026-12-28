// Electron 37 can expose the composer through MSAA even when the managed
// UI Automation client only sees the D3D surface. Never read accValue.
using System;
using System.Runtime.InteropServices;
using Accessibility;

public static class WorkBuddy {
    [DllImport("user32.dll")]
    static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);

    [DllImport("oleacc.dll")]
    static extern int AccessibleObjectFromWindow(IntPtr window, uint id, ref Guid iid,
        [MarshalAs(UnmanagedType.Interface)] out IAccessible root);

    const int Document = 15, Pane = 16, Group = 20, Editor = 42, Button = 43;
    const int Invisible = 0x8000, Offscreen = 0x10000;

    public static string Locate(IntPtr window) {
        // Match Tauri's physical desktop coordinates on mixed-DPI displays.
        SetThreadDpiAwarenessContext(new IntPtr(-4));
        Guid iid = typeof(IAccessible).GUID;
        IAccessible root;
        if (AccessibleObjectFromWindow(window, 0xfffffffc, ref iid, out root) != 0) return null;
        int budget = 220;
        return Find(root, 0, ref budget);
    }

    // Search from the end of the document. The toolbar follows the editor,
    // so the first small common ancestor gives the actual rounded border.
    static string Find(IAccessible node, int depth, ref int budget) {
        if (depth > 32 || --budget < 0) return null;
        int role = (int)node.get_accRole(0);
        if (role == Button) {
            int x, y, w, h;
            node.accLocation(out x, out y, out w, out h, 0);
            if (h < 16 || Math.Abs(w - h) > 2 || ((int)node.get_accState(0) & (Invisible | Offscreen)) != 0)
                return null;
            string label = node.get_accName(0);
            bool running = label == "停止" || label == "Stop";
            if (!running && label != "发送" && label != "Send") return null;
            IAccessible parent = node;
            for (int i = 0; i < 6; i++) {
                parent = parent.accParent as IAccessible;
                if (parent == null) break;
                int left, top, width, height;
                parent.accLocation(out left, out top, out width, out height, 0);
                if (width < 5 * w || height < 2 * h) continue;
                if (Math.Abs(left + width - x - w) > w || Math.Abs(top + height - y - h) > h)
                    break;
                if (HasEditor(parent, y, width, 0, ref budget))
                    return String.Join(",", left, top, width, running ? 1 : 0);
            }
            return null;
        }
        if (role != Pane && role != Document && role != Group) return null;
        for (int i = node.accChildCount; i > 0 && budget > 0; i--) {
            var child = node.get_accChild(i) as IAccessible;
            if (child == null) continue;
            string match = Find(child, depth + 1, ref budget);
            if (match != null) return match;
        }
        return null;
    }

    static bool HasEditor(IAccessible node, int toolbarY, int width, int depth, ref int budget) {
        if (depth > 5 || --budget < 0) return false;
        int role = (int)node.get_accRole(0);
        if (role == Editor) {
            int x, y, w, h;
            node.accLocation(out x, out y, out w, out h, 0);
            return y < toolbarY && w > width / 2 && h > 0 &&
                ((int)node.get_accState(0) & (Invisible | Offscreen)) == 0;
        }
        if (role != Group) return false;
        int count = node.accChildCount;
        for (int i = 1; i <= count && budget > 0; i++) {
            var child = node.get_accChild(i) as IAccessible;
            if (child != null && HasEditor(child, toolbarY, width, depth + 1, ref budget))
                return true;
        }
        return false;
    }
}
