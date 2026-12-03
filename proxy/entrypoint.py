#!/usr/bin/env python3
"""从 Clash.Meta 订阅动态解析全部可用节点及其 gost-relay 链式前置，支持通过内网 HTTP 控制接口热切换出口节点。"""
from datetime import datetime, timezone
import http.server
import json
import os
import re
import signal
import socketserver
import subprocess
import sys
import threading
import urllib.request


def parse_inline_map(line: str) -> dict:
    m = re.search(r"\{(.+)\}", line)
    if not m:
        return {}
    body = m.group(1)
    parts = []
    cur = []
    quote = None
    depth = 0
    for ch in body:
        if quote:
            cur.append(ch)
            if ch == quote:
                quote = None
        elif ch in ("'", '"'):
            quote = ch
            cur.append(ch)
        elif ch in ("[", "{"):
            depth += 1
            cur.append(ch)
        elif ch in ("]", "}"):
            depth = max(0, depth - 1)
            cur.append(ch)
        elif ch == "," and depth == 0:
            parts.append("".join(cur).strip())
            cur = []
        else:
            cur.append(ch)
    if cur:
        parts.append("".join(cur).strip())

    out = {}
    for p in parts:
        if ":" not in p:
            continue
        k, v = p.split(":", 1)
        k = k.strip().strip("'\"")
        v = v.strip()
        if len(v) >= 2 and v[0] == v[-1] and v[0] in ("'", '"'):
            v = v[1:-1]
        out[k] = v
    return out


def fetch_subscription(url: str) -> str:
    req = urllib.request.Request(url, headers={"User-Agent": "clash.meta"})
    with urllib.request.urlopen(req, timeout=20) as resp:
        return resp.read().decode("utf-8", errors="replace")


def parse_subscription(yaml_text: str, jp_filter: str) -> dict:
    proxies = {}
    proxy_order = []
    group_first = {}

    section = None
    for raw_line in yaml_text.splitlines():
        stripped = raw_line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        if not raw_line.startswith(" ") and stripped.endswith(":"):
            section = stripped[:-1]
            continue
        if not stripped.startswith("-"):
            continue
        item = parse_inline_map(stripped)
        name = item.get("name")
        if not name:
            continue
        if section == "proxies":
            proxies[name] = item
            proxy_order.append(name)
        elif section == "proxy-groups":
            pm = re.search(r"proxies:\s*\[([^\]]+)\]", stripped)
            if pm:
                members = [x.strip().strip("'\"") for x in pm.group(1).split(",") if x.strip()]
                if members:
                    group_first[name] = members[0]

    pattern = re.compile(jp_filter, re.IGNORECASE)
    exit_candidates = []
    for n in proxy_order:
        p = proxies[n]
        if p.get("type") not in ("ss", "http", "socks5"):
            continue
        exit_candidates.append(
            {
                "name": n,
                "type": p["type"],
                "is_jp": bool(pattern.search(n)),
                "dialer": p.get("dialer-proxy", ""),
                "raw": p,
            }
        )

    if not exit_candidates:
        raise RuntimeError("订阅中未找到任何可用的 ss/http/socks5 出口节点")

    return {
        "proxies": proxies,
        "group_first": group_first,
        "candidates": exit_candidates,
    }


def _resolve_relay(node_raw: dict, proxies: dict, group_first: dict):
    dialer_name = node_raw.get("dialer-proxy", "")
    if dialer_name in group_first:
        dialer_name = group_first[dialer_name]
    relay = proxies.get(dialer_name) if dialer_name else None
    if relay and relay.get("type") == "gost-relay":
        return relay
    return None


def _build_exit_gost_node(idx: int, node: dict) -> dict:
    ntype = node["type"]
    if ntype == "ss":
        connector = {
            "type": "ss",
            "auth": {
                "username": node.get("cipher", "aes-128-gcm"),
                "password": node.get("password", ""),
            },
        }
    else:
        connector = {"type": ntype}
        if node.get("username"):
            connector["auth"] = {
                "username": node["username"],
                "password": node.get("password", ""),
            }
    return {
        "name": f"exit-{idx:02d}",
        "addr": f"{node['server']}:{node['port']}",
        "connector": connector,
        "dialer": {"type": "tcp"},
    }


