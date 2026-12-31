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

from discovery import require_tools


CANDIDATE = {"path": "hole.ax", "hole": "body", "expr": "1"}
REQUESTS = {"verify": {"path": "ok.ax"}, "solver_info": {}, "extract_holes": {"path": "hole.ax"},
            "check_candidate": CANDIDATE, "explain_failure": CANDIDATE}


async def discovery_compatibility():
    """Exercise legacy, ambiguous and writable tool lists over real stdio."""
    fixture = """
import anyio, sys
from mcp import types
from mcp.server import Server
from mcp.server.stdio import stdio_server
server = Server("legacy")
@server.list_tools()
async def tools():
    return [types.Tool(name=name.strip("!?"),
        inputSchema={"type": "object", "properties": {"path": {"type": "string"}},
                     "required": ["path"], "additionalProperties": "?" in name},
        annotations=types.ToolAnnotations(readOnlyHint="!" not in name, destructiveHint=False))
        for name in sys.argv[1:]]
@server.call_tool()
async def call(name, arguments):
    return {"ok": name=="verify" and arguments=={"path":"ok.ax"}}
async def run():
    async with stdio_server() as streams:
        await server.run(*streams, server.create_initialization_options())
anyio.run(run)
"""
    for names in (["verify"], ["other"], ["verify", "verify"], ["verify!"], ["verify?"]):
        params = StdioServerParameters(command=sys.executable, args=["-I", "-c", fixture, *names])
        async with stdio_client(params) as streams, ClientSession(*streams) as client:
            await client.initialize()
            try:
                await require_tools(client, "verify")
            except ValueError:
                assert names != ["verify"]
            else:
                assert names == ["verify"]
                assert (await verify(client, "ok.ax"))["ok"]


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
            tools = await require_tools(client, *REQUESTS)
            for name, fields in REQUESTS.items():
                schema = tools[name].inputSchema
                assert schema["type"] == "object" and schema["additionalProperties"] is False
                assert set(schema["required"]) == set(schema["properties"]) == set(fields)
                assert all(value["type"] == "string" for value in schema["properties"].values())
                assert tools[name].annotations.destructiveHint is False
            yield client, observed


async def invoke(client, tool, **arguments):
    result = await client.call_tool(tool, arguments)
    assert not result.isError and result.structuredContent, result
    return result.structuredContent


async def verify(client, name):
    return await invoke(client, "verify", path=name)


async def unavailable(client, status):
    for name, data in REQUESTS.items():
        reply = await invoke(client, name, **data)
        assert reply["status"] == status and reply["category"] == "infrastructure", reply
        assert not reply["ok"] and not reply.get("tasks") and not reply.get("reports")


async def cancel(client, writer, name, data, started=None):
    writer.pending = asyncio.get_running_loop().create_future()
    call = asyncio.create_task(invoke(client, name, **data))
    request_id = await asyncio.wait_for(writer.pending, 2)
    if started:
        async with asyncio.timeout(10):
            while not started.exists() or not started.stat().st_size:
                await asyncio.sleep(0.01)
    await client.send_notification(types.ClientNotification(types.CancelledNotification(
        params=types.CancelledNotificationParams(requestId=request_id))))
    try:
        decision = await asyncio.wait_for(call, 3)
    except McpError as exc:
        assert "cancel" in str(exc).lower(), exc
    else:
        assert not decision["ok"]


async def identities(client, axiom, pinned):
    result = await invoke(client, "solver_info")
    assert result["ok"] and result["status"] == "available", result
    info = json.loads(subprocess.check_output([axiom, "solver-info", "--json"], timeout=30))
    assert result["solver"]["version"] == info["version"]
    assert result["axiom"]["version"] == subprocess.check_output(
        [axiom, "--version"], text=True, timeout=30).split()[1]
    for tool, digest in [("solver", info["sha256"]), ("axiom", sha256(axiom))]:
        assert result[tool]["pinned"] is pinned and result[tool]["sha256"] == digest
        assert (await client.call_tool("solver_info", {tool: "other"})).isError


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


