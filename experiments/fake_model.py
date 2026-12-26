"""A local model for the real CLIs, without cost: it asks for prepared tool calls, one per request, and then says "Finished.".

    with FakeModel(steps) as m: run(["claude", ...], env=m.environment(home)); m.requests

It speaks what Claude Code and Codex use of their interfaces, and records what they send, but never headers. A step is
{"tool": name, "input": ...}, or {"wait": seconds}, with "custom": true for Codex's tools that take text, and for Codex {"say": text}."""
import json, re, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

class FakeModel:
    def __init__(m, steps=()): m.steps = list(steps); m.requests = []; m.lock = threading.Lock()
    def __enter__(m):
        m.server = ThreadingHTTPServer(("127.0.0.1", 0), type("Handler", (Handler,), {"model": m})); m.port = m.server.server_port
        threading.Thread(target=m.server.serve_forever, daemon=True).start(); return m
    def __exit__(m, *_): m.server.shutdown(); m.server.server_close()
    def environment(m, home, **more):
        """Dummy keys and disposable directories: the login of the user is never used."""
        return {"HOME": home, "TERM": "dumb", "GIT_CONFIG_NOSYSTEM": "1", "ANTHROPIC_BASE_URL": f"http://127.0.0.1:{m.port}", "ANTHROPIC_API_KEY": "dummy", "CLAUDE_CONFIG_DIR": home + "/.claude",
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1", "DISABLE_AUTOUPDATER": "1", "FAKE_KEY": "dummy", "CODEX_HOME": home + "/.codex", **more}
    def codex(m):
        """Arguments that make Codex use it."""
        return ["-c", 'model_provider="fake"', "-c", 'model="gpt-6.3-astra"', "-c", f'model_providers.fake={{name="fake",base_url="http://127.0.0.1:{m.port}/v1",wire_api="responses",env_key="FAKE_KEY"}}']
    def steps_for(m, cli, raw): return m.steps
    def results(m):
        """What the tools answered, by the number of the step."""
        return {r["results"] - 1: (r["last"], r["error"]) for r in m.requests if r.get("results")}
    def seen(m, pattern): return sorted({x for r in m.requests for x in re.findall(pattern, r["raw"])})

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *_): pass
    def do_HEAD(self): self.reply("text/plain", b"")
    def do_GET(self): self.reply("application/json", b'{"data":[],"models":[]}')
    def reply(self, kind, body):
        self.send_response(200); self.send_header("content-type", kind); self.send_header("content-length", str(len(body))); self.end_headers()
        if self.command != "HEAD": self.wfile.write(body)
    def events(self, events):
        try: self.reply("text/event-stream", "".join(f"event: {e['type']}\ndata: {json.dumps(e)}\n\n" for e in events).encode())
        except OSError: pass  # the CLI was interrupted
    def do_POST(self):
        raw = self.rfile.read(int(self.headers.get("content-length") or 0)); path = self.path.split("?")[0]
        try: b = json.loads(raw)
        except ValueError: b = {}
        if "count_tokens" in path: return self.reply("application/json", b'{"input_tokens":10}')
        if path.endswith("/messages"): return self.claude(b, raw)
        if path.endswith("/responses"): return self.codex(b, raw)
        self.reply("application/json", b"{}")
    def next(self, cli, b, raw, results, answer):
        done = len(results); m = self.model
        with m.lock: m.requests.append({"cli": cli, "tools": [t.get("name") or t.get("type") for t in b.get("tools", [])], "results": done, "last": answer(results[-1]) if results else None, "error": bool(results and results[-1].get("is_error")), "raw": raw.decode("utf8", "replace")})
        steps = m.steps_for(cli, raw.decode("utf8", "replace")) if b.get("tools") or cli == "codex" else []; step = steps[done] if done < len(steps) else None
        if step and "wait" in step: time.sleep(step["wait"]); step = None
        return done, step
    def claude(self, b, raw):
        results = [c for x in b["messages"] if isinstance(x["content"], list) for c in x["content"] if c.get("type") == "tool_result"]
        n, step = self.next("claude", b, raw, results, lambda r: r["content"])
        if step: block, delta = {"type": "tool_use", "id": f"toolu_{n:04}", "name": step["tool"], "input": {}}, {"type": "input_json_delta", "partial_json": json.dumps(step["input"])}
        else: block, delta = {"type": "text", "text": ""}, {"type": "text_delta", "text": "Finished."}
        message = {"id": f"msg_{n}", "type": "message", "role": "assistant", "model": b.get("model"), "content": [], "stop_reason": None, "stop_sequence": None, "usage": {"input_tokens": 1, "output_tokens": 1}}; stop = "tool_use" if step else "end_turn"
        if not b.get("stream"): return self.reply("application/json", json.dumps({**message, "content": [{"type": "text", "text": "Finished."}], "stop_reason": "end_turn"}).encode())
        self.events([{"type": "message_start", "message": message}, {"type": "content_block_start", "index": 0, "content_block": block}, {"type": "content_block_delta", "index": 0, "delta": delta}, {"type": "content_block_stop", "index": 0},
                     {"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": None}, "usage": {"output_tokens": 1}}, {"type": "message_stop"}])
    def codex(self, b, raw):
        n, step = self.next("codex", b, raw, [i for i in b.get("input", []) if i.get("type", "").endswith("call_output")], lambda r: r.get("output"))
        if step and "say" in step: item = {"type": "message", "id": f"m_{n}", "role": "assistant", "content": [{"type": "output_text", "text": step["say"]}]}
        elif step and step.get("custom"): item = {"type": "custom_tool_call", "id": f"ct_{n}", "call_id": f"call_{n}", "name": step["tool"], "input": step["input"]}
        elif step: item = {"type": "function_call", "id": f"fc_{n}", "call_id": f"call_{n}", "name": step["tool"], "arguments": json.dumps(step["input"]), **({"namespace": step["namespace"]} if "namespace" in step else {})}
        else: item = {"type": "message", "id": f"m_{n}", "role": "assistant", "content": [{"type": "output_text", "text": "Finished."}]}
        self.events([{"type": "response.created", "response": {"id": f"r_{n}"}}, {"type": "response.output_item.done", "item": item},
                     {"type": "response.completed", "response": {"id": f"r_{n}", "usage": {"input_tokens": 1, "input_tokens_details": None, "output_tokens": 1, "output_tokens_details": None, "total_tokens": 2}}}])