def build_gost_config_from_parsed(parsed: dict, selected: str, listen_port: int):
    candidates = parsed["candidates"]
    proxies = parsed["proxies"]
    group_first = parsed["group_first"]

    chosen = []
    effective_selected = selected or "auto_jp"
    if effective_selected == "auto_jp":
        chosen = [c for c in candidates if c["is_jp"]]
        if not chosen:
            chosen = candidates[:1]
    else:
        chosen = [c for c in candidates if c["name"] == effective_selected]
        if not chosen:
            effective_selected = "auto_jp"
            chosen = [c for c in candidates if c["is_jp"]] or candidates[:1]

    relay_proxy = _resolve_relay(chosen[0]["raw"], proxies, group_first)
    hops = []
    if relay_proxy:
        tls_on = str(relay_proxy.get("tls", "false")).lower() == "true"
        mux_on = str(relay_proxy.get("mux", "false")).lower() == "true"
        dialer_type = "mtls" if (tls_on and mux_on) else ("tls" if tls_on else "tcp")
        connector = {"type": "relay"}
        if relay_proxy.get("username"):
            connector["auth"] = {
                "username": relay_proxy["username"],
                "password": relay_proxy.get("password", ""),
            }
        hops.append(
            {
                "name": "relay-hop",
                "nodes": [
                    {
                        "name": "relay",
                        "addr": f"{relay_proxy['server']}:{relay_proxy['port']}",
                        "connector": connector,
                        "dialer": {"type": dialer_type},
                    }
                ],
            }
        )

    exit_nodes = [_build_exit_gost_node(idx, c["raw"]) for idx, c in enumerate(chosen, 1)]
    hops.append(
        {
            "name": "exit-hop",
            "selector": {"strategy": "fifo", "maxFails": 2, "failTimeout": "60s"},
            "nodes": exit_nodes,
        }
    )

    cfg = {
        "log": {"level": "warn"},
        "services": [
            {
                "name": "stream-proxy",
                "addr": f":{listen_port}",
                "handler": {"type": "auto", "chain": "stream-chain"},
                "listener": {"type": "tcp"},
            }
        ],
        "chains": [{"name": "stream-chain", "hops": hops}],
    }
    return cfg, effective_selected, [c["name"] for c in chosen]


def build_gost_config(yaml_text: str, jp_filter: str, listen_port: int, selected: str = "auto_jp") -> dict:
    parsed = parse_subscription(yaml_text, jp_filter)
    cfg, _, _ = build_gost_config_from_parsed(parsed, selected, listen_port)
    return cfg


class ProxyManager:
    def __init__(self, sub_url: str, jp_filter: str, listen_port: int, state_file: str):
        self.sub_url = sub_url
        self.jp_filter = jp_filter
        self.listen_port = listen_port
        self.state_file = state_file
        self.lock = threading.Lock()
        self.proc = None
        self.parsed = None
        self.selected = self._load_saved_selection()
        self.active_nodes = []
        self.updated_at = None

    def _load_saved_selection(self) -> str:
        try:
            if self.state_file and os.path.exists(self.state_file):
                with open(self.state_file, "r", encoding="utf-8") as f:
                    data = json.load(f)
                val = str(data.get("selected") or "").strip()
                if val:
                    return val
        except Exception:
            pass
        return "auto_jp"

    def _save_selection(self, selected: str):
        if not self.state_file:
            return
        try:
            parent = os.path.dirname(self.state_file)
            if parent:
                os.makedirs(parent, exist_ok=True)
            tmp = f"{self.state_file}.tmp"
            with open(tmp, "w", encoding="utf-8") as f:
                json.dump({"selected": selected}, f, ensure_ascii=False)
            os.replace(tmp, self.state_file)
        except Exception as e:
            print(f"[proxy] warn: failed to persist proxy state: {e}", flush=True)

    def _stop_gost_locked(self):
        if self.proc and self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=3)
        self.proc = None

    def _apply_locked(self):
        cfg, eff_selected, active_names = build_gost_config_from_parsed(
            self.parsed, self.selected, self.listen_port
        )
        self.selected = eff_selected
        self.active_nodes = active_names
        self._save_selection(eff_selected)

        cfg_path = "/tmp/gost.json"
        with open(cfg_path, "w", encoding="utf-8") as f:
            json.dump(cfg, f)
        os.chmod(cfg_path, 0o600)

        self._stop_gost_locked()
        hop_summary = [f"{h['name']}({len(h['nodes'])})" for h in cfg["chains"][0]["hops"]]
        print(
            f"[proxy] starting gost on :{self.listen_port}, selected={eff_selected}, active={active_names}, chain={' -> '.join(hop_summary)}",
            flush=True,
        )
        self.proc = subprocess.Popen(["/usr/local/bin/gost", "-C", cfg_path])

    def refresh(self):
        yaml_text = fetch_subscription(self.sub_url)
        parsed = parse_subscription(yaml_text, self.jp_filter)
        with self.lock:
            self.parsed = parsed
            self.updated_at = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
            self._apply_locked()
            return self._status_locked()

    def select(self, node_name: str):
        target = str(node_name or "").strip() or "auto_jp"
        with self.lock:
            if not self.parsed:
                raise RuntimeError("subscription not loaded")
            if target != "auto_jp":
                valid = any(c["name"] == target for c in self.parsed["candidates"])
                if not valid:
                    raise ValueError(f"unknown proxy node: {target}")
            self.selected = target
            self._apply_locked()
            return self._status_locked()

    def status(self):
        with self.lock:
            return self._status_locked()

    def _status_locked(self):
        cands = (self.parsed or {}).get("candidates", [])
        # 日本节点置顶，其余按原订阅顺序排列
        ordered = sorted(cands, key=lambda c: (0 if c["is_jp"] else 1))
        return {
            "selected": self.selected,
            "active_nodes": list(self.active_nodes),
            "jp_count": sum(1 for c in cands if c["is_jp"]),
            "total_count": len(cands),
            "updated_at": self.updated_at,
            "nodes": [
                {
                    "name": c["name"],
                    "type": c["type"],
                    "is_jp": c["is_jp"],
                    "dialer": c["dialer"],
                }
                for c in ordered
            ],
        }

    def shutdown(self):
        with self.lock:
            self._stop_gost_locked()


