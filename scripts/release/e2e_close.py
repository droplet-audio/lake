#!/usr/bin/env python3
"""Ask Lake's window to close the way a window manager does (WM_DELETE_WINDOW),
so Lake quits through its normal path and installs a waiting update.

    e2e_close.py [title]          (default title: Lake; needs python-xlib and $DISPLAY)
"""

import sys
import time

from Xlib import X, display, protocol


def windows(d, root):
    for w in root.query_tree().children:
        yield w
        yield from windows(d, w)


def main() -> int:
    title = sys.argv[1] if len(sys.argv) > 1 else "Lake"
    d = display.Display()
    root = d.screen().root
    wm_protocols = d.intern_atom("WM_PROTOCOLS")
    wm_delete = d.intern_atom("WM_DELETE_WINDOW")
    deadline = time.time() + 30
    while time.time() < deadline:
        for w in windows(d, root):
            try:
                name = w.get_wm_name()
                protos = w.get_wm_protocols() or []
            except Exception:
                continue
            if name == title and wm_delete in protos:
                ev = protocol.event.ClientMessage(
                    window=w, client_type=wm_protocols, data=(32, [wm_delete, X.CurrentTime, 0, 0, 0])
                )
                w.send_event(ev, event_mask=X.NoEventMask)
                d.flush()
                print(f"asked window {w.id:#x} '{name}' to close")
                return 0
        time.sleep(0.5)
    print(f"no window titled {title!r}", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main())