async def extraction(client, root, axiom):
    for name in ("ok.ax", "hole.ax", "multi.ax", "pricing.ax"):
        expected = json.loads(subprocess.check_output([axiom, "extract-holes", root/name], timeout=30))
        reply = await invoke(client, "extract_holes", path=name)
        assert reply["ok"] and reply["status"] == "extracted" and reply["tasks"] == expected, reply
        assert reply["axiom"]["pinned"] and reply["solver"]["pinned"]
        assert str(root) not in str(reply) and "SECRET" not in str(reply)
        if name == "multi.ax":
            tasks = {task["hole_id"]: task for task in reply["tasks"]}
            assert set(tasks) == {"add", "log"}
            assert tasks["add"]["available_helpers"][0]["name"] == "ok__identity"
            assert tasks["log"]["effect_signatures"][0]["effect_name"] == "Audit"
        if name == "pricing.ax":
            assert reply["tasks"][0]["local_bindings"] == [{"name": "subtotal", "type": "Decimal"}]
    for name in ("syntax.ax", "escape.ax", "missing_import.ax"):
        reply = await invoke(client, "extract_holes", path=name)
        assert not reply["ok"] and reply["status"] == "load_error" and not reply.get("tasks")
    assert (await client.call_tool("extract_holes", {"path": "hole.ax", "out_dir": "."})).isError


async def candidates(client, root, axiom):
    # Proving one hole succeeds even with another outstanding in the same module.
    for name, hole, expr, status in [
        ("hole.ax", "body", "1", "proved"), ("hole.ax", "body", "0", "ContractViolation"),
        ("multi.ax", "add", "x", "proved"), ("multi.ax", "add", "0", "ContractViolation"),
        ("multi.ax", "log", "x", "Skipped"), ("hole.ax", "body", "?other", "UnresolvedHole"),
        ("hole.ax", "body", "false", "TypeError"), ("hole.ax", "body", "if true", "ParseError"),
        ("hole.ax", "body", "1 } fn other() -> Int { 0", "ParseError"),
        ("hole.ax", "body", "1 } ensures { true } { 0", "ParseError"),
    ]:
        run = subprocess.run([axiom, "pool", "submit", root/name, "--hole", hole, "--expr", expr,
                              "--strict", "--json"], capture_output=True, timeout=30)
        expected = json.loads(run.stdout)
        result = await invoke(client, "check_candidate", path=name, hole=hole, expr=expr)
        assert result["scope"] == "candidate" and result["hole"] == hole
        assert result["status"] == status and result["ok"] == (run.returncode == 0), result
        assert result["proved"] is expected["proved"] is result["ok"]
        assert result["obligations_checked"] == expected["obligations_checked"]
        assert result["failed_obligations"] == expected.get("failed_obligations", [])
        if status == "Skipped":
            assert result["category"] == "unproved"
        elif not result["ok"]:
            assert result["category"] == "candidate" and result["reason"] and result["repair_hint"]
        if status == "ParseError":
            assert result["syntax"] == expected["syntax"]
    result = await invoke(client, "check_candidate", path="hole.ax", hole="missing", expr="1")
    assert not result["ok"] and result["status"] == "unknown_hole"
    # An existing file contains a valid answer. Passing its path as text cannot read it.
    result = await invoke(client, "check_candidate", path="hole.ax", hole="body",
                          expr=str(root / "answer.txt"))
    assert not result["ok"] and result["status"] == "ParseError", result
    for field in ("axiom", "solver", "unsafe_unverified", "strict", "db", "apply", "contract"):
        assert (await client.call_tool("check_candidate", {**CANDIDATE, field: "override"})).isError


