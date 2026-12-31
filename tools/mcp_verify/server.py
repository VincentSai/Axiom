"""Local stdio MCP server. Only the operator selects paths and limits."""
import argparse
import asyncio
import json
import os
from pathlib import Path
import re
import subprocess

import anyio
from mcp import types
from mcp.server import Server
from mcp.server.stdio import stdio_server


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


async def command(cli, env, *args):
    child = await asyncio.create_subprocess_exec(
        cli, *args, env=env, cwd=cli.parent, stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    try:
        data, _ = await child.communicate()
        return child.returncode, json.loads(data)
    finally:
        if child.returncode is None:
            with anyio.CancelScope(shield=True):
                try:
                    child.kill()
                except ProcessLookupError:
                    pass
                await child.communicate()


def failure(status, solver=None):
    return dict(ok=False, status=status, reports=[], failed_obligations=[], solver=solver)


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
            if (not isinstance(name, str) or not name or not row["has_contracts"]
                    or row.get("solver_version") != solver["version"]
                    or row.get("solver_sha256") != solver["sha256"]
                    or row.get("solver_path") != solver["path"]
                    or type(checked) is not int or checked <= 0
                    or len(obligations) < checked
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


async def verify(args, path):
    source = entry(args.workspace, path)
    if source is None:
        return failure("path_denied")
    env = os.environ.copy()
    if args.solver:
        if not args.solver.is_file():
            return failure("solver_unavailable")
        env["AXIOM_Z3_PATH"] = str(args.solver)
    try:
        with anyio.fail_after(args.timeout):
            code, solver = await command(args.axiom, env, "solver-info", "--json")
            if (code or not isinstance(solver, dict) or solver.get("available") is not True or
                    not solver.get("version") or not solver.get("path") or
                    not re.fullmatch("[a-fA-F0-9]{64}", solver.get("sha256") or "")):
                return failure("solver_unavailable")
            code, rows = await command(args.axiom, env, "verify", source, "--strict", "--json",
                                       "--pin-solver-sha256", solver["sha256"])
            return decision(code, rows, solver)
    except TimeoutError:
        return failure("timeout")
    except (OSError, ValueError, TypeError):
        return failure("incomplete")


async def serve(args):
    server = Server("axiom-local")

    @server.list_tools()
    async def tools():
        return [types.Tool(name="verify", description="Verify one workspace .ax file with strict Axiom checks",
            inputSchema={"type": "object", "properties": {"path": {"type": "string", "maxLength": 4096}},
                         "required": ["path"], "additionalProperties": False},
            annotations=types.ToolAnnotations(readOnlyHint=True, destructiveHint=False,
                                              idempotentHint=True, openWorldHint=False))]

    @server.call_tool()
    async def call(name, arguments):
        if name != "verify" or set(arguments) != {"path"}:
            raise ValueError("Only verify(path) is supported")
        return await verify(args, arguments["path"])

    async with stdio_server() as streams:
        await server.run(*streams, server.create_initialization_options())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workspace", type=Path, required=True)
    parser.add_argument("--axiom", type=Path, required=True)
    parser.add_argument("--solver", type=Path)
    parser.add_argument("--timeout", type=float, default=60)
    options = parser.parse_args()
    options.workspace = options.workspace.resolve(strict=True)
    options.axiom = options.axiom.resolve(strict=True)
    if options.solver:
        options.solver = options.solver.resolve()
    if not options.workspace.is_dir() or not options.axiom.is_file() or not 0 < options.timeout <= 600:
        parser.error("expected workspace directory, CLI executable, and timeout in (0, 600]")
    anyio.run(serve, options)