def make_handler(mgr: ProxyManager):
    class ControlHandler(http.server.BaseHTTPRequestHandler):
        def log_message(self, fmt, *args):
            pass

        def _send_json(self, code: int, obj: dict):
            body = json.dumps(obj, ensure_ascii=False).encode("utf-8")
            self.send_response(code)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def _read_json(self):
            length = int(self.headers.get("Content-Length", "0") or "0")
            if length <= 0:
                return {}
            raw = self.rfile.read(min(length, 65536))
            return json.loads(raw.decode("utf-8")) if raw.strip() else {}

        def do_GET(self):
            path = self.path.split("?")[0].rstrip("/") or "/"
            if path == "/health":
                return self._send_json(200, {"ok": True})
            if path == "/nodes":
                return self._send_json(200, mgr.status())
            return self._send_json(404, {"error": "not found"})

        def do_POST(self):
            path = self.path.split("?")[0].rstrip("/") or "/"
            try:
                body = self._read_json()
            except Exception as e:
                return self._send_json(400, {"error": f"invalid json: {e}"})
            if path == "/select":
                try:
                    return self._send_json(200, mgr.select(body.get("node", "auto_jp")))
                except ValueError as e:
                    return self._send_json(400, {"error": str(e)})
                except Exception as e:
                    return self._send_json(500, {"error": str(e)})
            if path == "/refresh":
                try:
                    return self._send_json(200, mgr.refresh())
                except Exception as e:
                    return self._send_json(502, {"error": str(e)})
            return self._send_json(404, {"error": "not found"})

    return ControlHandler


class ThreadingHTTPServer(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    allow_reuse_address = True


def main():
    sub_url = os.environ.get("PROXY_SUBSCRIPTION_URL", "").strip()
    if not sub_url:
        print("ERROR: PROXY_SUBSCRIPTION_URL is required", file=sys.stderr)
        sys.exit(1)

    jp_filter = os.environ.get("PROXY_JP_FILTER", "日本|JP|Tokyo|Osaka|東京|大阪").strip()
    listen_port = int(os.environ.get("PROXY_PORT", "7890"))
    control_port = int(os.environ.get("PROXY_CONTROL_PORT", "7891"))
    state_file = os.environ.get("PROXY_STATE_FILE", "/data/proxy_state.json").strip()

    mgr = ProxyManager(sub_url, jp_filter, listen_port, state_file)
    mgr.refresh()

    server = ThreadingHTTPServer(("0.0.0.0", control_port), make_handler(mgr))
    print(f"[proxy] control HTTP listening on 0.0.0.0:{control_port}", flush=True)

    def handle_signal(signum, _frame):
        print(f"[proxy] received signal {signum}, shutting down...", flush=True)
        threading.Thread(target=server.shutdown, daemon=True).start()
        mgr.shutdown()

    signal.signal(signal.SIGTERM, handle_signal)
    signal.signal(signal.SIGINT, handle_signal)

    try:
        server.serve_forever()
    finally:
        mgr.shutdown()


if __name__ == "__main__":
    main()
