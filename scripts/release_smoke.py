"""Exercise the extracted CLI using a relocatable two-module fixture."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile


def smoke(cli, version):
    def run(*args):
        return subprocess.check_output([cli, *args], timeout=30).decode().strip()

    root = Path("tests/sample").resolve()
    req = json.loads(Path("docs/fixtures.json").read_bytes())["request"]
    req["document"]["uri"] = (root / "app/src/main/java/Caller.java").as_uri()
    target = (root / "api/src/main/java/Api.java").as_uri()
    span = {"start": {"line": 0, "character": 21}, "end": {"line": 0, "character": 24}}
    if run("--version") != "hyper-java-lsp " + version:
        raise ValueError("Wrong CLI version")
    if json.loads(run("index", "--root", root, "--json"))["files"] != 3:
        raise ValueError("Index mismatch")
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "request.json"
        path.write_text(json.dumps(req), encoding="utf8")
        page = json.loads(run("query", "--root", root, "--request", path, "--json"))
        item, = page["items"]
        if not page["complete"] or item["confidence"] != "exact" or item["uri"] != target or item["range"] != span:
            raise ValueError("Wrong definition")
    messages = [
        dict(id=1, method="initialize", params=dict(rootUri=root.as_uri() + "/")),
        dict(method="initialized"),
        dict(id=2, method="textDocument/definition",
             params=dict(textDocument=req["document"], position=req["position"])),
        dict(id=3, method="shutdown"), dict(method="exit")]
    stream = bytearray()
    for msg in messages:
        body = json.dumps(dict(jsonrpc="2.0", **msg)).encode()
        stream.extend(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
    result = subprocess.check_output([cli, "--stdio"], input=bytes(stream), timeout=30)
    answers = {}
    while result:
        header, rest = result.split(b"\r\n\r\n", 1)
        length = int(header.split(b":")[1])
        response = json.loads(rest[:length])
        answers[response["id"]] = response["result"]
        result = rest[length:]
    if answers[2] != [dict(uri=target, range=span)]:
        raise ValueError("Wrong stdio definition")


if __name__ == "__main__":
    smoke(*sys.argv[1:])
