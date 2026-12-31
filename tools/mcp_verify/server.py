"""Local stdio MCP server. Only the operator selects paths and limits."""
import argparse
import asyncio
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

import anyio
from jsonschema import Draft202012Validator
from mcp import types
from mcp.server import Server
from mcp.server.stdio import stdio_server


def parse_pin(text):
    if not re.fullmatch("[a-fA-F0-9]{64}", text):
        raise argparse.ArgumentTypeError("expected 64 hexadecimal SHA-256 digits")
    return text.lower()


class ToolError(Exception):
    """A request failed without a trustworthy verification result."""


def record(fields, **optional):
    return {"type": "object", "properties": {**fields, **optional},
            "required": list(fields), "additionalProperties": False}


def array(items):
    return {"type": "array", "items": items}


# Accept the v3 wire format only. Never forward unknown CLI fields (for
# example, a file name, full source or answer accidentally added upstream).
TEXT = {"type": "string", "minLength": 1}
STRINGS = array(TEXT)
PARAMETERS = array(record({"name": TEXT, "type": TEXT}))
TASKS = Draft202012Validator(array(record({
    "$schema": {"const": "https://axiom-lang.org/schemas/hole-task.json"},
    "hole_id": TEXT, "target_function": TEXT, "parameters": PARAMETERS,
    "return_type": TEXT, "allowed_effects": STRINGS,
    "contracts": record({"requires": STRINGS, "ensures": STRINGS}),
}, type_invariants=array(record({"type_name": TEXT, "invariants": STRINGS})),
    ghost_helpers=array(record({"name": TEXT, "signature": TEXT, "body": TEXT})),
    type_definitions=array(record({"name": TEXT, "kind": TEXT, "definition": TEXT})),
    effect_signatures=array(record({"effect_name": TEXT, "operations": STRINGS})),
    available_helpers=array(record({"name": TEXT, "signature": TEXT,
                                    "requires": STRINGS, "ensures": STRINGS})),
    local_bindings=PARAMETERS, doc_comment=TEXT)))


def checked_digest(tool, path, pin):
    try:
        if not path.is_file():
            raise ToolError(f"{tool}_unavailable")
        # An explicit AXIOM_Z3_PATH bypasses the CLI's Chocolatey shim resolver.
        if (tool == "solver" and path.name.casefold() in ("z3", "z3.exe")
                and path.parent.name.casefold() == "bin"
                and path.parent.parent.name.casefold() == "chocolatey"):
            raise ToolError("solver_is_chocolatey_shim")
        with path.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
    except OSError as exc:
        raise ToolError(f"{tool}_unavailable") from exc
    if pin is not None and digest != pin:
        raise ToolError(f"{tool}_pin_mismatch")
    return digest


def entry(root, name):
    relative = Path(name)
    if (relative.anchor or ":" in name or ".." in relative.parts or
            relative.suffix != ".ax" or "\0" in name):
        return None
    try:
        resolved = (root / relative).resolve(strict=True)
        if resolved.is_relative_to(root) and resolved.is_file() and resolved.suffix == ".ax":
            return resolved
    except (ValueError, OSError, RuntimeError):
        pass
    return None