async def explanations(client):
    request = dict(path="limit.ax", hole="calc", expr="x + 1")
    checked = await invoke(client, "check_candidate", **request)
    report = await verify(client, "filled.ax")
    reply = await invoke(client, "explain_failure", **request)
    assert reply["status"] == checked["status"] == report["status"] == "ContractViolation", reply
    assert checked["failed_obligations"] == reply["failed_obligations"]
    expected = {o["id"]: o for o in report["failed_obligations"]}
    assert {item["id"] for item in reply["failures"]} == set(expected)
    models = {}
    for failure in reply["failures"]:
        obligation = expected[failure["id"]]
        assert failure["function_name"] == "limit" and failure["kind"] == obligation["kind"]
        assert failure["counter_example_exact"] == obligation["outcome"]["Failed"]["counter_example_exact"]
        assert failure["repair_hint"]
        models[str(failure["kind"])] = failure["counter_example_exact"]["x"]["value"]
    assert models["Overflow"] == "9223372036854775807" and models["{'EnsuresClause': 0}"] == "0"
    for key in ("solver", "axiom"):
        assert reply[key] == checked[key] and reply[key]["sha256"] == report[key]["sha256"]
    for path, hole, expr, status in [
        ("hole.ax", "body", "if true", "ParseError"), ("hole.ax", "body", "false", "TypeError"),
        ("multi.ax", "add", "Audit.log(x)", "EffectViolation"),
    ]:
        detail = await invoke(client, "explain_failure", path=path, hole=hole, expr=expr)
        assert detail["status"] == status and detail["category"] == "candidate", detail
        failure, = detail["failures"]
        assert failure["counter_example_exact"] is None and failure["id"] is None
        assert failure["kind"] == status and failure["repair_hint"]
    success = await invoke(client, "explain_failure", **CANDIDATE)
    assert success["ok"] and success["category"] == "success" and success["failures"] == []
    for extra in ({"proved": True}, {"status": "proved"}, {"reports": []}, {"solver": "z3"}):
        assert (await client.call_tool("explain_failure", {**request, **extra})).isError


async def source_binding(client, root):
    imported = root / "dependency.ax"
    (root / "binding.ax").write_text('import "dependency.ax" as Lib;\n'
        'fn f() -> Int ensures { result == Lib.value() } { ?body }', encoding="utf8")
    request = {**CANDIDATE, "path": "binding.ax"}
    imported.write_text("fn value() -> Int { 1 }", encoding="utf8")
    first = await invoke(client, "check_candidate", **request)
    repeated = await invoke(client, "explain_failure", **request)
    assert first["ok"] and first["module_hash"] == repeated["module_hash"]
    assert first["expression_sha256"] == repeated["expression_sha256"] == hashlib.sha256(b"1").hexdigest()
    imported.write_text("fn value() -> Int { 2 }", encoding="utf8")
    stale = await invoke(client, "explain_failure", **request)
    assert stale["module_hash"] != first["module_hash"] and stale["status"] == "ContractViolation"
    assert (await client.call_tool("explain_failure", {**request, "module_hash": first["module_hash"]})).isError


async def check_pins(root, axiom, tmp):
    # Even a matching hash for a launcher cannot identify the solver it runs.
    shim = tmp / "Chocolatey" / "BIN" / "Z3.exe"
    shim.parent.mkdir(parents=True)
    shim.write_bytes(b"launcher")
    for flags, env in [(["--solver", str(shim), "--pin-solver-sha256", sha256(shim)], None), ([], shim)]:
        async with connect(root, axiom, *flags, solver_env=env) as (client, _):
            await unavailable(client, "solver_is_chocolatey_shim")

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
            await unavailable(client, f"{flag}_pin_mismatch")

    # Keep the installed tools intact. Only change the test copy between requests.
    copy = tmp / axiom.name
    shutil.copy2(axiom, copy)
    async with connect(root, copy, *pins) as (client, _):
        await identities(client, copy, pinned=True)
        await extraction(client, root, copy)
        await candidates(client, root, copy)
        await explanations(client)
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
        await unavailable(client, "axiom_pin_mismatch")
    async with connect(root, tmp / "missing", *pins) as (client, _):
        await unavailable(client, "axiom_unavailable")


