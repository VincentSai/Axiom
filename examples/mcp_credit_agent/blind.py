"""Run a blind Agent against one isolated public HoleTask over MCP."""
import argparse
import asyncio
from contextlib import asynccontextmanager
import hashlib
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import uuid

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client

from host import CASES, accept
from toolchain import CALLER, HERE, SERVER, Refused, Toolchain, digest, write_source

sys.path.insert(0, str(SERVER.parent))
from discovery import require_tools


@asynccontextmanager
async def agent_session(program):
    node = shutil.which("node")
    if not node:
        raise Refused("node_unavailable")
    with tempfile.TemporaryDirectory() as empty:
        child = await asyncio.create_subprocess_exec(
            node, "--permission", "--no-addons", "--disallow-code-generation-from-strings",
            "--max-old-space-size=64", "-e", (HERE / "agent_runner.cjs").read_text("utf8"),
            cwd=empty, env={k: os.environ[k] for k in ("SystemRoot", "WINDIR") if k in os.environ},
            stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.DEVNULL, limit=150000)
        try:
            child.stdin.write(json.dumps(program).encode() + b"\n")

            async def step(message):
                child.stdin.write(json.dumps(message).encode() + b"\n")
                await child.stdin.drain()
                line = await asyncio.wait_for(child.stdout.readline(), 10)
                if not line:
                    raise Refused("agent_unavailable")
                return json.loads(line)

            yield step
        finally:
            if child.returncode is None:
                child.kill()
            await child.wait()


async def checked(client, chain, name, arguments):
    reply = await client.call_tool(name, arguments)
    data = reply.structuredContent
    if reply.isError or not isinstance(data, dict):
        raise Refused("invalid_mcp_reply")
    # Infrastructure failures can arrive without pins. Keep only known reason codes.
    if (data.get("category") == "infrastructure"
            and data.get("status") in ("timeout", "axiom_pin_mismatch", "solver_pin_mismatch")):
        raise Refused(data["status"])
    for key, pin in chain.pins.items():
        identity = data.get(key) or {}
        if identity.get("pinned") is not True or identity.get("sha256") != pin:
            raise Refused("unconfirmed_toolchain")
    return data


async def attempt(chain, trace, program, public):
    task_path = public / "task.ax"
    case = CASES[trace["case"]]
    template = case.source.read_text("utf8")
    write_source(task_path, template)
    trace["task_sha256"] = digest(task_path)
    server = StdioServerParameters(command=sys.executable, args=chain.server_args(public))
    async with (stdio_client(server) as streams, ClientSession(*streams) as client,
                agent_session(program) as step):
        await client.initialize()
        await require_tools(client, "extract_holes", "check_candidate")
        if await step({}) != {"tool": "extract_holes"}:
            raise Refused("unexpected_tool")
        result = await checked(client, chain, "extract_holes", {"path": task_path.name})
        if (result.get("ok") is not True or result.get("status") != "extracted"
                or len(result["tasks"]) != 1 or result["tasks"][0]["hole_id"] != case.hole):
            raise Refused("invalid_task")
        task = result["tasks"][0]
        for _ in range(trace["max_rounds"]):
            trace["calls"] += 1
            public_keys = ("expression", "status", "failed_obligations", "syntax", "repair_hint")
            history = [{k: r[k] for k in public_keys} for r in trace["rounds"]]
            request = await step(dict(task=task, rounds=history))
            if (not isinstance(request, dict) or set(request) != {"tool", "expr"}
                    or request["tool"] != "check_candidate"):
                raise Refused("unexpected_tool")
            expr = request["expr"]
            if not isinstance(expr, str) or not 0 < len(expr.strip()) <= (2048 if trace["case"] == "credit" else 32768):
                raise Refused("invalid_expression")
            expr = expr.strip()
            # Keep the submission even if the MCP call or reply validation fails.
            with tempfile.TemporaryDirectory() as work:
                root = Path(work)
                source = template.replace("?" + case.hole, expr)
                if trace["case"] == "credit":
                    write_source(root / "capped_credit.ax", source)
                    write_source(root / "demo.ax", CALLER.read_text("utf8"))
                else:
                    write_source(root / "candidate.ax", source)
                candidate = dict(expression=expr, source_sha256=case.fingerprint(root))
            trace["pending_candidate"] = candidate
            reply = await checked(client, chain, "check_candidate",
                                  dict(path=task_path.name, hole=task["hole_id"], expr=expr))
            if (digest(task_path) != trace["task_sha256"] or reply.get("scope") != "candidate"
                    or reply.get("hole") != task["hole_id"]
                    or reply.get("expression_sha256") != hashlib.sha256(expr.encode()).hexdigest()
                    or not reply.get("module_hash")
                    or trace.setdefault("module_hash", reply["module_hash"]) != reply["module_hash"]):
                raise Refused("invalid_candidate_reply")
            status = reply["status"]
            proved = status == "proved"
            if (reply["ok"] is not proved or reply["proved"] is not proved
                    or (reply["category"] == "success") != proved
                    or reply["category"] not in ("success", "candidate", "unproved")
                    or not isinstance(reply["failed_obligations"], list)
                    or (proved and reply["failed_obligations"])):
                raise Refused("inconsistent_result")
            trace["rounds"].append(dict(candidate, status=status, category=reply["category"],
                                        repair_hint=reply.get("repair_hint"), syntax=reply.get("syntax"),
                                        failed_obligations=reply["failed_obligations"]))
            del trace["pending_candidate"]
            if proved:
                return "proved"
            if reply["category"] == "unproved":
                return "unproved"
        return "call_budget_exhausted"


