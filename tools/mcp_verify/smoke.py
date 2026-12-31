"""Discover and exercise the read-only server over a real SDK stdio session."""
import argparse
import asyncio
from contextlib import asynccontextmanager
import os
import json
from pathlib import Path
import subprocess
import sys
import tempfile

from mcp import ClientSession, StdioServerParameters, types
from mcp.shared.exceptions import McpError
from mcp.client.stdio import stdio_client


class ObservedWriter:
    """Read the outgoing JSON-RPC request ID without depending on SDK counters."""
    def __init__(self, writer):
        self.writer = writer
        self.pending = None

    async def __aenter__(self):
        await self.writer.__aenter__()
        return self

    async def __aexit__(self, *args):
        return await self.writer.__aexit__(*args)

    async def send(self, message):
        await self.writer.send(message)
        request = message.message.root
        if (self.pending is not None and not self.pending.done()
                and getattr(request, "method", None) == "tools/call"):
            self.pending.set_result(request.id)


@asynccontextmanager
async def connect(root, axiom, *args):
    server = Path(__file__).with_name("server.py").resolve()
    params = StdioServerParameters(command=sys.executable,
        args=["-I", str(server), "--workspace", str(root), "--axiom", str(axiom), *args],
        env={k: os.environ[k] for k in ("AXIOM_Z3_PATH",) if k in os.environ})
    async with stdio_client(params) as (reader, writer):
        observed = ObservedWriter(writer)
        async with ClientSession(reader, observed) as client:
            await client.initialize()
            tools = (await client.list_tools()).tools
            assert [t.name for t in tools] == ["verify"] and tools[0].annotations.readOnlyHint
            yield client, observed


async def verify(client, name):
    result = await client.call_tool("verify", {"path": name})
    assert result.structuredContent, result
    return result.structuredContent


async def incomplete_reports(root, tmp):
    # Exercise an incomplete CLI response through the same SDK transport.
    fixture = tmp / "fixture.rs"
    exe = tmp / ("fixture.exe" if os.name == "nt" else "fixture")
    fixture.write_text(r"""
fn main() {
    if std::env::args().nth(1).unwrap() == "solver-info" {
        println!(r#"{{"available":true,"version":"fixture","path":"solver","sha256":"{}"}}"#,"a".repeat(64));
    } else {
        println!("{}",std::fs::read_to_string(std::env::args().nth(2).unwrap()).unwrap());
    }
}
""",encoding="utf8")
    subprocess.run(["rustc",fixture,"-o",exe],check=True,timeout=30,cwd=tmp)
    row = dict(status="Proved", has_contracts=True, function_name="f", diagnosis="test",
               solver_version="fixture", solver_path="solver", solver_sha256="a"*64,
               obligations_checked=1, obligations=[dict(id="f::ensures_0",kind={"EnsuresClause":0},
                                                       outcome="Proved",description="test")])
    async with connect(root, exe) as (client, _):
        for changes in [dict(obligations_checked=-1), dict(solver_version="wrong"),
                        dict(obligations=[dict(outcome="Proved")]), dict(obligations_checked=True)]:
            (root/"partial.ax").write_text(json.dumps([{**row,**changes}]),encoding="utf8")
            result = await verify(client, "partial.ax")
            assert result["status"] == "incomplete" and not result["ok"], result


async def smoke(axiom, tmp):
    root = tmp / "workspace"
    root.mkdir()
    sources = {
        "ok.ax": "fn identity(x: Int) -> Int ensures { result == x } { x }",
        "import.ax": 'import "ok.ax" as Lib;\nfn use_it() -> Int ensures { result == 1 } { Lib.identity(1) }',
        "bad.ax": "fn wrong() -> Int ensures { result == 1 } { 0 }",
        "hole.ax": "fn hole() -> Int ensures { result == 1 } { ?body }",
        "type.ax": "fn bad() -> Int ensures { result == 1 } { false }",
        "escape.ax": 'import "../outside.ax";\nfn foo() -> Int { 42 }',
        "empty.ax": "// incomplete\n",
        ".axiom/astdb.json": '{"sentinel":1}',
        "proof.cert.json": '{"sentinel":2}',
    }
    for name, data in sources.items():
        (root/name).parent.mkdir(exist_ok=True)
        (root/name).write_text(data, encoding="utf8")
    outside = tmp/"outside.ax"
    outside.write_text(sources["ok.ax"], encoding="utf8")
    denied = ["../outside.ax", str(outside), ".axiom/astdb.json", "--help", "missing.ax"]
    try:
        (root/"link.ax").symlink_to(outside)
        denied.append("link.ax")
    except OSError:
        if os.name == "nt":
            # A directory junction also exercises the Windows reparse point check.
            import _winapi
            (tmp/"external").mkdir()
            (tmp/"external"/"outside.ax").write_text(sources["ok.ax"], encoding="utf8")
            _winapi.CreateJunction(str(outside.parent/"external"), str(root/"link"))
            denied.append("link/outside.ax")
        else:
            raise

    def snapshot():
        return {p.relative_to(root): (p.stat().st_mtime_ns, p.read_bytes())
                for p in root.rglob("*") if p.is_file() and not p.is_symlink()}

    before = snapshot()
    async with connect(root, axiom) as (client, writer):
        for name, status in [("ok.ax", "proved"), ("import.ax", "proved"), ("bad.ax", "ContractViolation"),
                             ("hole.ax", "UnresolvedHole"), ("type.ax", "TypeError"), ("escape.ax", "ParseError")]:
            row = await verify(client, name)
            assert row["status"] == status and row["ok"] == (status == "proved"), row
            cli = subprocess.run([axiom, "verify", root/name, "--strict", "--json"], capture_output=True, timeout=30)
            assert row["ok"] == (cli.returncode == 0)
            if status == "proved":
                assert row["solver"]["sha256"] and row["reports"]
            if status == "ContractViolation":
                assert row["failed_obligations"]
        for path in denied:
            assert not (await verify(client, path))["ok"]
        assert not (await verify(client, "empty.ax"))["ok"]
        for tool, data in [("run", {}), ("verify", {"path": "ok.ax", "unsafe_unverified": True})]:
            assert (await client.call_tool(tool, data)).isError
        writer.pending = asyncio.get_running_loop().create_future()
        call = asyncio.create_task(verify(client, "ok.ax"))
        request_id = await asyncio.wait_for(writer.pending, 2)
        await asyncio.sleep(0.02)
        await client.send_notification(types.ClientNotification(types.CancelledNotification(
            params=types.CancelledNotificationParams(requestId=request_id))))
        try:
            decision = await asyncio.wait_for(call, 3)
        except McpError as exc:
            assert "cancel" in str(exc).lower(), exc
        else:
            assert not decision["ok"]
        assert (await verify(client, "ok.ax"))["ok"]
    async with connect(root, axiom, "--timeout", "0.001") as (client, _):
        assert (await verify(client, "ok.ax"))["status"] == "timeout"
    async with connect(root, axiom, "--solver", str(tmp/"missing")) as (client, _):
        assert (await verify(client, "ok.ax"))["status"] == "solver_unavailable"
    assert snapshot() == before
    await incomplete_reports(root, tmp)
    print("MCP stdio discovery, strict verification, errors, boundaries and workspace snapshot OK")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--axiom", type=Path, required=True)
    with tempfile.TemporaryDirectory() as tmp:
        asyncio.run(smoke(p.parse_args().axiom.resolve(strict=True), Path(tmp)))
