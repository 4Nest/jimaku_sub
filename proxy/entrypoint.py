#!/usr/bin/env python3
"""从 Clash.Meta 订阅动态解析日本节点及其 gost-relay 链式前置，生成 gost v3 配置并启动。"""
import json
import os
import re
import sys
import urllib.request


def parse_inline_map(line: str) -> dict:
    m = re.search(r"\{(.+)\}", line)
    if not m:
        return {}
    body = m.group(1)
    # 按顶层逗号拆分 key: value，保留引号内逗号与特殊字符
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


def build_gost_config(yaml_text: str, jp_filter: str, listen_port: int) -> dict:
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
    jp_nodes = [
        proxies[n]
        for n in proxy_order
        if pattern.search(n) and proxies[n].get("type") in ("ss", "http", "socks5")
    ]
    if not jp_nodes:
        raise RuntimeError(f"订阅中未找到匹配 '{jp_filter}' 的可用日本节点")

    # 解析 dialer-proxy（如 Relay-HK -> Relay-XYU）
    dialer_name = jp_nodes[0].get("dialer-proxy", "")
    if dialer_name in group_first:
        dialer_name = group_first[dialer_name]
    relay_proxy = proxies.get(dialer_name) if dialer_name else None

    hops = []
    if relay_proxy and relay_proxy.get("type") == "gost-relay":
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

    exit_nodes = []
    for idx, node in enumerate(jp_nodes, 1):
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
        exit_nodes.append(
            {
                "name": f"jp-{idx:02d}",
                "addr": f"{node['server']}:{node['port']}",
                "connector": connector,
                "dialer": {"type": "tcp"},
            }
        )

    hops.append(
        {
            "name": "jp-hop",
            "selector": {"strategy": "fifo", "maxFails": 2, "failTimeout": "60s"},
            "nodes": exit_nodes,
        }
    )

    return {
        "log": {"level": "warn"},
        "services": [
            {
                "name": "jp-proxy",
                "addr": f":{listen_port}",
                "handler": {"type": "auto", "chain": "jp-chain"},
                "listener": {"type": "tcp"},
            }
        ],
        "chains": [{"name": "jp-chain", "hops": hops}],
    }


def main():
    sub_url = os.environ.get("PROXY_SUBSCRIPTION_URL", "").strip()
    if not sub_url:
        print("ERROR: PROXY_SUBSCRIPTION_URL is required", file=sys.stderr)
        sys.exit(1)

    jp_filter = os.environ.get("PROXY_JP_FILTER", "日本|JP|Tokyo|Osaka|東京|大阪").strip()
    listen_port = int(os.environ.get("PROXY_PORT", "7890"))

    yaml_text = fetch_subscription(sub_url)
    cfg = build_gost_config(yaml_text, jp_filter, listen_port)

    cfg_path = "/tmp/gost.json"
    with open(cfg_path, "w", encoding="utf-8") as f:
        json.dump(cfg, f)
    os.chmod(cfg_path, 0o600)

    hop_summary = [f"{h['name']}({len(h['nodes'])})" for h in cfg["chains"][0]["hops"]]
    print(f"[proxy] starting gost on :{listen_port}, chain={' -> '.join(hop_summary)}", flush=True)
    os.execv("/usr/local/bin/gost", ["gost", "-C", cfg_path])


if __name__ == "__main__":
    main()
