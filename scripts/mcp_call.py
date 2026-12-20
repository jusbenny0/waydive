#!/usr/bin/env python3
"""Drive an MCP stdio server with a list of tool calls (for live tests).

    mcp_call.py OUTDIR CMD... -- '{"name":"observe","arguments":{}}' ...

Prints the text of every result, saves images as OUTDIR/shot-N.png, and exits
non-zero if a call returns isError. Uses only the standard library.
"""
import base64, json, subprocess, sys

def main() -> int:
    out, rest = sys.argv[1], sys.argv[2:]
    cut = rest.index("--")
    cmd, calls = rest[:cut], [json.loads(c) for c in rest[cut + 1:]]
    msgs = [{"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "live-tests", "version": "0"}}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"}]
    msgs += [{"jsonrpc": "2.0", "id": i + 1, "method": "tools/call", "params": c} for i, c in enumerate(calls)]
    p = subprocess.run(cmd, input="\n".join(json.dumps(m) for m in msgs) + "\n", capture_output=True, text=True, timeout=300)
    bad = 0
    for line in p.stdout.splitlines():
        r = json.loads(line)
        if r.get("id", 0) == 0:
            continue
        res = r.get("result", {})
        print(f"--- call {r['id']}: {calls[r['id'] - 1]['name']}{' (ERROR)' if res.get('isError') else ''}")
        bad += bool(res.get("isError")) or "error" in r
        for c in res.get("content", []):
            if c["type"] == "text":
                print(c["text"])
            elif c["type"] == "image":
                path = f"{out}/shot-{r['id']}.png"
                open(path, "wb").write(base64.b64decode(c["data"]))
                print(f"[image saved to {path}]")
    if p.stderr.strip():
        print("stderr:", p.stderr.strip()[-500:], file=sys.stderr)
    return 1 if bad else 0

if __name__ == "__main__":
    sys.exit(main())
