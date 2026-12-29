#!/usr/bin/env python3
"""Vexo Desktop Bridge: compact AT-SPI2 semantic UI map, native actions, and screenshots.

Works on Linux desktops (GNOME/KDE/Wayland/X11) with pyatspi + D-Bus portals and
gracefully reports unavailable capabilities without faking success.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.parse

INTERACTIVE_ROLES = {
    "push button",
    "toggle button",
    "menu item",
    "check box",
    "radio button",
    "text",
    "entry",
    "password text",
    "combo box",
    "link",
    "page tab",
    "list item",
    "icon",
    "spin button",
    "slider",
    "terminal",
}

CONTAINER_ROLES = {
    "application",
    "frame",
    "dialog",
    "window",
    "panel",
    "scroll pane",
    "split pane",
    "filler",
    "viewport",
    "list",
    "table",
    "tree",
    "tree table",
    "tool bar",
    "menu",
    "menu bar",
    "page tab list",
    "document web",
    "section",
    "grouping",
}

MAX_VISITS = 500
MAX_DEPTH = 10
MAX_WALL_SECS = 3.0


def _configure_atspi_timeout(rpc_ms: int = 300, startup_ms: int = 1000) -> None:
    try:
        import gi

        gi.require_version("Atspi", "2.0")
        from gi.repository import Atspi

        Atspi.set_timeout(rpc_ms, startup_ms)
    except Exception:
        pass


def _cache_path() -> str:
    return f"/tmp/vexo-a11y-map-{os.getuid()}.json"


def _write_cache(data: dict) -> None:
    path = _cache_path()
    try:
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            json.dump(data, f)
        os.chmod(path, 0o600)
    except Exception:
        pass


def _read_cache() -> dict:
    try:
        with open(_cache_path(), "r", encoding="utf-8") as f:
            return json.load(f)
    except Exception:
        return {}


def _gsettings_a11y_enabled():
    gs = shutil.which("gsettings")
    if not gs:
        return None
    try:
        out = subprocess.run(
            [gs, "get", "org.gnome.desktop.interface", "toolkit-accessibility"],
            capture_output=True,
            text=True,
            timeout=3,
        )
        val = out.stdout.strip().lower()
        if val == "true":
            return True
        if val == "false":
            return False
    except Exception:
        pass
    return None


def _node_state(node, state_enum):
    try:
        import pyatspi

        return node.getState().contains(state_enum)
    except Exception:
        return False


def _node_actions(node) -> list[str]:
    names = []
    try:
        act = node.queryAction()
        for i in range(min(4, act.nActions)):
            nm = act.getName(i)
            if nm:
                names.append(str(nm))
    except Exception:
        pass
    return names


def _node_bbox(node):
    try:
        comp = node.queryComponent()
        ext = comp.getExtents(0)  # DESKTOP_COORDS
        if ext and ext.width > 0 and ext.height > 0:
            return [int(ext.x), int(ext.y), int(ext.width), int(ext.height)]
    except Exception:
        pass
    return None


def cmd_map(app_filter: str | None, max_elements: int) -> dict:
    _configure_atspi_timeout(300, 1000)
    try:
        import pyatspi
    except Exception as exc:
        return {"ok": False, "error": f"pyatspi unavailable: {exc}", "apps": [], "elements": []}

    cap = max(1, min(50, int(max_elements or 45)))
    try:
        desktop = pyatspi.Registry.getDesktop(0)
    except Exception as exc:
        return {"ok": False, "error": f"AT-SPI2 bus unreachable: {exc}", "apps": [], "elements": []}

    flt = (app_filter or "").strip().lower()
    apps: list[str] = []
    elements: list[dict] = []
    seen = set()
    visits = 0
    deadline = time.monotonic() + MAX_WALL_SECS

    STATE_SHOWING = pyatspi.STATE_SHOWING
    STATE_VISIBLE = pyatspi.STATE_VISIBLE

    try:
        app_count = min(desktop.childCount, 20)
    except Exception:
        app_count = 0

    per_app_cap = max(60, MAX_VISITS // max(1, min(app_count, 6)))

    for app_idx in range(app_count):
        if len(elements) >= cap or visits >= MAX_VISITS or time.monotonic() >= deadline:
            break
        try:
            app_node = desktop.getChildAtIndex(app_idx)
            if app_node is None:
                continue
            app_name = str(app_node.name or f"app_{app_idx}")
            top_children = int(app_node.childCount)
        except Exception:
            continue
        if not app_node or not app_name or top_children <= 0:
            continue

        if app_name and app_name not in ("ibus-extension-gtk3", "xdg-desktop-portal-gtk"):
            apps.append(app_name)
        if flt and flt not in app_name.lower():
            continue

        app_visits = 0
        stack = [(app_node, [app_idx], 0)]
        while stack and len(elements) < cap and visits < MAX_VISITS and app_visits < per_app_cap:
            if time.monotonic() >= deadline:
                break
            node, idx_path, depth = stack.pop()
            visits += 1
            app_visits += 1
            try:
                role = str(node.getRoleName() or "").lower()
            except Exception:
                continue

            try:
                name = str(node.name or "").strip()
            except Exception:
                name = ""

            showing = _node_state(node, STATE_SHOWING)
            visible = _node_state(node, STATE_VISIBLE)
            bbox = _node_bbox(node) if (showing or visible) else None

            if role in INTERACTIVE_ROLES and showing and visible and bbox is not None:
                actions = _node_actions(node)
                if not actions and role in ("text", "entry", "password text"):
                    actions = ["edit"]
                if not actions and role == "terminal":
                    actions = ["focus", "edit"]
                cx = bbox[0] + bbox[2] // 2
                cy = bbox[1] + bbox[3] // 2
                key = (app_name, role, name, cx // 8, cy // 8)
                if key not in seen and (name or role in ("text", "entry", "push button", "terminal")):
                    seen.add(key)
                    elements.append(
                        {
                            "app": app_name,
                            "role": role,
                            "name": name[:72],
                            "x": cx,
                            "y": cy,
                            "bbox": bbox,
                            "actions": actions,
                            "path": idx_path,
                        }
                    )

            if depth < MAX_DEPTH and (role in CONTAINER_ROLES or role in INTERACTIVE_ROLES):
                try:
                    child_count = min(node.childCount, 24)
                except Exception:
                    child_count = 0
                if child_count > 0:
                    # Push in reverse so visual order is preserved.
                    for ci in range(child_count - 1, -1, -1):
                        try:
                            child = node.getChildAtIndex(ci)
                            if child is not None:
                                stack.append((child, idx_path + [ci], depth + 1))
                        except Exception:
                            continue

    # Number elements 1..N and record for subsequent actions.
    for i, el in enumerate(elements, start=1):
        el["id"] = i

    cache = {"apps": apps, "elements": elements}
    _write_cache(cache)

    a11y_hint = None
    if len(elements) < 3:
        gs_val = _gsettings_a11y_enabled()
        if gs_val is False:
            a11y_hint = (
                "Only few AT-SPI2 widgets visible and org.gnome.desktop.interface toolkit-accessibility is false. "
                "Run: gsettings set org.gnome.desktop.interface toolkit-accessibility true"
            )
        elif len(elements) == 0:
            a11y_hint = (
                "No visible interactive AT-SPI2 widgets found. Ensure a GUI app is open and "
                "toolkit-accessibility is enabled (gsettings set org.gnome.desktop.interface toolkit-accessibility true)."
            )

    return {"ok": True, "apps": apps, "elements": elements, "a11y_hint": a11y_hint}


def _resolve_node(element_id: int | None, app_filter: str | None):
    _configure_atspi_timeout(300, 1000)
    try:
        import pyatspi
    except Exception:
        return None, None
    cache = _read_cache()
    target = None
    if element_id is not None:
        for el in cache.get("elements", []):
            if el.get("id") == int(element_id):
                target = el
                break
    if target is None and app_filter:
        flt = app_filter.lower()
        for el in cache.get("elements", []):
            if flt in el.get("app", "").lower():
                target = el
                break

    if target is None:
        return None, None

    desktop = pyatspi.Registry.getDesktop(0)
    try:
        node = desktop
        for idx in target.get("path", []):
            node = node.getChildAtIndex(idx)
            if node is None:
                return None, target
        try:
            role = str(node.getRoleName() or "").lower()
            if role == target.get("role"):
                return node, target
        except Exception:
            pass
    except Exception:
        pass

    # Fallback: search top-level apps by name + role + label.
    try:
        for i in range(min(desktop.childCount, 24)):
            app_node = desktop.getChildAtIndex(i)
            if app_node is None:
                continue
            if target.get("app") and app_node.name != target.get("app"):
                continue
            node = _find_in_subtree(
                app_node,
                lambda n: str(n.getRoleName() or "").lower() == target.get("role")
                and (not target.get("name") or str(n.name or "").strip() == target.get("name")),
                0,
            )
            if node is not None:
                return node, target
    except Exception:
        pass
    return None, target


def _find_in_subtree(node, pred, depth: int):
    if node is None or depth > MAX_DEPTH:
        return None
    try:
        if pred(node):
            return node
    except Exception:
        return None
    try:
        count = min(node.childCount, 48)
    except Exception:
        return None
    for i in range(count):
        try:
            c = node.getChildAtIndex(i)
            hit = _find_in_subtree(c, pred, depth + 1)
            if hit is not None:
                return hit
        except Exception:
            continue
    return None


def _fallback_click_xy(x: int, y: int) -> tuple[bool, str]:
    if shutil.which("ydotool"):
        subprocess.run(["ydotool", "mousemove", "--absolute", str(x), str(y)], timeout=5)
        subprocess.run(["ydotool", "click", "0xC0"], timeout=5)
        return True, "ydotool"
    if shutil.which("xdotool"):
        subprocess.run(["xdotool", "mousemove", str(x), str(y), "click", "1"], timeout=5)
        return True, "xdotool"
    return False, "no ydotool/xdotool installed for coordinate clicks"


def _fallback_type_text(text: str) -> tuple[bool, str]:
    if shutil.which("wtype"):
        subprocess.run(["wtype", "--", text], timeout=10)
        return True, "wtype"
    if shutil.which("ydotool"):
        subprocess.run(["ydotool", "type", "--", text], timeout=10)
        return True, "ydotool"
    if shutil.which("xdotool"):
        subprocess.run(["xdotool", "type", "--delay", "12", "--", text], timeout=10)
        return True, "xdotool"
    return False, "no wtype/ydotool/xdotool installed for synthesized typing"


def cmd_act(payload: dict) -> dict:
    action = str(payload.get("action", "")).strip().lower()
    app = payload.get("app")
    elem_id = payload.get("element_id")
    text = payload.get("text")
    cx = payload.get("x")
    cy = payload.get("y")
    press_enter = bool(payload.get("press_enter", False))

    if action == "launch":
        if not app:
            return {"ok": False, "error": "action=launch requires app name"}
        app_clean = str(app).strip().lower()
        # Search .desktop entries in user and system locations.
        dirs = [
            os.path.expanduser("~/.local/share/applications"),
            "/usr/share/applications",
            "/var/lib/flatpak/exports/share/applications",
        ]
        desktop_hit = None
        for d in dirs:
            if not os.path.isdir(d):
                continue
            for fn in sorted(os.listdir(d)):
                if not fn.endswith(".desktop"):
                    continue
                stem = fn[:-8].lower()
                if stem == app_clean:
                    desktop_hit = fn[:-8]
                    break
                try:
                    with open(os.path.join(d, fn), "r", encoding="utf-8", errors="ignore") as f:
                        body = f.read(4096)
                    for line in body.splitlines():
                        if line.startswith("Name=") and line[5:].strip().lower() == app_clean:
                            desktop_hit = fn[:-8]
                            break
                except Exception:
                    continue
                if desktop_hit:
                    break
            if desktop_hit:
                break
        if desktop_hit and shutil.which("gtk-launch"):
            subprocess.Popen(
                ["gtk-launch", desktop_hit],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                start_new_session=True,
            )
            return {"ok": True, "result": f"Launched desktop app '{desktop_hit}' via gtk-launch."}

        bin_hit = shutil.which(str(app).strip())
        if bin_hit:
            subprocess.Popen(
                [bin_hit],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                start_new_session=True,
            )
            return {"ok": True, "result": f"Launched executable '{bin_hit}'."}
        return {"ok": False, "error": f"app or .desktop launcher not found: '{app}'"}

    if action == "move":
        if shutil.which("wmctrl"):
            cmd = ["wmctrl", "-r", str(app or "")]
            if cx is not None and cy is not None:
                cmd += ["-e", f"0,{int(cx)},{int(cy)},-1,-1"]
            proc = subprocess.run(cmd, capture_output=True, text=True, timeout=8)
            if proc.returncode == 0:
                return {"ok": True, "result": f"Moved window '{app}' via wmctrl."}
        if shutil.which("xdotool"):
            proc = subprocess.run(
                ["xdotool", "search", "--name", str(app or ""), "windowmove", str(int(cx or 0)), str(int(cy or 0))],
                capture_output=True,
                text=True,
                timeout=8,
            )
            if proc.returncode == 0:
                return {"ok": True, "result": f"Moved window '{app}' via xdotool."}
        return {
            "ok": False,
            "error": "Window move requires wmctrl/xdotool (X11 session). Wayland compositors block client window positioning.",
        }

    node, meta = _resolve_node(elem_id, app)

    if action == "click":
        if node is not None:
            try:
                act = node.queryAction()
                if act.nActions > 0:
                    act.doAction(0)
                    return {"ok": True, "result": f"Clicked AT-SPI element #{elem_id} ({meta.get('role')} '{meta.get('name')}') via action '{act.getName(0)}'."}
            except Exception:
                pass
            try:
                comp = node.queryComponent()
                comp.grabFocus()
                time.sleep(0.08)
                try:
                    act = node.queryAction()
                    if act.nActions > 0:
                        act.doAction(0)
                        return {"ok": True, "result": f"Focused and activated AT-SPI element #{elem_id}."}
                except Exception:
                    pass
                ext = comp.getExtents(0)
                if ext and ext.width > 0:
                    cx = ext.x + ext.width // 2
                    cy = ext.y + ext.height // 2
            except Exception:
                pass
        if cx is not None and cy is not None:
            ok, msg = _fallback_click_xy(int(cx), int(cy))
            return {"ok": ok, "result": f"Clicked at ({cx},{cy}) via {msg}."} if ok else {"ok": False, "error": msg}
        if node is not None:
            return {"ok": False, "error": f"Element #{elem_id} has no AT-SPI action and no coordinate fallback available."}
        return {"ok": False, "error": f"Could not resolve element_id={elem_id} (call desktop(action='map') first)."}

    if action == "focus":
        if node is not None:
            try:
                node.queryComponent().grabFocus()
                return {"ok": True, "result": f"Focused element #{elem_id} ({meta.get('role')} '{meta.get('name')}')."}
            except Exception:
                pass
        if app and shutil.which("wmctrl"):
            proc = subprocess.run(["wmctrl", "-a", str(app)], capture_output=True, text=True, timeout=6)
            if proc.returncode == 0:
                return {"ok": True, "result": f"Activated window '{app}' via wmctrl."}
        if app and shutil.which("xdotool"):
            proc = subprocess.run(["xdotool", "search", "--name", str(app), "windowactivate"], capture_output=True, text=True, timeout=6)
            if proc.returncode == 0:
                return {"ok": True, "result": f"Activated window '{app}' via xdotool."}
        return {"ok": False, "error": f"Could not focus element_id={elem_id} or app='{app}'."}

    if action == "type":
        if text is None:
            return {"ok": False, "error": "action=type requires text"}
        if node is not None:
            try:
                node.queryComponent().grabFocus()
                time.sleep(0.05)
            except Exception:
                pass
            try:
                et = node.queryEditableText()
                cur_len = et.characterCount
                et.insertText(cur_len, str(text), len(str(text)))
                if press_enter:
                    try:
                        act = node.queryAction()
                        for i in range(act.nActions):
                            if act.getName(i).lower() in ("activate", "press", "click"):
                                act.doAction(i)
                                break
                    except Exception:
                        pass
                return {"ok": True, "result": f"Inserted {len(str(text))} chars into element #{elem_id} via AT-SPI EditableText."}
            except Exception:
                pass
        ok, msg = _fallback_type_text(str(text))
        if ok:
            if press_enter and shutil.which("ydotool"):
                subprocess.run(["ydotool", "key", "28:1", "28:0"], timeout=5)
            return {"ok": True, "result": f"Typed {len(str(text))} chars via {msg}."}
        return {"ok": False, "error": msg}

    return {"ok": False, "error": f"unknown desktop act action '{action}'"}


def _try_portal_screenshot(out_path: str) -> tuple[bool, str, str]:
    try:
        import gi

        gi.require_version("Gio", "2.0")
        gi.require_version("GLib", "2.0")
        from gi.repository import Gio, GLib
    except Exception as exc:
        return False, f"gi/Gio unavailable for portal screenshot: {exc}", "portal"

    got_uri = {"uri": None}

    def on_response(conn, sender, obj_path, iface, sig, params):
        if sig == "Response":
            code, results = params.unpack()
            if code == 0:
                uri = results.get("uri")
                if isinstance(uri, GLib.Variant):
                    uri = uri.unpack()
                got_uri["uri"] = uri
            loop.quit()

    try:
        loop = GLib.MainLoop()
        conn = Gio.bus_get_sync(Gio.BusType.SESSION, None)
        conn.signal_subscribe(
            "org.freedesktop.portal.Desktop",
            "org.freedesktop.portal.Request",
            "Response",
            None,
            None,
            Gio.DBusSignalFlags.NONE,
            on_response,
        )
        # Create empty GVariant dict for options.
        opts = GLib.Variant("a{sv}", {"interactive": GLib.Variant("b", False)})
        res = conn.call_sync(
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Screenshot",
            "Screenshot",
            GLib.Variant("(sa{sv})", ("", opts)),
            GLib.VariantType("(o)"),
            Gio.DBusCallFlags.NONE,
            6000,
            None,
        )
        req_path = res.unpack()[0]
        conn.signal_subscribe(
            "org.freedesktop.portal.Desktop",
            "org.freedesktop.portal.Request",
            "Response",
            req_path,
            None,
            Gio.DBusSignalFlags.NONE,
            on_response,
        )
        GLib.timeout_add_seconds(7, loop.quit)
        loop.run()
        uri = got_uri.get("uri")
        if uri and uri.startswith("file://"):
            src_path = urllib.parse.unquote(uri[7:])
            if os.path.exists(src_path):
                shutil.copyfile(src_path, out_path)
                return True, "xdg-desktop-portal", "portal"
    except Exception as exc:
        return False, f"portal screenshot failed: {exc}", "portal"
    return False, "portal screenshot timed out or denied", "portal"


def cmd_screenshot(target: str, out_path: str | None) -> dict:
    tgt = (target or "screen").strip().lower()
    out = out_path or os.path.join(tempfile.gettempdir(), f"vexo-screen-{int(time.time())}.png")
    os.makedirs(os.path.dirname(os.path.abspath(out)) or "/tmp", exist_ok=True)

    if os.path.exists(out):
        try:
            os.unlink(out)
        except OSError:
            pass

    engine = None
    errors = []

    if tgt == "screen" and shutil.which("grim"):
        proc = subprocess.run(["grim", out], capture_output=True, text=True, timeout=10)
        if proc.returncode == 0 and os.path.exists(out):
            engine = "grim"
        else:
            errors.append((proc.stderr or "grim failed").strip()[:120])

    if engine is None and shutil.which("gnome-screenshot"):
        cmd = ["gnome-screenshot", "-f", out]
        if tgt == "window":
            cmd.insert(1, "-w")
        proc = subprocess.run(cmd, capture_output=True, text=True, timeout=10)
        if proc.returncode == 0 and os.path.exists(out):
            engine = "gnome-screenshot"
        else:
            errors.append((proc.stderr or "gnome-screenshot failed").strip()[:120])

    if engine is None and shutil.which("spectacle"):
        cmd = ["spectacle", "-b", "-n", "-o", out]
        if tgt == "window":
            cmd.append("-a")
        proc = subprocess.run(cmd, capture_output=True, text=True, timeout=12)
        if proc.returncode == 0 and os.path.exists(out):
            engine = "spectacle"
        else:
            errors.append((proc.stderr or "spectacle failed").strip()[:120])

    if engine is None and shutil.which("scrot"):
        cmd = ["scrot", out]
        if tgt == "window":
            cmd.insert(1, "-u")
        proc = subprocess.run(cmd, capture_output=True, text=True, timeout=10)
        if proc.returncode == 0 and os.path.exists(out):
            engine = "scrot"
        else:
            errors.append((proc.stderr or "scrot failed").strip()[:120])

    if engine is None:
        ok, msg, eng = _try_portal_screenshot(out)
        if ok:
            engine = eng
        else:
            errors.append(msg)

    if engine is None or not os.path.exists(out):
        return {
            "ok": False,
            "error": "Screenshot failed: " + "; ".join(errors[-2:] or ["no screenshot tool available"]),
        }

    width = height = None
    try:
        from PIL import Image

        with Image.open(out) as im:
            width, height = im.size
    except Exception:
        pass

    return {
        "ok": True,
        "path": out,
        "width": width,
        "height": height,
        "engine": engine,
        "target": tgt,
    }


def main() -> None:
    if len(sys.argv) < 2:
        print(json.dumps({"ok": False, "error": "usage: desktop_bridge map|act|screenshot ..."}))
        sys.exit(2)
    cmd = sys.argv[1]
    if cmd == "map":
        app = None
        max_el = 45
        args = sys.argv[2:]
        i = 0
        while i < len(args):
            if args[i] == "--app" and i + 1 < len(args):
                app = args[i + 1]
                i += 2
            elif args[i] == "--max" and i + 1 < len(args):
                try:
                    max_el = int(args[i + 1])
                except ValueError:
                    pass
                i += 2
            else:
                i += 1
        res = cmd_map(app, max_el)
    elif cmd == "act":
        raw = sys.argv[2] if len(sys.argv) > 2 else "{}"
        try:
            payload = json.loads(raw)
        except Exception as exc:
            res = {"ok": False, "error": f"invalid json: {exc}"}
        else:
            res = cmd_act(payload)
    elif cmd == "screenshot":
        target = "screen"
        out_path = None
        args = sys.argv[2:]
        i = 0
        while i < len(args):
            if args[i] == "--target" and i + 1 < len(args):
                target = args[i + 1]
                i += 2
            elif args[i] == "--out" and i + 1 < len(args):
                out_path = args[i + 1]
                i += 2
            else:
                i += 1
        res = cmd_screenshot(target, out_path)
    else:
        res = {"ok": False, "error": f"unknown command: {cmd}"}
    sys.stdout.write(json.dumps(res, ensure_ascii=False) + "\n")
    sys.stdout.flush()
    os._exit(0)


if __name__ == "__main__":
    main()
