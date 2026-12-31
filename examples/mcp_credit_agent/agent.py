"""External stdio MCP client for the capped-credit repair exercise."""
import argparse
import asyncio
import itertools
import json
from pathlib import Path
import sys
import tempfile

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client

from toolchain import CALLER, TASK, Refused, Toolchain, source_digest, write_source

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools/mcp_verify"))
from discovery import require_tools


FIELDS = ("balance", "amount", "cap")
CREDIT = "capped_credit__capped_credit"


def programs():
    """Enumerate expressions and their local semantics without executing source."""
    leaves = {"balance + amount": lambda b, a, c: b + a}
    for i, field in enumerate(FIELDS):
        leaves[field] = lambda *args, i=i: args[i]
    yield from leaves.items()
    for i, j, k in itertools.permutations(range(3)):
        guard = f"{FIELDS[i]} > {FIELDS[j]} - {FIELDS[k]}"
        for yes, no in itertools.permutations(leaves, 2):
            def evaluate(*args, i=i, j=j, k=k, yes=yes, no=no):
                branch = yes if args[i] > args[j] - args[k] else no
                return leaves[branch](*args)
            yield f"if {guard} {{ {yes} }} else {{ {no} }}", evaluate


def propose(witnesses):
    for pruned, (source, evaluate) in enumerate(programs()):
        if all(evaluate(b, a, c) == min(b + a, c) for b, a, c in witnesses):
            return source, pruned
    raise Refused("search_exhausted")


def learn(failed):
    for item in failed:
        exact = item["counter_example_exact"]
        if any(exact.get(f, {}).get("kind") != "Int" for f in FIELDS):
            continue
        b, a, c = (int(exact[f]["value"]) for f in FIELDS)
        if 0 <= b <= c < 2**63 and 0 <= a < 2**63:
            yield b, a, c


async def verify(client, chain):
    reply = await client.call_tool("verify", {"path": "demo.ax"})
    data = reply.structuredContent
    if reply.isError or not isinstance(data, dict):
        raise Refused("invalid_mcp_reply")
    for key, expected in chain.pins.items():
        info = data.get(key) or {}
        if info.get("pinned") is not True or info.get("sha256") != expected:
            raise Refused("unconfirmed_toolchain")
    rows = data["reports"]
    if data["ok"] is True:
        if (data["status"] != "proved" or data["failed_obligations"]
                or sorted(r["function_name"] for r in rows) != sorted([CREDIT, "deposit"])
                or any(r["status"] != "Proved" for r in rows)):
            raise Refused("incomplete_proof")
        return "proved", []
    if data["ok"] is not False or data["status"] == "proved":
        raise Refused("inconsistent_verdict")
    # Each witness stays attached to the failing callee obligation. A caller
    # failure can refer to another model entirely.
    failed = []
    for ob in data["failed_obligations"]:
        outcome = ob["outcome"]
        if (ob["id"].startswith(CREDIT + "::") and isinstance(outcome, dict)
                and "Failed" in outcome):
            failed.append(dict(id=ob["id"], kind=ob["kind"],
                               counter_example_exact=outcome["Failed"].get("counter_example_exact", {})))
    return data["status"], failed


async def run(args, chain, workspace):
    template = TASK.read_text("utf8")
    write_source(workspace / "demo.ax", CALLER.read_text("utf8"))
    provided = args.candidate.read_text("utf8").strip() if args.candidate else None
    mode = "external_expression" if args.candidate else "offline_search"
    log = dict(mode=mode, pins=chain.pins, rounds=[])
    observations = set()
    server = StdioServerParameters(command=sys.executable, args=chain.server_args(workspace))
    async with stdio_client(server) as streams, ClientSession(*streams) as client:
        await client.initialize()
        try:
            await require_tools(client, "verify")
        except ValueError as exc:
            raise Refused("unexpected_tool") from exc
        for _ in range(args.max_rounds):
            expr, pruned = (provided, 0) if provided is not None else propose(observations)
            if not expr or len(expr) > 2048:
                raise Refused("invalid_expression_size")
            write_source(workspace / "capped_credit.ax", template.replace("?credit", expr))
            snapshot = source_digest(workspace)
            status, failed = await verify(client, chain)
            if snapshot != source_digest(workspace):
                raise Refused("source_changed")
            log["rounds"].append(dict(expression=expr, source_sha256=snapshot, status=status,
                                      failed_obligations=failed, pruned=pruned))
            if status != "ContractViolation" or provided is not None:
                break
            previous = len(observations)
            observations.update(learn(failed))
            if len(observations) == previous:
                break
    chain.check()
    return log


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lock", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--candidate", type=Path, help="Check one expression from an existing agent")
    parser.add_argument("--max-rounds", type=int, choices=range(1, 17), default=8)
    args = parser.parse_args()
    try:
        chain = Toolchain(args.lock)
        with tempfile.TemporaryDirectory() as work:
            result = asyncio.run(asyncio.wait_for(run(args, chain, Path(work)), 120))
        with args.out.open("x", encoding="utf8") as out:
            json.dump(result, out, indent=2)
        print(json.dumps(result))
        return int(result["rounds"][-1]["status"] != "proved")
    except Refused as error:
        status = str(error)
    except Exception as error:
        status = type(error).__name__
    print(json.dumps(dict(status=status)))
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
