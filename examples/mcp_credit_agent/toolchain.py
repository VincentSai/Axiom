"""Freeze two trusted local executables once, then require that exact pair."""
import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import sys


HERE = Path(__file__).resolve().parent
SERVER = HERE.parents[1] / "tools/mcp_verify/server.py"
TASK = HERE / "task.ax"
CALLER = HERE.parent / "stdlib/demo.ax"
NAMES = ("axiom", "solver")


class Refused(Exception):
    pass


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def check_solver_path(path):
    # AXIOM_Z3_PATH bypasses the CLI's PATH-based Chocolatey shim resolution.
    if (path.name.casefold() in ("z3", "z3.exe") and path.parent.name.casefold() == "bin"
            and path.parent.parent.name.casefold() == "chocolatey"):
        raise Refused("solver_is_chocolatey_shim")


def freeze(path, name):
    path = path.resolve(strict=True)
    if not path.is_file():
        raise Refused("expected_file")
    if name == "solver":
        check_solver_path(path)
    return dict(path=str(path), sha256=digest(path))


class Toolchain:
    def __init__(self, lock):
        document = json.loads(lock.read_text("utf8"))
        self.paths = {key: Path(document[key]["path"]) for key in NAMES}
        self.pins = {key: document[key]["sha256"] for key in NAMES}
        self.check()

    def check(self):
        check_solver_path(self.paths["solver"].resolve())
        for key, path in self.paths.items():
            if not path.is_absolute() or not path.is_file() or digest(path) != self.pins[key]:
                raise Refused(key + "_pin_mismatch")

    @contextmanager
    def command(self, *args):
        self.check()
        cmd = [str(self.paths["axiom"]), *args]
        if args[0] == "verify":
            cmd.extend(["--pin-solver-sha256", self.pins["solver"]])
        env = {**os.environ, "AXIOM_Z3_PATH": str(self.paths["solver"])}
        try:
            yield cmd, env
        finally:
            self.check()

    def server_args(self, workspace):
        args = ["-I", str(SERVER), "--workspace", str(workspace.resolve(strict=True))]
        for name in NAMES:
            args.extend(["--" + name, str(self.paths[name]), "--pin-" + name + "-sha256", self.pins[name]])
        return args


def source_digest(root):
    sha = hashlib.sha256()
    for name in ("capped_credit.ax", "demo.ax"):
        sha.update(name.encode() + b"\0")
        sha.update((root / name).read_bytes() + b"\0")
    return sha.hexdigest()


def write_source(path, source):
    path.write_text(source, encoding="utf8", newline="\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    pin = commands.add_parser("pin")
    pin.add_argument("--axiom", type=Path, required=True)
    pin.add_argument("--solver", type=Path, required=True)
    pin.add_argument("--out", type=Path, required=True)
    config = commands.add_parser("config")
    config.add_argument("--lock", type=Path, required=True)
    config.add_argument("--workspace", type=Path, required=True)
    args = parser.parse_args()
    try:
        if args.command == "pin":
            files = {name: freeze(getattr(args, name), name) for name in NAMES}
            # Re-running a demo must never implicitly replace the trust decision.
            with args.out.open("x", encoding="utf8") as out:
                json.dump(files, out, indent=2)
            print(json.dumps(files, indent=2))
        else:
            tools = Toolchain(args.lock)
            print(json.dumps({"mcpServers": {"axiom": {
                "command": sys.executable, "args": tools.server_args(args.workspace)
            }}}, indent=2))
    except Refused as error:
        parser.error(str(error))