async def incomplete_reports(root, tmp):
    # Exercise an incomplete CLI response through the same SDK transport.
    fixture = tmp / "fixture.rs"
    exe = tmp / ("fixture.exe" if os.name == "nt" else "fixture")
    solver = tmp / "fixture.solver"
    solver.write_bytes(b"fixture solver")
    identity = dict(available=True, backend="Z3", version="fixture", path=str(solver), sha256=sha256(solver))
    fixture.write_text(r"""
fn main() {
    if std::env::args().nth(1).unwrap() == "solver-info" {
        println!("{}",r#"IDENTITY"#);
    } else if std::env::args().nth(1).unwrap() == "--version" {
        if std::path::Path::new("replace").exists() {
            std::fs::write(std::env::var("AXIOM_Z3_PATH").unwrap(), "changed").unwrap();
        }
        println!("axiom 1.0.0");
    } else if std::env::args().nth(2).unwrap() == "status" {
        println!("{}", r##"SNAPSHOT"##);
    } else if std::env::args().nth(1).unwrap() == "pool" {
        let expr = std::env::args().last().unwrap();
        let reply = std::fs::read_to_string(&expr).unwrap();
        if reply == "pause" {
            std::fs::write("started", &expr).unwrap();
            std::thread::sleep(std::time::Duration::from_secs(20));
        }
        if reply.starts_with("drift") {
            std::fs::write(std::env::var("AXIOM_Z3_PATH").unwrap(), "changed").unwrap();
        }
        println!("{}", reply.trim_start_matches("drift").trim_start_matches("reject"));
        if reply.starts_with("reject") { std::process::exit(1) }
    } else {
        let source = std::env::args().nth(2).unwrap();
        if source.ends_with("changed.ax") {
            std::fs::write(std::env::var("AXIOM_Z3_PATH").unwrap(), "changed").unwrap();
        }
        println!("{}",std::fs::read_to_string(source).unwrap());
    }
}
""".replace("IDENTITY", json.dumps(identity)).replace("SNAPSHOT", json.dumps({
        "policy": "StrictProved", "total_tasks": 1, "pending_holes": 1,
        "tasks": [dict(hole_id="body", status="UNRESOLVED", envelope=dict(
            target_function="f", target_hole_id="body", base_root_hash="#mod_" + "1"*64))]
    })), encoding="utf8")
    subprocess.run(["rustc",fixture,"-o",exe],check=True,timeout=30,cwd=tmp)
    row = dict(status="Proved", has_contracts=True, function_name="f", diagnosis="test",
               solver_version="fixture", solver_path=str(solver), solver_sha256=identity["sha256"],
               obligations_checked=1, obligations=[dict(id="f::ensures_0",kind={"EnsuresClause":0},
                                                       outcome="Proved",description="test")])
    async with connect(root, exe, "--solver", str(solver), "--pin-axiom-sha256", sha256(exe),
                       "--pin-solver-sha256", identity["sha256"]) as (client, writer):
        task = dict(hole_id="body", target_function="f", parameters=[], return_type="Int",
                    allowed_effects=[], contracts={"requires": [], "ensures": ["result == 1"]})
        task["$schema"] = "https://axiom-lang.org/schemas/hole-task.json"
        (root / "pool.ax").write_text(json.dumps([task]), encoding="utf8")
        marker = tmp / "started"
        await cancel(client, writer, "check_candidate",
                     dict(path="pool.ax", hole="body", expr="pause"), started=marker)
        async with asyncio.timeout(5):
            while Path(marker.read_text("utf8")).parent.exists():
                await asyncio.sleep(0.02)
        proved = dict(hole="body", status="ACCEPTED", proved=True, solver="Z3", solver_version="fixture",
                      obligations_checked=1, upgraded_to_verified=False, cas_events=[],
                      counter_example=None, reason=None, conflict_report=None)
        # A SAT result for one obligation can coincide with a timeout while
        # the solver isolates a different one. Neither tool may blame the
        # candidate for an incomplete batch or suggest a repair for a timeout.
        witness = dict(row["obligations"][0], outcome={"Failed": {
            "counter_example": {}, "counter_example_exact": {}}})
        stalled = dict(id="f::safety_0", kind="Overflow", description="test",
                       outcome={"Unknown": "timeout"})
        mixed = dict(proved, status="REJECTED", proved=False, solver=None, solver_version=None,
                     obligations_checked=None, counter_example="", counter_example_exact={},
                     reason="SMT counterexample found violating contract",
                     failed_obligations=[witness, stalled])
        for tool in ("check_candidate", "explain_failure"):
            result = await invoke(client, tool, path="pool.ax", hole="body",
                                  expr="reject" + json.dumps(mixed))
            assert result["category"] == "infrastructure" and result["status"] == "timeout", result
            assert not result["ok"] and not result["proved"] and not result["failures"]
            assert not result["failed_obligations"] and not result.get("repair_hint")
        for reason, expected in [("solver error: z3 persistent worker timed out", "timeout"),
                                 ("unknown", "incomplete")]:
            ambiguous = dict(mixed, failed_obligations=[dict(stalled, outcome={"Unknown": reason}), witness])
            result = await invoke(client, "explain_failure", path="pool.ax", hole="body",
                                  expr="reject" + json.dumps(ambiguous))
            assert result["status"] == expected and result["category"] == "infrastructure", result
            assert not result["failures"] and not result["failed_obligations"]
        timed_out = dict(proved, status="UNKNOWN", proved=False, solver=None, solver_version=None,
                         obligations_checked=None, reason="solver unknown: timeout")
        result = await invoke(client, "explain_failure", path="pool.ax", hole="body",
                              expr="reject" + json.dumps(timed_out))
        assert result["status"] == "timeout" and result["category"] == "infrastructure", result
        for changes in (dict(hole="other"), dict(status="UNKNOWN"), dict(status="PROVISIONAL"),
                        dict(status="SKIPPED"), dict(proved=1), dict(obligations_checked=True),
                        dict(obligations_checked=0), dict(solver_version="wrong"), dict(reason="error"),
                        dict(counter_example_exact={}), dict(cas_events=[{}]), dict(failed_obligations=[{}])):
            result = await invoke(client, "check_candidate", path="pool.ax", hole="body",
                                  expr=json.dumps(dict(proved, **changes)))
            assert result["category"] == "infrastructure" and not result["ok"], result
        for payload in ('{', json.dumps({k: v for k, v in proved.items() if k != "cas_events"}),
                        json.dumps(proved).replace('"proved": true', '"proved": false, "proved": true'),
                        'reject' + json.dumps(dict(proved, proved=False, status="REJECTED",
                                                    reason="invalid", failed_obligations=[{}]))):
            for tool in ("check_candidate", "explain_failure"):
                result = await invoke(client, tool, path="pool.ax", hole="body", expr=payload)
                assert result["category"] == "infrastructure" and not result["ok"] and not result["failures"]
        for status in ("PROVISIONAL", "UNKNOWN", "SKIPPED"):
            payload = dict(proved, status=status, reason="no proof", proved=False,
                           solver=None, solver_version=None, obligations_checked=None)
            result = await invoke(client, "check_candidate", path="pool.ax", hole="body",
                                  expr="reject" + json.dumps(payload))
            assert result["category"] == "unproved" and not result["ok"], result
        result = await invoke(client, "check_candidate", path="pool.ax", hole="body",
                              expr="drift" + json.dumps(proved))
        assert not result["ok"] and result["status"] == "solver_pin_mismatch", result
        solver.write_bytes(b"fixture solver")
        for payload in ("[", "{}", "[{}]", json.dumps([dict(task, local_bindings=[{}])]),
                        json.dumps([dict(task, source="SECRET")])):
            (root / "partial.ax").write_text(payload, encoding="utf8")
            result = await invoke(client, "extract_holes", path="partial.ax")
            assert result["status"] == "incomplete" and not result.get("tasks"), result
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
        solver.write_bytes(b"fixture solver")
        (tmp / "replace").touch()
        result = await invoke(client, "solver_info")
        assert not result["ok"] and result["status"] == "solver_pin_mismatch", result


