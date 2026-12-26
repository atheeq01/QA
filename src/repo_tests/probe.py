"""One bounded stdio MCP handshake. Parent enforces the process deadline."""
import json
import subprocess
import sys

version = sys.argv[1]
expected_tool = sys.argv[2]
server = subprocess.Popen(sys.argv[3:], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL)


def send(**message):
    server.stdin.write((json.dumps(dict(jsonrpc="2.0", **message)) + "\n").encode())
    server.stdin.flush()


def response(request_id):
    for _ in range(32):
        line = server.stdout.readline(1024 * 1024)
        if not line.endswith(b"\n"):
            raise ValueError()
        message = json.loads(line)
        if message.get("jsonrpc") != "2.0":
            raise ValueError()
        if "id" not in message and "method" in message:
            continue
        if message.get("id") != request_id or "error" in message:
            raise ValueError()
        return message["result"]
    raise ValueError()


try:
    send(id=1, method="initialize", params=dict(protocolVersion=version, capabilities={},
         clientInfo=dict(name="QA Forge", version="1")))
    info = response(1)
    if info["protocolVersion"] not in {version, "2025-06-18", "2025-03-26", "2024-11-05"}:
        raise ValueError()
    if not info["serverInfo"]["name"] or "tools" not in info["capabilities"]:
        raise ValueError()
    send(method="notifications/initialized")
    names = set()
    cursors = set()
    params = {}
    for request_id in range(2, 10):
        send(id=request_id, method="tools/list", params=params)
        page = response(request_id)
        tools = page["tools"]
        if not isinstance(tools, list):
            raise ValueError()
        for tool in tools:
            name = tool["name"]
            if (not isinstance(name, str) or not name or name in names
                    or tool["inputSchema"]["type"] != "object"):
                raise ValueError()
            names.add(name)
        cursor = page.get("nextCursor")
        if cursor is None:
            print("MCP_MISSING" if expected_tool and expected_tool not in names else
                  f"MCP_TOOLS {len(names)}")
            break
        if not isinstance(cursor, str) or not cursor or cursor in cursors:
            raise ValueError()
        cursors.add(cursor)
        params = {"cursor": cursor}
    else:
        print("MCP_INCOMPLETE")
except (ValueError, TypeError, KeyError, AttributeError, OSError):
    print("MCP_INVALID")
    sys.exit(1)
finally:
    server.stdin.close()
    try:
        server.wait(timeout=1)
    except subprocess.TimeoutExpired:
        server.kill()
        server.wait()
