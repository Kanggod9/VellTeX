"""Drive VellTeX from any LLM API with function calling (no MCP needed).

The tool catalogue is plain JSON Schema, so it converts directly to the `tools` parameter of the
OpenAI, Anthropic or Gemini APIs. This file only shows the VellTeX side: loading the tools and
executing a call. Plug `TOOLS` and `run_tool` into your agent loop.

    python function_calling.py get_state
    python function_calling.py compile '{"maxEntries": 5}'
"""
import json
import pathlib
import sys
import urllib.error
import urllib.request


def instance():
    folder = pathlib.Path.home() / ".velltex" / "agent" / "instances"
    found = []
    for p in folder.glob("*.json"):
        try:
            found.append(json.loads(p.read_text()))
        except Exception:
            continue
    for inst in sorted(found, key=lambda i: i.get("started", 0), reverse=True):
        try:
            req = urllib.request.Request(
                f"http://127.0.0.1:{inst['port']}/v1/hello",
                headers={"Authorization": f"Bearer {inst['token']}"},
            )
            with urllib.request.urlopen(req, timeout=3) as r:
                if r.status == 200:
                    return inst
        except Exception:
            continue
    sys.exit("VellTeX is not running (or agent access is off in Settings -> AI agents).")


INST = instance()


def http(method, path, body=None, timeout=900):
    req = urllib.request.Request(
        f"http://127.0.0.1:{INST['port']}{path}",
        data=None if body is None else json.dumps(body).encode(),
        method=method,
        headers={"Authorization": f"Bearer {INST['token']}", "Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return json.load(r)
    except urllib.error.HTTPError as e:
        return json.load(e)


CATALOG = http("GET", "/v1/tools")

# OpenAI Chat Completions / Responses style; for Anthropic use {"name", "description", "input_schema"},
# for Gemini function_declarations use {"name", "description", "parameters"}.
TOOLS = [
    {"type": "function", "function": {"name": t["name"], "description": t["description"], "parameters": t["inputSchema"]}}
    for t in CATALOG["tools"]
]


def run_tool(name, arguments):
    """Execute a tool call; returns the text to send back to the model (images are summarized)."""
    r = http("POST", f"/v1/tools/{name}", arguments or {})
    if not r.get("ok"):
        return f"Error: {r.get('error')}"
    result = r["result"]
    if isinstance(result, dict):
        if "_image" in result:
            result = {**result, "_image": f"<PNG image, {len(result['_image']['data']) * 3 // 4} bytes>"}
        text = result.pop("_text", None)
        return json.dumps(result, indent=2) + ("\n\n" + text if text else "")
    return json.dumps(result, indent=2)


if __name__ == "__main__":
    print(f"{len(TOOLS)} tools from VellTeX {INST['version']}")
    if len(sys.argv) > 1:
        print(run_tool(sys.argv[1], json.loads(sys.argv[2]) if len(sys.argv) > 2 else {}))
