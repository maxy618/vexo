#!/usr/bin/env python3
"""Vexo built-in operational skill helpers (media, data, sql, containers, systemd, net, rescue, audit).

Every helper is safe, bounded, returns structured JSON-serializable dicts, and degrades
gracefully when optional binaries (ffmpeg, sqlite3, systemd-analyze, wg, etc.) are missing.
"""

from __future__ import annotations

import csv
import glob
import json
import os
import re
import shutil
import statistics
import subprocess
import sqlite3
import tempfile
from urllib.parse import urlparse


def run_capture(
    cmd: list[str], timeout: int = 20, max_stdout: int = 8000, cwd: str | None = None
) -> dict:
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout, cwd=cwd)
        return {
            "ok": proc.returncode == 0,
            "exit_code": proc.returncode,
            "stdout": proc.stdout[:max_stdout],
            "stderr": proc.stderr[:1500],
        }
    except FileNotFoundError:
        return {"ok": False, "exit_code": None, "stdout": "", "stderr": f"binary not found: {cmd[0]}"}
    except subprocess.TimeoutExpired:
        return {"ok": False, "exit_code": None, "stdout": "", "stderr": f"timed out: {' '.join(cmd)}"}


# ── @media ────────────────────────────────────────────────────────────────────

def probe_media(path: str) -> dict:
    if not os.path.exists(path):
        return {"ok": False, "error": f"file not found: {path}"}
    ffprobe = shutil.which("ffprobe")
    if ffprobe:
        res = run_capture(
            [
                ffprobe,
                "-v",
                "quiet",
                "-print_format",
                "json",
                "-show_format",
                "-show_streams",
                path,
            ]
        )
        if res["ok"]:
            try:
                data = json.loads(res["stdout"])
                fmt = data.get("format", {})
                streams = data.get("streams", [])
                summary = {
                    "duration_sec": float(fmt.get("duration", 0.0) or 0.0),
                    "size_bytes": int(fmt.get("size", os.path.getsize(path)) or 0),
                    "bit_rate": int(fmt.get("bit_rate", 0) or 0),
                    "streams": [
                        {
                            "type": s.get("codec_type"),
                            "codec": s.get("codec_name"),
                            "width": s.get("width"),
                            "height": s.get("height"),
                            "fps": s.get("r_frame_rate"),
                            "sample_rate": s.get("sample_rate"),
                        }
                        for s in streams[:8]
                    ],
                }
                return {"ok": True, "engine": "ffprobe", "summary": summary, "info": data}
            except Exception:
                pass
    return {
        "ok": True,
        "engine": "stat",
        "size_bytes": os.path.getsize(path),
        "hint": "Install ffmpeg/ffprobe for stream probing.",
    }


def trim_media(src: str, dst: str, start: str = "00:00:00", duration: str | None = None) -> dict:
    ffmpeg = shutil.which("ffmpeg")
    if not ffmpeg:
        return {"ok": False, "error": "ffmpeg not installed"}
    cmd = [ffmpeg, "-y", "-ss", str(start), "-i", src]
    if duration:
        cmd += ["-t", str(duration)]
    cmd += ["-c:v", "libx264", "-crf", "20", "-preset", "fast", "-c:a", "aac", "-b:a", "160k", dst]
    res = run_capture(cmd, timeout=120)
    return {"ok": res["ok"], "dst": dst, "exists": os.path.exists(dst), "stderr": res["stderr"]}


def transcode_video(src: str, dst: str, crf: int = 22, scale: str | None = None) -> dict:
    ffmpeg = shutil.which("ffmpeg")
    if not ffmpeg:
        return {"ok": False, "error": "ffmpeg not installed"}
    cmd = [ffmpeg, "-y", "-i", src, "-map", "0:v:0", "-map", "0:a:0?", "-c:v", "libx264", "-crf", str(crf), "-preset", "medium"]
    if scale:
        cmd += ["-vf", f"scale={scale}"]
    cmd += ["-c:a", "aac", "-b:a", "160k", "-movflags", "+faststart", dst]
    res = run_capture(cmd, timeout=180)
    return {"ok": res["ok"], "dst": dst, "exists": os.path.exists(dst), "stderr": res["stderr"]}


def extract_audio(src: str, dst: str, bitrate: str = "192k") -> dict:
    ffmpeg = shutil.which("ffmpeg")
    if not ffmpeg:
        return {"ok": False, "error": "ffmpeg not installed"}
    ext = os.path.splitext(dst)[1].lower()
    codec = ["-c:a", "libmp3lame", "-b:a", bitrate] if ext == ".mp3" else ["-c:a", "aac", "-b:a", bitrate]
    res = run_capture([ffmpeg, "-y", "-i", src, "-vn"] + codec + [dst], timeout=120)
    return {"ok": res["ok"], "dst": dst, "exists": os.path.exists(dst), "stderr": res["stderr"]}


def extract_frames(src: str, out_dir: str, fps: str = "1", max_frames: int = 40) -> dict:
    ffmpeg = shutil.which("ffmpeg")
    if not ffmpeg:
        return {"ok": False, "error": "ffmpeg not installed"}
    os.makedirs(out_dir, exist_ok=True)
    res = run_capture(
        [ffmpeg, "-y", "-i", src, "-vf", f"fps={fps}", "-frames:v", str(max_frames), os.path.join(out_dir, "frame_%03d.png")],
        timeout=120,
    )
    frames = sorted(glob.glob(os.path.join(out_dir, "frame_*.png")))
    return {"ok": res["ok"], "count": len(frames), "frames": frames[:12], "out_dir": out_dir}


