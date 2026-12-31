"""GitHub Actions helpers. Keep local paths, lock contents and test output off the log."""
from contextlib import contextmanager, redirect_stderr, redirect_stdout
from importlib.metadata import version
import json
import os
from pathlib import Path
import platform
import subprocess
import sys
import tomllib
import unittest
from zipfile import ZipFile

from examples.mcp_credit_agent.toolchain import Toolchain, digest


# SHA-256 of the executable inside each hash-verified wheel in ci-wheels.txt.
Z3 = {
    "linux": "da6ff4e0768c4deb4fff02b9feb77d7f0a300fcef85dccb96dff896330e874fa",
    "win32": "565ceabcee90547659368f9a929c6e66a1d42eb194f400eecf6c75daf3ced261",
}


@contextmanager
def private_errors(stage):
    try:
        yield
    except Exception as error:
        raise SystemExit(f"{stage} failed ({type(error).__name__})") from None


def build_paths():
    tmp = Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
    suffix = ".exe" if os.name == "nt" else ""
    return tmp / "mcp.lock.json", Path.cwd() / f"target/release/axiom{suffix}", tmp / f"z3{suffix}"


def load_build_lock(lock, cli, solver):
    tools = Toolchain(lock)
    if tools.paths != {"axiom": cli, "solver": solver} or tools.pins["solver"] != Z3[sys.platform]:
        sys.exit("Unexpected toolchain identity")
    return tools


def prepare():
    with private_errors("MCP toolchain setup"):
        lock, cli, solver = build_paths()
        wheels = Path("target/mcp-wheels")
        sdk, = wheels.glob("mcp-*.whl")
        archive, = wheels.glob("z3_solver-*.whl")
        with ZipFile(archive) as wheel, solver.open("xb") as out:
            out.write(wheel.read(f"z3_solver-5.5.0.0.data/data/bin/{solver.name}"))
        if digest(solver) != Z3[sys.platform] or solver.resolve(strict=True) != solver:
            sys.exit("Untrusted Z3 executable")
        solver.chmod(0o755)

        # The pin command prints absolute paths. Only report the digests here.
        subprocess.run([sys.executable, "examples/mcp_credit_agent/toolchain.py", "pin",
                        "--axiom", cli, "--solver", solver, "--out", lock],
                       check=True, capture_output=True, timeout=30)
        tools = load_build_lock(lock, cli, solver)
        with tools.command("solver-info", "--json") as (command, env):
            info = json.loads(subprocess.check_output(command, env=env, stderr=subprocess.PIPE, timeout=30))
        if (info["available"] is not True or info["version"] != "5.5.0"
                or Path(info["path"]) != solver or info["sha256"] != tools.pins["solver"]):
            sys.exit("Axiom did not select the trusted solver")
        with tools.command("--version") as (command, env):
            cli_version = subprocess.check_output(command, env=env, stderr=subprocess.PIPE, timeout=30).decode().strip()
        package = tomllib.loads(Path("Cargo.toml").read_text("utf8"))["workspace"]["package"]
        if cli_version != "axiom " + package["version"] or platform.python_version() != os.environ["MCP_PYTHON"]:
            sys.exit("Unexpected CLI or Python version")
        if f"mcp-{version('mcp')}-py3-none-any.whl" != sdk.name:
            sys.exit("Unexpected MCP SDK version")

        lock_sha = digest(lock)
        with Path(os.environ["GITHUB_ENV"]).open("a", encoding="utf8") as env:
            print(f"AXIOM_MCP_LOCK_SHA256={lock_sha}", file=env)
        print(f"Python {platform.python_version()} sha256={digest(Path(sys.executable))}")
        print(f"MCP {version('mcp')} wheel_sha256={digest(sdk)}")
        print(f"{cli_version} sha256={tools.pins['axiom']} Cargo.lock_sha256={digest(Path('Cargo.lock'))}")
        print(f"Z3 {info['version']} sha256={tools.pins['solver']} wheel_sha256={digest(archive)}")
        print(f"Toolchain lock sha256={lock_sha}")


@contextmanager
def locked_tools():
    with private_errors("Locked MCP regression"):
        lock, cli, solver = build_paths()
        expected = os.environ["AXIOM_MCP_LOCK_SHA256"]
        if not __debug__ or digest(lock) != expected:
            sys.exit("Enabled assertions and the original build lock are required")
        tools = load_build_lock(lock, cli, solver)
        os.environ.update(AXIOM_MCP_LOCK=str(lock), AXIOM_BIN=str(cli), AXIOM_Z3_PATH=str(solver))
        try:
            yield tools
        finally:
            tools.check()
            if digest(lock) != expected:
                sys.exit("Toolchain lock changed during the run")


def run_tests(directory, required):
    """Discover future tests too. A skipped suite can otherwise report success."""
    passed = set()

    class Results(unittest.TestResult):
        def addSuccess(self, test):
            passed.add(test.id())

    result = Results()
    with open(os.devnull, "w") as sink, redirect_stdout(sink), redirect_stderr(sink):
        suite = unittest.TestLoader().discover(directory, pattern="test_*.py")
        total = suite.countTestCases()
        suite.run(result)
    print(f"{directory} passed {len(passed)}/{total}, skipped {len(result.skipped)}")
    for name in sorted(required - passed):
        print(f"Required test did not pass: {name}")
    if (not total or len(passed) != total or not required <= passed or result.skipped
            or result.expectedFailures or not result.wasSuccessful()):
        sys.exit("Offline regression suite failed or incomplete")