def unique_object(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ToolError("incomplete")
    return obj


async def command(cli, env, *args):
    with anyio.CancelScope(shield=True):
        child = await asyncio.create_subprocess_exec(
            cli, *args, env=env, cwd=cli.parent, stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    try:
        data, _ = await child.communicate()
        if args[0] == "--version":
            return child.returncode, data.decode().strip()
        if child.returncode == 1 and args[0] == "extract-holes" and not data:
            raise ToolError("load_error")
        return child.returncode, json.loads(data, object_pairs_hook=unique_object)
    finally:
        if child.returncode is None:
            with anyio.CancelScope(shield=True):
                try:
                    child.kill()
                except ProcessLookupError:
                    pass
                await child.communicate()


def failure(status, solver=None):
    return dict(ok=False, status=status, reports=[], failed_obligations=[], solver=solver,
                category="infrastructure", proved=False, failures=[])


def decision(code, rows, solver):
    if not isinstance(rows, list) or not rows:
        return failure("incomplete", solver)
    failed, errors = [], []
    proved = 0
    for row in rows:
        if (not isinstance(row, dict) or not isinstance(row.get("status"), str)
                or not isinstance(row.get("diagnosis"), str) or not row["diagnosis"]
                or type(row.get("has_contracts")) is not bool):
            return failure("incomplete", solver)
        status = row["status"]
        obligations = row.get("obligations", [])
        if not isinstance(obligations, list) or any(
                not isinstance(o, dict) or not isinstance(o.get("id"), str) or not o["id"]
                or not o.get("kind") or not o.get("description") or "outcome" not in o
                for o in obligations):
            return failure("incomplete", solver)
        failed.extend(o for o in obligations if o["outcome"] != "Proved")
        if status == "Proved":
            checked = row.get("obligations_checked")
            name = row.get("function_name")
            # The CLI reports the precondition checks separately from the
            # combined query's obligation count.
            ids = {ob["id"] for ob in obligations}
            preliminary = {f"{name}::requires_sat", f"{name}::requires_wf"}
            if (not isinstance(name, str) or not name or not row["has_contracts"]
                    or row.get("solver_version") != solver["version"]
                    or row.get("solver_sha256") != solver["sha256"]
                    or row.get("solver_path") != solver["path"]
                    or type(checked) is not int or checked <= 0
                    or len(ids) != len(obligations) or len(ids - preliminary) != checked
                    or any(o["outcome"] != "Proved" or not o["id"].startswith(name + "::")
                           for o in obligations)):
                return failure("incomplete", solver)
            proved += 1
        elif status == "Skipped" and not row.get("function_name"):
            return failure("incomplete", solver)
        elif status != "Skipped" or row["has_contracts"]:
            errors.append(status)
    if errors:
        return dict(ok=False, status=errors[0], reports=rows, failed_obligations=failed, solver=solver)
    if code != 0 or failed:
        return failure("incomplete", solver)
    return dict(ok=True, status="proved" if proved == len(rows) else "strict_pass_with_skips",
                reports=rows, failed_obligations=[], solver=solver)


ERROR_STATUS = {
    "parse_error": "ParseError", "type_error": "TypeError",
    "effect_violation": "EffectViolation", "candidate_contains_hole": "UnresolvedHole",
}
HINTS = {
    "ParseError": "Check the expression delimiters and separators at the reported position.",
    "TypeError": "Use the declared types of the parameters and local bindings at this hole.",
    "EffectViolation": "Remove the undeclared effect call and use the values already in scope.",
    "UnresolvedHole": "Replace each placeholder with a closed expression.",
    "ContractViolation": "Replay each failed obligation with its own inputs and correct the expression.",
    "Overflow": "Guard the arithmetic before evaluating it. Compare against the remaining range first.",
    "EnsuresClause": "Trace this postcondition on its counterexample and correct the branch producing the result.",
    "TypeInvariant": "Construct a value that satisfies each declared field invariant.",
    "DivByZero": "Guard the divisor before evaluating the division.",
    "IndexOutOfBounds": "Check both index bounds before evaluating the lookup.",
    "DecimalScale": "Keep the arithmetic in Decimal and check the fixed-point scale.",
}


EXACT = {"type": "object", "additionalProperties": {"oneOf": [
    record({"kind": {"enum": ["Int", "DecimalMicros"]},
            "value": {"type": "string", "pattern": "^-?[0-9]+$"}}),
    record({"kind": {"const": "Real"}, "value": TEXT}),
    record({"kind": {"const": "Bool"}, "value": {"type": "boolean"}}),
    record({"kind": {"const": "Approximate"}, "value": {"type": "number"}}),
    record({"kind": {"const": "Unavailable"}}),
]}}
NATURAL = {"type": "integer", "minimum": 0}
FAILED = record({
    "id": {"type": "string", "pattern": "^[A-Za-z0-9_]+::[A-Za-z0-9_]+$"},
    "description": TEXT,
    "kind": {"oneOf": [
        {"enum": ["Overflow", "DivByZero", "IndexOutOfBounds", "DecimalScale",
                  "RequiresWellFormedness", "PreconditionSatisfiability"]},
        record({"EnsuresClause": NATURAL}), record({"TypeInvariant": TEXT}),
    ]},
    "outcome": {"oneOf": [
        record({"Failed": record({"counter_example": {"type": "object"},
                                  "counter_example_exact": EXACT})}),
        record({"Unknown": TEXT}),
    ]},
})
POOL_RESULT = Draft202012Validator(record({
    "hole": TEXT, "status": TEXT, "proved": {"type": "boolean"},
    "solver": {"type": ["string", "null"]}, "solver_version": {"type": ["string", "null"]},
    "obligations_checked": {"type": ["integer", "null"], "minimum": 0},
    "counter_example": {"type": ["string", "null"]}, "reason": {"type": ["string", "null"]},
    "upgraded_to_verified": {"const": False}, "conflict_report": {"type": "null"},
    "cas_events": array(record({"CascadeVerificationFailed": record({
        "failed_functions": STRINGS, "reasons": STRINGS})})),
}, failed_obligations=array(FAILED), counter_example_exact=EXACT, error_kind=TEXT, repair_hint=TEXT,
    syntax=record({"kind": TEXT, "structure": TEXT, "line": NATURAL, "column": NATURAL,
                   "context": {"type": "string"}, "position": NATURAL, "site_id": TEXT})))


def candidate_decision(code, row, hole, solver):
    if not POOL_RESULT.is_valid(row) or row["hole"] != hole:
        return failure("incomplete")
    status = row["status"]
    failed = row.get("failed_obligations", [])
    checked = row["obligations_checked"]
    if len({item["id"] for item in failed}) != len(failed):
        return failure("incomplete")
    if status == "ACCEPTED":
        if (code or not row["proved"] or failed or type(checked) is not int or checked <= 0
                or row["solver_version"] != solver["version"] or not row["solver"]
                or row["solver"] != solver.get("backend") or row["cas_events"]
                or row["reason"] is not None or row["counter_example"] is not None
                or {"counter_example_exact", "error_kind", "syntax", "repair_hint"} & row.keys()):
            return failure("incomplete")
        category, status = "success", "proved"
    elif (code == 1 and not row["proved"] and row["reason"]
          and row["solver"] is None and row["solver_version"] is None):
        # The pool can report REJECTED after finding a counterexample even
        # when individual solver queries in the same batch did not finish.
        unknown = [o["outcome"]["Unknown"] for o in failed if "Unknown" in o["outcome"]]
        if status == "UNKNOWN":
            unknown.append(row["reason"])
        if any(re.search(r"\b(?:timeout|timed out)\b", reason, re.I) for reason in unknown):
            return failure("timeout")
        if (status == "REJECTED" and row.get("error_kind") in ERROR_STATUS and not failed
                and row["counter_example"] is None and "counter_example_exact" not in row
                and (row["error_kind"] == "parse_error") == ("syntax" in row)):
            category, status = "candidate", ERROR_STATUS[row["error_kind"]]
        elif (status == "REJECTED" and "error_kind" not in row and "counter_example_exact" in row
              and row["counter_example"] is not None and failed and not unknown):
            category, status = "candidate", "ContractViolation"
        elif status in ("PROVISIONAL", "UNKNOWN", "SKIPPED"):
            category = "unproved"
            status = "Sampled" if status == "PROVISIONAL" else status.title()
        elif status == "REJECTED" and row["reason"].startswith("vacuous contract:"):
            category, status = "unproved", "VacuousContract"
        else:
            return failure("incomplete")
    else:
        return failure("incomplete")
    return dict(ok=row["proved"], proved=row["proved"], category=category, scope="candidate",
                status=status, hole=hole, obligations_checked=checked, failed_obligations=failed,
                counter_example_exact=row.get("counter_example_exact"), reason=row.get("reason"),
                syntax=row.get("syntax"), repair_hint=row.get("repair_hint") or HINTS.get(status))


async def pool_root(run, source, task, *db_args):
    code, status = await run("pool", "status", source, "--strict", "--json", *db_args)
    if (code or not isinstance(status, dict) or status.get("policy") != "StrictProved"
            or not isinstance(status.get("tasks"), list)
            or status.get("pending_holes") != len(status["tasks"])
            or status.get("total_tasks") != len(status["tasks"])):
        raise ToolError("incomplete")
    matches = [row for row in status["tasks"] if isinstance(row, dict)
               and row.get("hole_id") == task["hole_id"] and row.get("status") == "UNRESOLVED"]
    if len(matches) != 1 or not isinstance(matches[0].get("envelope"), dict):
        raise ToolError("incomplete")
    envelope = matches[0]["envelope"]
    if (envelope.get("target_function") != task["target_function"]
            or envelope.get("target_hole_id") != task["hole_id"]
            or not re.fullmatch("#mod_[0-9a-f]{64}", envelope.get("base_root_hash", ""))):
        raise ToolError("incomplete")
    return envelope["base_root_hash"]


async def check_candidate(run, source, inputs, tasks, solver):
    hole = inputs["hole"]
    matches = [task for task in tasks if task["hole_id"] == hole]
    if not matches:
        return failure("unknown_hole")
    if len(matches) != 1:
        return failure("ambiguous_hole")
    task = matches[0]
    # Freeze the CLI's canonical module (including imports) in a new private
    # pool. A fresh in-memory load afterwards checks for workspace drift.
    with tempfile.TemporaryDirectory(prefix="axiom-mcp-") as work:
        db = Path(work) / "pool.json"
        baseline = await pool_root(run, source, task, "--db", db)
        # --expr interprets existing filenames as input. Only ever pass a
        # server-chosen file, never a client string, to that option.
        expression = Path(work) / "candidate.expr"
        data = inputs["expr"].encode("utf8")
        expression.write_bytes(data)
        code, row = await run("pool", "submit", source, "--strict", "--json", "--db", db,
                              "--hole", hole, "--expr", expression)
        if await pool_root(run, source, task) != baseline or expression.read_bytes() != data:
            raise ToolError("source_changed")
    result = candidate_decision(code, row, hole, solver)
    result.update(function_name=task["target_function"], module_hash=baseline,
                  expression_sha256=hashlib.sha256(data).hexdigest())
    return result


def explain(result):
    if result["category"] != "candidate":
        return []
    if not result["failed_obligations"]:
        return [dict(function_name=result["function_name"], id=None, kind=result["status"],
                     counter_example_exact=None, repair_hint=result["repair_hint"])]
    failures = []
    for obligation in result["failed_obligations"]:
        kind = obligation["kind"]
        key = next(iter(kind)) if isinstance(kind, dict) else kind
        # Different obligations can be solved under incompatible assignments.
        # Never borrow a witness from the aggregate or another obligation.
        model = obligation["outcome"].get("Failed")
        failures.append(dict(function_name=obligation["id"].split("::")[0],
                             id=obligation["id"], kind=kind,
                             counter_example_exact=model["counter_example_exact"] if model else None,
                             repair_hint=HINTS.get(key, result["repair_hint"]) if model else None))
    return failures


async def dispatch(args, name, inputs):
    source = entry(args.workspace, inputs["path"]) if "path" in inputs else None
    if "path" in inputs and source is None:
        return failure("path_denied")
    env = os.environ.copy()
    try:
        with anyio.fail_after(args.timeout):
            # solver-info may probe Z3. Check an explicitly configured solver
            # before even this first command, then bind verify to the same file.
            solver_digest = args.pin_solver_sha256
            if args.solver:
                solver_digest = await asyncio.to_thread(
                    checked_digest, "solver", args.solver, solver_digest)
                env["AXIOM_Z3_PATH"] = str(args.solver)
            cli_digest = await asyncio.to_thread(
                checked_digest, "axiom", args.axiom, args.pin_axiom_sha256)
            code, solver = await command(args.axiom, env, "solver-info", "--json")
            if (code or not isinstance(solver, dict) or solver.get("available") is not True or
                    not isinstance(solver.get("version"), str) or not solver["version"].strip() or
                    not isinstance(solver.get("path"), str) or
                    not Path(solver["path"]).is_absolute() or
                    not re.fullmatch("[a-fA-F0-9]{64}", solver.get("sha256") or "")):
                return failure("solver_unavailable")
            solver_path = Path(solver["path"]).resolve()
            if ((args.solver and solver_path != args.solver) or
                    (solver_digest and solver_digest != solver["sha256"].lower())):
                return failure("solver_pin_mismatch")
            solver_digest = solver["sha256"].lower()
            env["AXIOM_Z3_PATH"] = str(solver_path)

            async def check_toolchain():
                await asyncio.to_thread(checked_digest, "solver", solver_path, solver_digest)
                await asyncio.to_thread(checked_digest, "axiom", args.axiom, cli_digest)

            async def run(*argv):
                output = await command(args.axiom, env, *argv)
                await check_toolchain()
                return output

            await check_toolchain()
            solver["pinned"] = args.pin_solver_sha256 is not None
            axiom = dict(sha256=cli_digest, pinned=args.pin_axiom_sha256 is not None)
            if name == "verify":
                code, rows = await run("verify", source, "--strict", "--json",
                                       "--pin-solver-sha256", solver_digest)
                result = decision(code, rows, solver)
                axiom["path"] = str(args.axiom)
            else:
                code, version = await run("--version")
                if code or not re.fullmatch(r"axiom \S+", version):
                    return failure("incomplete")
                axiom["version"] = version.split()[1]
                if name == "solver_info":
                    result = dict(ok=True, status="available")
                else:
                    code, tasks = await run("extract-holes", source)
                    if code or not TASKS.is_valid(tasks):
                        return failure("incomplete")
                    if name == "extract_holes":
                        result = dict(ok=True, status="extracted", tasks=tasks)
                    else:
                        result = await check_candidate(run, source, inputs, tasks, solver)
                        if name == "explain_failure":
                            result["failures"] = explain(result)
                result["solver"] = {key: solver[key] for key in ("sha256", "pinned", "version")}
            result["axiom"] = axiom
            return result
    except ToolError as exc:
        return failure(str(exc))
    except TimeoutError:
        return failure("timeout")
    except (OSError, ValueError, TypeError, RecursionError):
        return failure("incomplete")


PATH = {"path": {"type": "string", "maxLength": 4096}}
CANDIDATE = {**PATH,
             "hole": {"type": "string", "pattern": "^[A-Za-z0-9_]+$", "maxLength": 256},
             "expr": {"type": "string", "minLength": 1, "maxLength": 32768}}
TOOLS = {
    "verify": ("Verify one workspace .ax file with strict Axiom checks", PATH),
    "solver_info": ("Inspect operator-selected Axiom and Z3 identities and pin status", {}),
    "extract_holes": ("Extract HoleTask contexts from one workspace entry", PATH),
    "check_candidate": ("Strictly check one expression in a fresh private pool", CANDIDATE),
    "explain_failure": ("Recheck a candidate and explain failures with separate witnesses", CANDIDATE),
}


async def serve(args):
    server = Server("axiom-local")

    @server.list_tools()
    async def tools():
        return [types.Tool(name=name, description=description,
            inputSchema={"type": "object", "properties": fields,
                         "required": list(fields), "additionalProperties": False},
            annotations=types.ToolAnnotations(readOnlyHint=True, destructiveHint=False,
                                              idempotentHint=True, openWorldHint=False))
                for name, (description, fields) in TOOLS.items()]

    @server.call_tool()
    async def call(name, arguments):
        if name not in TOOLS or arguments.keys() != TOOLS[name][1].keys():
            raise ValueError("Unsupported tool or arguments")
        return await dispatch(args, name, arguments)

    async with stdio_server() as streams:
        await server.run(*streams, server.create_initialization_options())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workspace", type=Path, required=True)
    parser.add_argument("--axiom", type=Path, required=True)
    parser.add_argument("--solver", type=Path)
    parser.add_argument("--pin-axiom-sha256", type=parse_pin)
    parser.add_argument("--pin-solver-sha256", type=parse_pin)
    parser.add_argument("--timeout", type=float, default=60)
    options = parser.parse_args()
    options.workspace = options.workspace.resolve(strict=True)
    options.axiom = options.axiom.resolve()
    if not options.solver and os.environ.get("AXIOM_Z3_PATH"):
        options.solver = Path(os.environ["AXIOM_Z3_PATH"])
    if options.pin_solver_sha256 and not options.solver:
        parser.error("pinning Z3 requires --solver or AXIOM_Z3_PATH before solver discovery")
    if options.solver:
        options.solver = options.solver.resolve()
    if not options.workspace.is_dir() or not 0 < options.timeout <= 600:
        parser.error("expected workspace directory and timeout in (0, 600]")
    anyio.run(serve, options)