def video_to_gif(src: str, dst: str, fps: int = 12, width: int = 640, start: str = "00:00:00", duration: str | None = None) -> dict:
    ffmpeg = shutil.which("ffmpeg")
    if not ffmpeg:
        return {"ok": False, "error": "ffmpeg not installed"}
    cmd = [ffmpeg, "-y", "-ss", str(start), "-i", src]
    if duration:
        cmd += ["-t", str(duration)]
    vf = f"fps={fps},scale={width}:-1:flags=lanczos,split[s0][s1];[s0]palettegen=max_colors=192[p];[s1][p]paletteuse=dither=bayer"
    cmd += ["-vf", vf, dst]
    res = run_capture(cmd, timeout=120)
    return {"ok": res["ok"], "dst": dst, "exists": os.path.exists(dst), "size_bytes": os.path.getsize(dst) if os.path.exists(dst) else 0, "stderr": res["stderr"]}


def concat_media(parts: list[str], dst: str) -> dict:
    ffmpeg = shutil.which("ffmpeg")
    if not ffmpeg:
        return {"ok": False, "error": "ffmpeg not installed"}
    lst = tempfile.NamedTemporaryFile(mode="w", suffix=".txt", delete=False)
    try:
        for p in parts:
            clean = os.path.abspath(p).replace("'", "'\\''")
            lst.write(f"file '{clean}'\n")
        lst.close()
        res = run_capture([ffmpeg, "-y", "-f", "concat", "-safe", "0", "-i", lst.name, "-c", "copy", dst], timeout=90)
        return {"ok": res["ok"], "dst": dst, "exists": os.path.exists(dst), "stderr": res["stderr"]}
    finally:
        try:
            os.unlink(lst.name)
        except OSError:
            pass


# ── @data ─────────────────────────────────────────────────────────────────────

def _detect_csv_delimiter(sample: str) -> str:
    for delim in (",", ";", "\t", "|"):
        if sample.count(delim) >= 2:
            return delim
    return ","


def _parse_float(val: str) -> float | None:
    try:
        return float(str(val).strip().replace(",", ""))
    except Exception:
        return None


