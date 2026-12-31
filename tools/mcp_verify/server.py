"""Local stdio MCP server. Only the operator selects paths and limits."""
import argparse
import asyncio
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess

import anyio
from mcp import types
from mcp.server import Server
from mcp.server.stdio import stdio_server


def parse_pin(text):
    if not re.fullmatch("[a-fA-F0-9]{64}", text):
        raise argparse.ArgumentTypeError("expected 64 hexadecimal SHA-256 digits")
    return text.lower()


class ToolError(Exception):
    """A binary is unavailable or has changed since it was measured."""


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


async def verify(args, path):
    source = entry(args.workspace, path)
    if source is None:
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
                    not solver.get("version") or not isinstance(solver.get("path"), str) or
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

            await check_toolchain()
            code, rows = await command(args.axiom, env, "verify", source, "--strict", "--json",
                                       "--pin-solver-sha256", solver_digest)
            # Discard even a successful answer if either binary drifted.
            await check_toolchain()
            solver["pinned"] = args.pin_solver_sha256 is not None
            result = decision(code, rows, solver)
            result["axiom"] = dict(path=str(args.axiom), sha256=cli_digest,
                                   pinned=args.pin_axiom_sha256 is not None)
            return result
    except ToolError as exc:
        return failure(str(exc))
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
    parser.add_argument("--pin-axiom-sha256", type=parse_pin)
    parser.add_argument("--pin-solver-sha256", type=parse_pin)
    parser.add_argument("--timeout", type=float, default=60)
    options = parser.parse_args()
    options.workspace = options.workspace.resolve(strict=True)
    options.axiom = options.axiom.resolve(strict=True)
    if not options.solver and os.environ.get("AXIOM_Z3_PATH"):
        options.solver = Path(os.environ["AXIOM_Z3_PATH"])
    if options.pin_solver_sha256 and not options.solver:
        parser.error("pinning Z3 requires --solver or AXIOM_Z3_PATH before solver discovery")
    if options.solver:
        options.solver = options.solver.resolve()
    if not options.workspace.is_dir() or not options.axiom.is_file() or not 0 < options.timeout <= 600:
        parser.error("expected workspace directory, CLI executable, and timeout in (0, 600]")
    anyio.run(serve, options)