def fixtures(root):
    limit = """fn limit(x: Int) -> Int
        requires { x == 0 || x == 9223372036854775807 }
        ensures { (x == 0) => (result == 0) } { ?calc }"""
    sources = {
        "limit.ax": limit,
        "filled.ax": limit.replace("?calc", "x + 1"),
        "ok.ax": "fn identity(x: Int) -> Int ensures { result == x } { x }",
        "import.ax": 'import "ok.ax" as Lib;\nfn use_it() -> Int ensures { result == 1 } { Lib.identity(1) }',
        "bad.ax": "fn wrong() -> Int ensures { result == 1 } { 0 }",
        "hole.ax": "fn hole() -> Int ensures { result == 1 } { ?body }",
        "answer.txt": "1",
        "multi.ax": '''import "ok.ax" as Lib;
            effect Audit { fn log(x: Int): Int }
            fn add(x: Int) -> Int ensures { result == Lib.identity(x) } { ?add }
            fn log(x: Int) -> Int with [Audit] { ?log }
            // SECRET outside the task''',
        "pricing.ax": (Path(__file__).resolve().parents[2] /
            "examples/benchmark_hole_eval/tasks/t02_mid_block_pricing.ax").read_text("utf8"),
        "syntax.ax": "fn invalid(",
        "missing_import.ax": 'import "missing.ax";',
        "type.ax": "fn bad() -> Int ensures { result == 1 } { false }",
        "escape.ax": 'import "../outside.ax";\nfn foo() -> Int { 42 }',
        "empty.ax": "// incomplete\n",
        ".axiom/astdb.json": '{"sentinel":1}',
        "proof.cert.json": '{"sentinel":2}',
    }
    for name, data in sources.items():
        (root/name).parent.mkdir(exist_ok=True)
        (root/name).write_text(data, encoding="utf8")
    return sources