async def run(chain, trace, program):
    trace["stop_reason"] = "interrupted"
    try:
        with tempfile.TemporaryDirectory() as path:
            stop = await asyncio.wait_for(attempt(chain, trace, program, Path(path)), 180)
        if stop == "proved":
            with tempfile.TemporaryDirectory() as work:
                trace["host"] = accept(chain, trace, Path(work), trace["case"])
            stop = "accepted"
    except Exception as error:
        # AnyIO may wrap protocol refusals in nested task groups. Keep the
        # reason code but never copy arbitrary stderr or local paths.
        while isinstance(error, ExceptionGroup) and len(error.exceptions) == 1:
            error = error.exceptions[0]
        reason = str(error) if isinstance(error, Refused) else type(error).__name__
        stop = "host_rejected" if reason in (
            "no_matching_proof", "invalid_candidate", "source_mismatch", "oracle_rejected"
        ) else "infrastructure_error"
        trace["failure"] = reason
    trace["stop_reason"] = stop
    return trace


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--case", choices=[*CASES, "all"], default="credit")
    parser.add_argument("--max-rounds", type=int, choices=range(1, 17), default=4)
    parser.add_argument("--agent", type=Path, help="Offline JavaScript Agent defining step(message)")
    parser.add_argument("--lock", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    names = list(CASES) if args.case == "all" else [args.case]
    config = dict(mode="external_agent" if args.agent else "offline_synthesis",
                  agent_sha256=None, max_rounds=args.max_rounds, pins=dict(axiom=None, solver=None),
                  total_tokens=None if args.agent else 0, cost_usd=None if args.agent else 0)
    cases = [dict(config, case=name, calls=0, rounds=[], stop_reason="not_run") for name in names]
    document = dict(schema_version=1, run_id=uuid.uuid4().hex, cases=cases)
    with args.out.open("x", encoding="utf8") as out:
        try:
            program = (args.agent or HERE / "offline_agent.js").read_text("utf8")
            for trace in cases:
                trace["agent_sha256"] = hashlib.sha256(program.encode()).hexdigest()
            chain = Toolchain(args.lock)
        except (Refused, OSError, KeyError, TypeError, ValueError) as error:
            reason = str(error) if isinstance(error, Refused) else type(error).__name__
            for trace in cases:
                trace.update(stop_reason="infrastructure_error", failure=reason)
            json.dump(document, out, indent=2)
            print(f"Cannot start blind run ({reason})", file=sys.stderr)
            return 1
        for trace in cases:
            trace["pins"] = chain.pins
        for trace in cases:
            try:
                asyncio.run(run(chain, trace, program))
            finally:
                out.seek(0)
                json.dump(document, out, indent=2)
                out.truncate()
                out.flush()
            print(trace["case"], trace["stop_reason"], trace.get("failure", ""))
    return int(any(t["stop_reason"] != "accepted" for t in cases))


if __name__ == "__main__":
    raise SystemExit(main())