def profile_csv(path: str) -> dict:
    if not os.path.exists(path):
        return {"ok": False, "error": f"file not found: {path}"}
    with open(path, "r", encoding="utf-8", errors="replace", newline="") as f:
        sample = f.read(4096)
        f.seek(0)
        delim = _detect_csv_delimiter(sample)
        reader = csv.reader(f, delimiter=delim)
        rows = [r for r in reader if any(str(c).strip() for c in r)]
    if not rows:
        return {"ok": False, "error": "empty csv"}
    headers = rows[0]
    ncols = len(headers)
    data_rows = rows[1:]
    ragged = sum(1 for r in data_rows if len(r) != ncols)
    columns = []
    for ci, name in enumerate(headers):
        vals = [r[ci] if ci < len(r) else "" for r in data_rows]
        empty = sum(1 for v in vals if not v.strip())
        nums = [nv for nv in (_parse_float(v) for v in vals) if nv is not None]
        unique = len(set(vals))
        info = {
            "name": name,
            "empty": empty,
            "empty_pct": round(100.0 * empty / max(1, len(vals)), 2),
            "unique": unique,
            "numeric_count": len(nums),
        }
        if nums and len(nums) >= max(1, len(vals) // 2):
            info["kind"] = "numeric"
            info["min"] = min(nums)
            info["max"] = max(nums)
            info["mean"] = round(statistics.fmean(nums), 4)
            info["median"] = round(statistics.median(nums), 4)
        else:
            info["kind"] = "categorical"
            counts: dict[str, int] = {}
            for v in vals:
                counts[v] = counts.get(v, 0) + 1
            info["top_values"] = sorted(counts.items(), key=lambda kv: -kv[1])[:3]
        columns.append(info)
    return {
        "ok": True,
        "delimiter": delim,
        "headers": headers,
        "row_count": len(data_rows),
        "col_count": ncols,
        "ragged_rows": ragged,
        "columns": columns,
        "sample": data_rows[:3],
    }


def aggregate_csv(path: str, group_by: str, sum_col: str) -> dict:
    if not os.path.exists(path):
        return {"ok": False, "error": f"file not found: {path}"}
    with open(path, "r", encoding="utf-8", errors="replace", newline="") as f:
        reader = csv.DictReader(f)
        groups: dict[str, dict] = {}
        for row in reader:
            g = str(row.get(group_by, "")).strip()
            v = _parse_float(row.get(sum_col, ""))
            if v is None:
                continue
            entry = groups.setdefault(g, {"sum": 0.0, "count": 0, "min": v, "max": v})
            entry["sum"] += v
            entry["count"] += 1
            entry["min"] = min(entry["min"], v)
            entry["max"] = max(entry["max"], v)
    ranked = sorted(
        [
            {"group": k, "sum": round(v["sum"], 4), "count": v["count"], "mean": round(v["sum"] / v["count"], 4), "min": v["min"], "max": v["max"]}
            for k, v in groups.items()
        ],
        key=lambda x: -x["sum"],
    )
    return {"ok": True, "group_by": group_by, "sum_col": sum_col, "groups": ranked[:25], "total_groups": len(ranked)}


def detect_anomalies_csv(path: str, numeric_col: str, z_threshold: float = 2.0) -> dict:
    if not os.path.exists(path):
        return {"ok": False, "error": f"file not found: {path}"}
    vals: list[tuple[int, float, dict]] = []
    with open(path, "r", encoding="utf-8", errors="replace", newline="") as f:
        reader = csv.DictReader(f)
        for idx, row in enumerate(reader, start=2):
            v = _parse_float(row.get(numeric_col, ""))
            if v is not None:
                vals.append((idx, v, row))
    if len(vals) < 3:
        return {"ok": False, "error": "need at least 3 numeric rows"}
    nums = [v for _, v, _ in vals]
    mean = statistics.fmean(nums)
    stdev = statistics.pstdev(nums) or 1e-9
    outliers = []
    for line_no, v, row in vals:
        z = (v - mean) / stdev
        if abs(z) >= z_threshold:
            outliers.append({"line": line_no, "value": v, "z_score": round(z, 3), "row": row})
    outliers.sort(key=lambda x: -abs(x["z_score"]))
    return {
        "ok": True,
        "column": numeric_col,
        "mean": round(mean, 4),
        "stdev": round(stdev, 4),
        "threshold": z_threshold,
        "outlier_count": len(outliers),
        "outliers": outliers[:20],
    }


def profile_sqlite(path: str) -> dict:
    if not os.path.exists(path):
        return {"ok": False, "error": f"file not found: {path}"}
    try:
        con = sqlite3.connect(f"file:{os.path.abspath(path)}?mode=ro", uri=True)
        cur = con.cursor()
        tables = [r[0] for r in cur.execute("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")]
        summary = []
        for t in tables[:30]:
            cols = [r[1] for r in cur.execute(f'PRAGMA table_info("{t}")')]
            cnt = cur.execute(f'SELECT COUNT(*) FROM "{t}"').fetchone()[0]
            summary.append({"table": t, "rows": cnt, "columns": cols})
        con.close()
        return {"ok": True, "tables": summary, "table_count": len(tables)}
    except Exception as exc:
        return {"ok": False, "error": str(exc)}


def query_sqlite(path: str, sql: str, limit: int = 100) -> dict:
    if not os.path.exists(path):
        return {"ok": False, "error": f"file not found: {path}"}
    low = sql.strip().lower()
    if not low.startswith(("select", "with", "pragma")):
        return {"ok": False, "error": "only read-only SELECT/WITH/PRAGMA queries allowed"}
    try:
        con = sqlite3.connect(f"file:{os.path.abspath(path)}?mode=ro", uri=True)
        cur = con.execute(sql)
        cols = [d[0] for d in cur.description or []]
        rows = cur.fetchmany(max(1, min(1000, int(limit))))
        con.close()
        return {"ok": True, "columns": cols, "row_count": len(rows), "rows": [list(r) for r in rows]}
    except Exception as exc:
        return {"ok": False, "error": str(exc)}


def render_bar_chart_png(labels: list[str], values: list[float], out_path: str, title: str = "") -> dict:
    try:
        from PIL import Image, ImageDraw, ImageFont

        w, h = 960, 520
        img = Image.new("RGB", (w, h), (11, 18, 32))
        draw = ImageDraw.Draw(img)
        font = ImageFont.load_default()
        max_v = max(values) if values and max(values) > 0 else 1.0
        pad_x, pad_y = 60, 60
        n = max(1, len(labels))
        bw = (w - 2 * pad_x) / n
        cols = [(56, 189, 248), (34, 211, 238), (245, 158, 11), (52, 211, 153), (248, 113, 113)]
        if title:
            draw.text((pad_x, 24), title, fill=(241, 245, 249), font=font)
        for i, (lbl, val) in enumerate(zip(labels, values)):
            bh = max(4, int((float(val) / max_v) * (h - 2 * pad_y - 40)))
            x0 = int(pad_x + i * bw + bw * 0.16)
            x1 = int(pad_x + (i + 1) * bw - bw * 0.16)
            y0 = h - pad_y - bh
            draw.rounded_rectangle([x0, y0, x1, h - pad_y], radius=8, fill=cols[i % len(cols)])
            draw.text((x0, max(28, y0 - 18)), f"{val:g}", fill=(241, 245, 249), font=font)
            draw.text((x0, h - pad_y + 10), str(lbl)[:16], fill=(148, 163, 184), font=font)
        os.makedirs(os.path.dirname(os.path.abspath(out_path)) or ".", exist_ok=True)
        img.save(out_path)
        return {"ok": True, "path": out_path}
    except Exception as exc:
        return {"ok": False, "error": f"chart render failed: {exc}"}


# ── @systemd-ops ──────────────────────────────────────────────────────────────

def check_systemd_unit(path: str) -> dict:
    if not os.path.exists(path):
        return {"ok": False, "error": f"file not found: {path}"}
    res = run_capture(["systemd-analyze", "verify", path], timeout=15)
    verify_txt = (res["stdout"] + "\n" + res["stderr"]).strip()
    warnings = [
        ln.strip()
        for ln in verify_txt.splitlines()
        if any(
            k in ln
            for k in (
                "Unknown key",
                "Unknown lvalue",
                "Failed to parse",
                "is not known",
                "bad unit file",
                "ignoring",
            )
        )
    ]
    out = {
        "ok": True,
        "verify_ok": res["ok"] and len(warnings) == 0,
        "verify_warnings": warnings[:15],
        "output": verify_txt[:2000],
    }
    if path.endswith(".service"):
        sec = run_capture(
            ["systemd-analyze", "security", "--offline=true", "--no-pager", path],
            timeout=15,
            max_stdout=65536,
        )
        sec_text = (sec["stdout"] + "\n" + sec["stderr"]).strip()
        exposure = None
        exposure_line = ""
        failed_checks: list[tuple[float, str]] = []
        for line in sec_text.splitlines():
            if "Overall exposure level" in line:
                exposure_line = line.strip()
                m = re.search(r"Overall exposure level.*?:\s*([0-9]+(?:\.[0-9]+)?)", line)
                if m:
                    exposure = float(m.group(1))
                else:
                    tail = line.split(":", 1)[-1].strip()
                    for tok in tail.split():
                        try:
                            exposure = float(tok)
                            break
                        except ValueError:
                            continue
            elif line.lstrip().startswith("✗"):
                parts = line.strip().rsplit(None, 1)
                weight = 0.0
                if len(parts) == 2:
                    try:
                        weight = float(parts[1])
                    except ValueError:
                        weight = 0.0
                failed_checks.append((weight, line.strip()[:180]))
        failed_checks.sort(key=lambda item: -item[0])
        top_failed = [txt for _, txt in failed_checks[:15]]
        out["security_ok"] = sec["ok"]
        out["exposure"] = exposure
        out["exposure_line"] = exposure_line
        out["failed_checks"] = top_failed
        summary_lines = ([exposure_line] if exposure_line else []) + top_failed
        out["security_output"] = "\n".join(summary_lines)[:1600]
    return out


def check_calendar(expr: str, iterations: int = 6) -> dict:
    res = run_capture(
        ["systemd-analyze", "calendar", "--iterations", str(iterations), expr],
        timeout=10,
    )
    lines = [ln.strip() for ln in (res["stdout"] + "\n" + res["stderr"]).splitlines() if ln.strip()]
    return {"ok": res["ok"], "expr": expr, "next_runs": lines[:12], "raw": res["stderr"][:800]}


def list_failed_units() -> dict:
    res = run_capture(["systemctl", "--failed", "--no-pager", "--plain"], timeout=10)
    lines = [ln.strip() for ln in res["stdout"].splitlines() if ln.strip()][1:]
    return {"ok": res["ok"], "count": len(lines), "units": lines[:30]}


def unit_status_and_logs(unit: str, lines: int = 40) -> dict:
    st = run_capture(["systemctl", "status", "--no-pager", "--plain", unit], timeout=10)
    logs = run_capture(["journalctl", "-u", unit, "-n", str(lines), "--no-pager", "-o", "short-iso"], timeout=12)
    return {
        "ok": True,
        "unit": unit,
        "status": (st["stdout"] + "\n" + st["stderr"]).strip()[:2500],
        "logs": logs["stdout"][-4000:],
    }


def generate_hardened_service(
    name: str,
    exec_start: str,
    description: str = "",
    user: str = "dynamic",
    writable_paths: list[str] | None = None,
    out_path: str | None = None,
    service_type: str = "simple",
    allow_network: bool = True,
) -> dict:
    clean_name = name.removesuffix(".service")
    desc = description or f"{clean_name} service (hardened by Vexo)"
    lines = [
        "[Unit]",
        f"Description={desc}",
        "After=network-online.target",
        "Wants=network-online.target",
        "",
        "[Service]",
        f"Type={service_type}",
        f"ExecStart={exec_start}",
    ]
    if service_type != "oneshot":
        lines.extend(["Restart=on-failure", "RestartSec=5"])
    lines.extend(
        [
            "DynamicUser=yes",
            f"StateDirectory={clean_name}",
            "UMask=0077",
            "PrivateTmp=yes",
            "PrivateDevices=yes",
            "PrivateUsers=yes",
            "NoNewPrivileges=yes",
            "RemoveIPC=yes",
            "ProtectSystem=strict",
            "ProtectHome=yes",
            "ProtectKernelTunables=yes",
            "ProtectKernelModules=yes",
            "ProtectControlGroups=yes",
            "ProtectClock=yes",
            "ProtectKernelLogs=yes",
            "ProtectHostname=yes",
            "ProtectProc=invisible",
            "ProcSubset=pid",
            "RestrictSUIDSGID=yes",
            "RestrictRealtime=yes",
            "RestrictNamespaces=yes",
            "LockPersonality=yes",
            "MemoryDenyWriteExecute=yes",
            "CapabilityBoundingSet=",
            "AmbientCapabilities=",
            "RestrictAddressFamilies="
            + ("AF_INET AF_INET6 AF_UNIX" if allow_network else "none"),
            "SystemCallArchitectures=native",
            "SystemCallFilter=@system-service",
            "SystemCallFilter=~@privileged",
            "SystemCallFilter=~@resources",
            "SystemCallErrorNumber=EPERM",
        ]
    )
    if writable_paths:
        lines.append("ReadWritePaths=" + " ".join(writable_paths))
    lines.extend(["", "[Install]", "WantedBy=multi-user.target", ""])
    text = "\n".join(lines)
    if out_path:
        os.makedirs(os.path.dirname(os.path.abspath(out_path)) or ".", exist_ok=True)
        with open(out_path, "w", encoding="utf-8") as f:
            f.write(text)
    return {"ok": True, "unit": f"{clean_name}.service", "out_path": out_path, "content": text}


def boot_blame(lines: int = 12) -> dict:
    res = run_capture(["systemd-analyze", "blame", "--no-pager"], timeout=10)
    out_lines = [ln.strip() for ln in res["stdout"].splitlines() if ln.strip()][:lines]
    return {"ok": res["ok"], "top_services": out_lines}


# ── @net-debug ────────────────────────────────────────────────────────────────

def audit_listening_ports() -> dict:
    res = run_capture(["ss", "-tulpn"], timeout=10)
    lines = [ln for ln in res["stdout"].splitlines() if ln.strip()]
    public = [ln for ln in lines[1:] if "0.0.0.0:" in ln or "[::]:" in ln or "*:" in ln]
    return {
        "ok": res["ok"],
        "count": max(0, len(lines) - 1),
        "exposed_public": public[:25],
        "lines": lines[:40],
    }


def network_snapshot() -> dict:
    resolv = run_capture(["resolvectl", "status"], timeout=8)["stdout"]
    if not resolv and os.path.exists("/etc/resolv.conf"):
        try:
            with open("/etc/resolv.conf", encoding="utf-8", errors="replace") as f:
                resolv = f.read()
        except OSError:
            resolv = ""
    return {
        "ok": True,
        "addr": run_capture(["ip", "-br", "addr"], timeout=8)["stdout"],
        "route": run_capture(["ip", "route"], timeout=8)["stdout"],
        "resolv": resolv,
    }


def dns_probe(host: str) -> dict:
    res = run_capture(["getent", "ahosts", host], timeout=8)
    lines = [ln.strip() for ln in res["stdout"].splitlines() if ln.strip()]
    return {"ok": res["ok"], "host": host, "count": len(lines), "records": lines[:12], "stderr": res["stderr"][:400]}


def http_probe(url: str, timeout: int = 6) -> dict:
    parsed = urlparse(url)
    if parsed.scheme not in ("http", "https"):
        return {"ok": False, "error": "only http/https URLs supported"}
    res = run_capture(["curl", "-sS", "-I", "--max-time", str(timeout), url], timeout=timeout + 3)
    headers = [ln.strip() for ln in res["stdout"].splitlines() if ln.strip()]
    return {"ok": res["ok"], "url": url, "status_lines": headers[:15], "stderr": res["stderr"][:400]}


def tls_cert_info(host: str, port: int = 443) -> dict:
    res = run_capture(
        ["openssl", "s_client", "-servername", host, "-connect", f"{host}:{port}", "-brief"],
        timeout=8,
    )
    return {"ok": res["ok"], "host": host, "port": port, "summary": (res["stdout"] + "\n" + res["stderr"]).strip()[:1200]}


def firewall_snapshot() -> dict:
    fw = run_capture(["nft", "list", "ruleset"], timeout=10)
    if fw["ok"]:
        return {"ok": True, "engine": "nftables", "ruleset": fw["stdout"][:4000]}
    ipt = run_capture(["iptables", "-S"], timeout=10)
    return {"ok": ipt["ok"], "engine": "iptables", "ruleset": ipt["stdout"][:4000], "stderr": fw["stderr"][:300]}


def wireguard_audit() -> dict:
    wg = shutil.which("wg")
    if not wg:
        return {"ok": False, "error": "wg not installed"}
    show = run_capture(["wg", "show", "all"], timeout=8)
    return {"ok": show["ok"], "output": show["stdout"][:4000], "stderr": show["stderr"][:400]}


# ── @linux-rescue ─────────────────────────────────────────────────────────────

def rescue_triage() -> dict:
    return {
        "ok": True,
        "kernel": run_capture(["uname", "-a"], timeout=5)["stdout"].strip(),
        "failed_systemd": list_failed_units(),
        "recent_errors": run_capture(["journalctl", "-p", "err", "-b", "-n", "25", "--no-pager"], timeout=10)["stdout"][-3500:],
        "disk": run_capture(["df", "-hT"], timeout=8)["stdout"][:1800],
        "memory": run_capture(["free", "-h"], timeout=5)["stdout"][:600],
    }


def audio_diag() -> dict:
    pipe = run_capture(["wpctl", "status"], timeout=6)
    pactl = run_capture(["pactl", "info"], timeout=6)
    alsa = run_capture(["aplay", "-l"], timeout=5)
    return {
        "ok": True,
        "wpctl": (pipe["stdout"] or pipe["stderr"])[:2000],
        "pactl": (pactl["stdout"] or pactl["stderr"])[:1200],
        "alsa": (alsa["stdout"] or alsa["stderr"])[:1200],
    }


def storage_health() -> dict:
    return {
        "ok": True,
        "df": run_capture(["df", "-hT"], timeout=8)["stdout"][:2400],
        "lsblk": run_capture(["lsblk", "-f"], timeout=8)["stdout"][:2400],
        "btrfs": run_capture(["btrfs", "filesystem", "df"], timeout=8)["stdout"][:1200],
    }


def selinux_recent() -> dict:
    en = run_capture(["getenforce"], timeout=5)
    audit = run_capture(["ausearch", "-m", "avc", "-ts", "recent"], timeout=8)
    jctl = run_capture(["journalctl", "-k", "-g", "avc|selinux|denied", "-n", "30", "--no-pager"], timeout=8)
    return {
        "ok": True,
        "enforce": (en["stdout"] or en["stderr"]).strip(),
        "ausearch": (audit["stdout"] or audit["stderr"])[:2500],
        "journal": jctl["stdout"][-2500:],
    }


def wayland_session_diag() -> dict:
    env = {k: os.environ.get(k) for k in ("XDG_SESSION_TYPE", "WAYLAND_DISPLAY", "DISPLAY", "XDG_CURRENT_DESKTOP", "DESKTOP_SESSION")}
    return {"ok": True, "session_env": env}


def recent_package_changes(hours: int = 72) -> dict:
    res = run_capture(["dnf", "history", "list", "--reverse"], timeout=10)
    tail = res["stdout"][-2500:] if res["ok"] else ""
    if not tail:
        tail = run_capture(["apt", "list", "--upgradable"], timeout=10)["stdout"][:2000]
    return {"ok": True, "hours": hours, "history_tail": tail}


# ── @sec-audit ────────────────────────────────────────────────────────────────

def audit_sshd() -> dict:
    cfg = "/etc/ssh/sshd_config"
    exists = os.path.exists(cfg)
    if not exists:
        return {"ok": True, "config_exists": False, "readable": False, "findings": []}
    try:
        with open(cfg, encoding="utf-8", errors="replace") as f:
            text = f.read()
    except OSError as exc:
        return {
            "ok": True,
            "config_exists": True,
            "readable": False,
            "note": str(exc),
            "findings": [],
        }
    checks = {
        "PermitRootLogin no": "PermitRootLogin" in text and "no" in text.lower(),
        "PasswordAuthentication no": "PasswordAuthentication no" in text,
        "PubkeyAuthentication yes": "PubkeyAuthentication yes" in text,
        "X11Forwarding no": "X11Forwarding no" in text,
    }
    findings = [{"check": k, "passed": v} for k, v in checks.items()]
    return {"ok": True, "config_exists": True, "readable": True, "findings": findings}


def audit_sysctl(keys: list[str] | None = None) -> dict:
    inspect = keys or [
        "kernel.kptr_restrict",
        "kernel.dmesg_restrict",
        "net.ipv4.conf.all.rp_filter",
        "net.ipv4.conf.all.accept_redirects",
        "net.ipv4.tcp_syncookies",
    ]
    out = {}
    for k in inspect:
        res = run_capture(["sysctl", "-n", k], timeout=4)
        out[k] = (res["stdout"] or res["stderr"]).strip()
    return {"ok": True, "sysctl": out}


def audit_suid(search_root: str = "/usr") -> dict:
    res = run_capture(["find", search_root, "-xdev", "-perm", "-4000", "-type", "f"], timeout=12)
    lines = [ln.strip() for ln in res["stdout"].splitlines() if ln.strip()]
    return {"ok": res["ok"], "root": search_root, "count": len(lines), "binaries": lines[:60]}


def audit_permissions(paths: list[str]) -> dict:
    rows = []
    for p in paths:
        if os.path.exists(p):
            st = os.stat(p)
            rows.append({"path": p, "mode": oct(st.st_mode & 0o777), "uid": st.st_uid, "gid": st.st_gid})
        else:
            rows.append({"path": p, "exists": False})
    return {"ok": True, "checks": rows}


def full_security_report() -> dict:
    return {
        "ok": True,
        "ports": audit_listening_ports(),
        "sshd": audit_sshd(),
        "sysctl": audit_sysctl(),
        "suid_usr": audit_suid("/usr"),
        "firewall": firewall_snapshot(),
    }


# ── @sql ──────────────────────────────────────────────────────────────────────

_SQL_READ_PREFIXES = (
    "select",
    "with",
    "explain",
    "show",
    "describe",
    "desc",
    "table",
    "values",
    "pragma",
)


def _sql_readonly_check(sql: str) -> tuple[bool, str]:
    text = (sql or "").strip()
    if not text:
        return False, "empty SQL"
    body = text[:-1] if text.endswith(";") else text
    if ";" in body:
        return False, "multiple SQL statements are not allowed"
    low = body.lstrip("(").lower()
    if not low.startswith(_SQL_READ_PREFIXES):
        return False, "only read-only SELECT/WITH/EXPLAIN/SHOW/DESCRIBE/PRAGMA queries are allowed"
    return True, ""


def sql_engines() -> dict:
    return {
        "ok": True,
        "postgres": shutil.which("psql") or shutil.which("pg_isready"),
        "mysql": shutil.which("mysql") or shutil.which("mariadb"),
        "sqlite_cli": shutil.which("sqlite3"),
        "sqlite_python": True,
    }


def postgres_query(sql: str, limit: int = 100) -> dict:
    ok, err = _sql_readonly_check(sql)
    if not ok:
        return {"ok": False, "error": err}
    psql = shutil.which("psql")
    if not psql:
        return {"ok": False, "error": "psql not installed or not on PATH"}
    wrapped = (
        "SET statement_timeout='5s'; SET default_transaction_read_only=on; "
        + sql.strip().rstrip(";")
        + ";"
    )
    res = run_capture(
        [psql, "-X", "-q", "-v", "ON_ERROR_STOP=1", "--csv", "-c", wrapped],
        timeout=15,
    )
    if not res["ok"]:
        return {"ok": False, "error": (res["stderr"] or res["stdout"]).strip()[:1200]}
    import csv
    import io

    parsed = list(csv.reader(io.StringIO(res["stdout"])))
    if not parsed:
        return {"ok": True, "columns": [], "rows": [], "row_count": 0, "truncated": False}
    columns = parsed[0]
    data = parsed[1:]
    lim = max(1, min(1000, int(limit)))
    return {
        "ok": True,
        "columns": columns,
        "rows": data[:lim],
        "row_count": min(len(data), lim),
        "truncated": len(data) > lim,
    }


def postgres_schema(limit: int = 200) -> dict:
    return postgres_query(
        "SELECT table_schema, table_name, table_type FROM information_schema.tables "
        "WHERE table_schema NOT IN ('pg_catalog','information_schema') "
        "ORDER BY table_schema, table_name",
        limit=limit,
    )


def mysql_query(sql: str, limit: int = 100) -> dict:
    ok, err = _sql_readonly_check(sql)
    if not ok:
        return {"ok": False, "error": err}
    mysql = shutil.which("mysql") or shutil.which("mariadb")
    if not mysql:
        return {"ok": False, "error": "mysql client not installed or not on PATH"}
    res = run_capture(
        [mysql, "--batch", "--raw", "--connect-timeout=5", "-e", sql.strip().rstrip(";")],
        timeout=15,
    )
    if not res["ok"]:
        return {"ok": False, "error": (res["stderr"] or res["stdout"]).strip()[:1200]}
    lines = res["stdout"].splitlines()
    if not lines:
        return {"ok": True, "columns": [], "rows": [], "row_count": 0, "truncated": False}
    columns = lines[0].split("\t")
    rows = [ln.split("\t") for ln in lines[1:]]
    lim = max(1, min(1000, int(limit)))
    return {
        "ok": True,
        "columns": columns,
        "rows": rows[:lim],
        "row_count": min(len(rows), lim),
        "truncated": len(rows) > lim,
    }


def mysql_schema(limit: int = 200) -> dict:
    return mysql_query(
        "SELECT table_schema, table_name, table_type FROM information_schema.tables "
        "WHERE table_schema NOT IN ('mysql','information_schema','performance_schema','sys') "
        "ORDER BY table_schema, table_name",
        limit=limit,
    )


def sqlite_integrity_check(path: str) -> dict:
    if not os.path.exists(path):
        return {"ok": False, "error": f"file not found: {path}"}
    try:
        con = sqlite3.connect(f"file:{os.path.abspath(path)}?mode=ro", uri=True)
        cur = con.cursor()
        integrity = [r[0] for r in cur.execute("PRAGMA integrity_check").fetchall()]
        fk = [list(r) for r in cur.execute("PRAGMA foreign_key_check").fetchall()]
        con.close()
        return {"ok": True, "integrity": integrity[:20], "foreign_key_violations": fk[:50], "fk_count": len(fk)}
    except Exception as exc:
        return {"ok": False, "error": str(exc)}


def sqlite_query_plan(path: str, sql: str) -> dict:
    if not os.path.exists(path):
        return {"ok": False, "error": f"file not found: {path}"}
    text = (sql or "").strip()
    if not text.lower().startswith(("select", "with")):
        return {"ok": False, "error": "EXPLAIN helper accepts SELECT/WITH only"}
    try:
        con = sqlite3.connect(f"file:{os.path.abspath(path)}?mode=ro", uri=True)
        cur = con.execute("EXPLAIN QUERY PLAN " + text)
        cols = [d[0] for d in cur.description or []]
        rows = [list(r) for r in cur.fetchmany(200)]
        con.close()
        return {"ok": True, "columns": cols, "rows": rows}
    except Exception as exc:
        return {"ok": False, "error": str(exc)}


# ── @containers ───────────────────────────────────────────────────────────────

def _container_cli() -> tuple[str | None, str | None]:
    for name in ("docker", "podman"):
        path = shutil.which(name)
        if path:
            return path, name
    return None, None


def _parse_json_lines(text: str) -> list[dict]:
    out = []
    for line in text.splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            value = json.loads(line)
            if isinstance(value, dict):
                out.append(value)
        except Exception:
            continue
    return out


def containers_overview(limit: int = 40) -> dict:
    cli, runtime = _container_cli()
    if not cli:
        return {"ok": False, "error": "docker/podman not installed or not on PATH"}
    res = run_capture([cli, "ps", "-a", "--format", "json"], timeout=15)
    if not res["ok"]:
        return {"ok": False, "error": (res["stderr"] or res["stdout"]).strip()[:1200]}
    rows = _parse_json_lines(res["stdout"])
    if rows:
        keep = []
        for row in rows[: max(1, min(500, int(limit)))]:
            keep.append(
                {
                    "name": row.get("Names") or row.get("Name"),
                    "image": row.get("Image"),
                    "state": row.get("State"),
                    "status": row.get("Status"),
                    "ports": row.get("Ports"),
                }
            )
        return {"ok": True, "runtime": runtime, "containers": keep, "count": len(rows)}
    fallback = run_capture([cli, "ps", "-a", "--no-trunc"], timeout=15)
    return {"ok": fallback["ok"], "runtime": runtime, "raw": fallback["stdout"][:6000], "error": fallback["stderr"][:800]}


def container_inspect_summary(name: str) -> dict:
    cli, runtime = _container_cli()
    if not cli:
        return {"ok": False, "error": "docker/podman not installed or not on PATH"}
    if not name.strip():
        return {"ok": False, "error": "container name is empty"}
    res = run_capture([cli, "inspect", name], timeout=15)
    if not res["ok"]:
        return {"ok": False, "error": (res["stderr"] or res["stdout"]).strip()[:1200]}
    try:
        data = json.loads(res["stdout"])
        item = data[0] if isinstance(data, list) and data else data
        state = item.get("State") or {}
        health = state.get("Health") or {}
        mounts = [
            {
                "source": m.get("Source"),
                "destination": m.get("Destination"),
                "rw": m.get("RW"),
            }
            for m in (item.get("Mounts") or [])[:12]
        ]
        return {
            "ok": True,
            "runtime": runtime,
            "name": (item.get("Name") or name).lstrip("/"),
            "image": (item.get("Config") or {}).get("Image"),
            "status": state.get("Status"),
            "health": health.get("Status"),
            "restart_count": item.get("RestartCount"),
            "ports": item.get("NetworkSettings", {}).get("Ports"),
            "mounts": mounts,
        }
    except Exception as exc:
        return {"ok": False, "error": f"inspect parse failed: {exc}"}


def container_logs(name: str, tail: int = 120, timestamps: bool = False) -> dict:
    cli, runtime = _container_cli()
    if not cli:
        return {"ok": False, "error": "docker/podman not installed or not on PATH"}
    if not name.strip():
        return {"ok": False, "error": "container name is empty"}
    cmd = [cli, "logs", "--tail", str(max(1, min(2000, int(tail))))]
    if timestamps:
        cmd.append("--timestamps")
    cmd.append(name)
    res = run_capture(cmd, timeout=15, max_stdout=12000)
    return {
        "ok": res["ok"],
        "runtime": runtime,
        "name": name,
        "stdout": res["stdout"][:10000],
        "stderr": res["stderr"][:2000],
    }


def compose_status(project_dir: str = ".") -> dict:
    cli, runtime = _container_cli()
    if not cli:
        return {"ok": False, "error": "docker/podman not installed or not on PATH"}
    if not os.path.isdir(project_dir):
        return {"ok": False, "error": f"directory not found: {project_dir}"}
    res = run_capture([cli, "compose", "ps", "--format", "json"], timeout=15, cwd=project_dir)
    if not res["ok"]:
        return {"ok": False, "error": (res["stderr"] or res["stdout"]).strip()[:1200]}
    rows = _parse_json_lines(res["stdout"])
    services = [
        {
            "service": row.get("Service"),
            "name": row.get("Name"),
            "state": row.get("State"),
            "health": row.get("Health"),
            "ports": row.get("Ports"),
        }
        for row in rows[:80]
    ]
    return {"ok": True, "runtime": runtime, "services": services, "count": len(rows)}


def compose_validate(project_dir: str = ".") -> dict:
    cli, runtime = _container_cli()
    if not cli:
        return {"ok": False, "error": "docker/podman not installed or not on PATH"}
    if not os.path.isdir(project_dir):
        return {"ok": False, "error": f"directory not found: {project_dir}"}
    res = run_capture([cli, "compose", "config", "--quiet"], timeout=15, cwd=project_dir)
    return {
        "ok": res["ok"],
        "runtime": runtime,
        "error": (res["stderr"] or res["stdout"]).strip()[:1200] if not res["ok"] else "",
    }


if __name__ == "__main__":
    print(
        json.dumps(
            {
                "ok": True,
                "helpers": [
                    "probe_media",
                    "trim_media",
                    "transcode_video",
                    "extract_audio",
                    "extract_frames",
                    "video_to_gif",
                    "concat_media",
                    "profile_csv",
                    "aggregate_csv",
                    "detect_anomalies_csv",
                    "profile_sqlite",
                    "query_sqlite",
                    "render_bar_chart_png",
                    "check_systemd_unit",
                    "check_calendar",
                    "list_failed_units",
                    "unit_status_and_logs",
                    "generate_hardened_service",
                    "boot_blame",
                    "audit_listening_ports",
                    "network_snapshot",
                    "dns_probe",
                    "http_probe",
                    "tls_cert_info",
                    "firewall_snapshot",
                    "wireguard_audit",
                    "rescue_triage",
                    "audio_diag",
                    "storage_health",
                    "selinux_recent",
                    "wayland_session_diag",
                    "recent_package_changes",
                    "audit_sshd",
                    "audit_sysctl",
                    "audit_suid",
                    "audit_permissions",
                    "full_security_report",
                    "sql_engines",
                    "postgres_query",
                    "postgres_schema",
                    "mysql_query",
                    "mysql_schema",
                    "sqlite_integrity_check",
                    "sqlite_query_plan",
                    "containers_overview",
                    "container_inspect_summary",
                    "container_logs",
                    "compose_status",
                    "compose_validate",
                ],
            },
            indent=2,
        )
    )