async def smoke(axiom, tmp):
    await discovery_compatibility()
    root = tmp / "workspace"
    root.mkdir()
    sources = fixtures(root)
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
        await identities(client, axiom, pinned=False)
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
        for name, data in REQUESTS.items():
            if "path" in data:
                for path in denied:
                    assert not (await invoke(client, name, **dict(data, path=path)))["ok"]
        assert not (await verify(client, "empty.ax"))["ok"]
        for tool, data in [("run", {}), ("verify", {"path": "ok.ax", "unsafe_unverified": True})]:
            assert (await client.call_tool(tool, data)).isError
        for name, data in REQUESTS.items():
            await cancel(client, writer, name, data)
        assert (await verify(client, "ok.ax"))["ok"]
    async with connect(root, axiom, "--timeout", "0.001") as (client, _):
        await unavailable(client, "timeout")
    async with connect(root, axiom, "--solver", str(tmp/"missing")) as (client, _):
        await unavailable(client, "solver_unavailable")
    await check_pins(root, axiom, tmp)
    assert snapshot() == before
    async with connect(root, axiom) as (client, _):
        await source_binding(client, root)
    await incomplete_reports(root, tmp)
    print("MCP stdio verification, toolchain pins, integrity, boundaries and workspace snapshot OK")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--axiom", type=Path, required=True)
    with tempfile.TemporaryDirectory() as tmp:
        asyncio.run(smoke(p.parse_args().axiom.resolve(strict=True), Path(tmp)))
