"""Discover and exercise the read-only server over a real SDK stdio session."""
import argparse
import asyncio
from contextlib import asynccontextmanager
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client


@asynccontextmanager
async def connect(root, axiom, *args):
    server = Path(__file__).with_name("server.py").resolve()
    params = StdioServerParameters(command=sys.executable,
        args=["-I", str(server), "--workspace", str(root), "--axiom", str(axiom), *args],
        env={k: os.environ[k] for k in ("AXIOM_Z3_PATH",) if k in os.environ})
    async with stdio_client(params) as streams, ClientSession(*streams) as client:
        await client.initialize()
        tools = (await client.list_tools()).tools
        assert [t.name for t in tools] == ["verify"] and tools[0].annotations.readOnlyHint
        yield client


async def verify(client, name):
    result = await client.call_tool("verify", {"path": name})
    assert result.structuredContent, result
    return result.structuredContent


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
    async with connect(root, axiom) as client:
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
        try:
            await asyncio.wait_for(verify(client, "ok.ax"), timeout=0.001)
        except TimeoutError:
            pass
        else:
            raise AssertionError("cancelled call returned a decision")
        assert (await verify(client, "ok.ax"))["ok"]
    async with connect(root, axiom, "--timeout", "0.001") as client:
        assert (await verify(client, "ok.ax"))["status"] == "timeout"
    async with connect(root, axiom, "--solver", str(tmp/"missing")) as client:
        assert (await verify(client, "ok.ax"))["status"] == "solver_unavailable"
    assert snapshot() == before
    print("MCP stdio discovery, strict verification, errors, boundaries and workspace snapshot OK")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--axiom", type=Path, required=True)
    with tempfile.TemporaryDirectory() as tmp:
        asyncio.run(smoke(p.parse_args().axiom.resolve(strict=True), Path(tmp)))
