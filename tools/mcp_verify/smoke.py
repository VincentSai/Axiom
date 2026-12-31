"""Discover and exercise the read-only server over a real SDK stdio session."""
import argparse
import asyncio
from contextlib import asynccontextmanager
import hashlib
import os
import json
from pathlib import Path
import shutil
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
async def connect(root, axiom, *args, solver_env=None):
    server = Path(__file__).with_name("server.py").resolve()
    solver_env = solver_env or os.environ.get("AXIOM_Z3_PATH")
    params = StdioServerParameters(command=sys.executable,
        args=["-I", str(server), "--workspace", str(root), "--axiom", str(axiom), *args],
        env={"AXIOM_Z3_PATH": str(solver_env)} if solver_env else {})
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


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


async def check_pins(root, axiom, tmp):
    # Even a matching hash for a launcher cannot identify the solver it runs.
    shim = tmp / "Chocolatey" / "BIN" / "Z3.exe"
    shim.parent.mkdir(parents=True)
    shim.write_bytes(b"launcher")
    for flags, env in [(["--solver", str(shim), "--pin-solver-sha256", sha256(shim)], None), ([], shim)]:
        async with connect(root, axiom, *flags, solver_env=env) as (client, _):
            result = await verify(client, "ok.ax")
            assert result["status"] == "solver_is_chocolatey_shim" and not result["ok"], result
            assert not result["reports"]

    info = json.loads(subprocess.check_output([axiom, "solver-info", "--json"], timeout=30))
    solver = Path(info["path"])
    axiom_hash, solver_hash = sha256(axiom), sha256(solver)
    assert info["sha256"] == solver_hash
    pins = ["--solver", str(solver), "--pin-axiom-sha256", axiom_hash.upper(),
            "--pin-solver-sha256", solver_hash]
    # Mismatched pins fail before candidate verification.
    for flag in ("axiom", "solver"):
        args = pins.copy()
        args[args.index(f"--pin-{flag}-sha256") + 1] = "0" * 64
        async with connect(root, axiom, *args) as (client, _):
            result = await verify(client, "ok.ax")
            assert result["status"] == f"{flag}_pin_mismatch" and not result["ok"], result
            assert not result["reports"]

    # Keep the installed tools intact. Only change the test copy between requests.
    copy = tmp / axiom.name
    shutil.copy2(axiom, copy)
    async with connect(root, copy, *pins) as (client, _):
        for name, status in [("ok.ax", "proved"), ("bad.ax", "ContractViolation")]:
            result = await verify(client, name)
            assert result["status"] == status, result
            for key, digest in (("axiom", axiom_hash), ("solver", solver_hash)):
                assert result[key]["sha256"] == digest and result[key]["pinned"] is True
        for key in ("solver", "axiom"):
            override = {"path": "ok.ax", f"pin_{key}_sha256": "0" * 64}
            assert (await client.call_tool("verify", override)).isError
        with copy.open("ab") as stream:
            stream.write(b"changed")
        result = await verify(client, "ok.ax")
        assert not result["ok"] and result["status"] == "axiom_pin_mismatch", result


async def incomplete_reports(root, tmp):
    # Exercise an incomplete CLI response through the same SDK transport.
    fixture = tmp / "fixture.rs"
    exe = tmp / ("fixture.exe" if os.name == "nt" else "fixture")
    solver = tmp / "fixture.solver"
    solver.write_bytes(b"fixture solver")
    identity = dict(available=True, version="fixture", path=str(solver), sha256=sha256(solver))
    fixture.write_text(r"""
fn main() {
    if std::env::args().nth(1).unwrap() == "solver-info" {
        println!("{}",r#"IDENTITY"#);
    } else {
        let source = std::env::args().nth(2).unwrap();
        if source.ends_with("changed.ax") {
            std::fs::write(std::env::var("AXIOM_Z3_PATH").unwrap(), "changed").unwrap();
        }
        println!("{}",std::fs::read_to_string(source).unwrap());
    }
}
""".replace("IDENTITY", json.dumps(identity)), encoding="utf8")
    subprocess.run(["rustc",fixture,"-o",exe],check=True,timeout=30,cwd=tmp)
    row = dict(status="Proved", has_contracts=True, function_name="f", diagnosis="test",
               solver_version="fixture", solver_path=str(solver), solver_sha256=identity["sha256"],
               obligations_checked=1, obligations=[dict(id="f::ensures_0",kind={"EnsuresClause":0},
                                                       outcome="Proved",description="test")])
    async with connect(root, exe, "--solver", str(solver), "--pin-axiom-sha256", sha256(exe),
                       "--pin-solver-sha256", identity["sha256"]) as (client, _):
        for changes in [dict(obligations_checked=-1), dict(solver_version="wrong"),
                        dict(obligations=[dict(outcome="Proved")]), dict(obligations_checked=True),
                        dict(obligations_checked=2, obligations=row["obligations"] * 2),
                        dict(obligations_checked=2, obligations=row["obligations"] + [
                            dict(row["obligations"][0], id="f::requires_sat",
                                 kind="PreconditionSatisfiability")])]:
            (root/"partial.ax").write_text(json.dumps([{**row,**changes}]),encoding="utf8")
            result = await verify(client, "partial.ax")
            assert result["status"] == "incomplete" and not result["ok"], result
        # The child prints an otherwise consistent proof and changes its solver on disk.
        (root/"changed.ax").write_text(json.dumps([row]), encoding="utf8")
        for name in ("changed.ax", "ok.ax"):
            result = await verify(client, name)
            assert result["status"] == "solver_pin_mismatch" and not result["ok"], result
            assert not result["reports"]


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
    await check_pins(root, axiom, tmp)
    assert snapshot() == before
    await incomplete_reports(root, tmp)
    print("MCP stdio verification, toolchain pins, integrity, boundaries and workspace snapshot OK")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--axiom", type=Path, required=True)
    with tempfile.TemporaryDirectory() as tmp:
        asyncio.run(smoke(p.parse_args().axiom.resolve(strict=True), Path(tmp)))
