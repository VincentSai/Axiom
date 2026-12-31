"""Verify a proposed expression again and run a separately compiled Rust caller."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from toolchain import CALLER, HERE, TASK, Refused, Toolchain, source_digest, write_source


def accept(chain, trace, work):
    last = trace["rounds"][-1]
    if trace["pins"] != chain.pins or last["status"] != "proved" or last["failed_obligations"]:
        raise Refused("no_matching_proof")
    expression = last["expression"]
    if not isinstance(expression, str) or not 0 < len(expression) <= 2048:
        raise Refused("invalid_candidate")

    def axiom(*args):
        with chain.command(*args) as (cmd, env):
            process = subprocess.run(cmd, cwd=work, timeout=60, capture_output=True, env=env)
        if process.returncode:
            raise Refused(args[0] + "_failed")
        return process.stdout

    # The agent controls one expression. Parse and assemble it against the
    # host's own contract. Do not compile source or Rust supplied in a trace.
    write_source(work / "task.ax", TASK.read_text("utf8"))
    write_source(work / "demo.ax", CALLER.read_text("utf8"))
    write_source(work / "answers.json", json.dumps({"credit": expression}))
    axiom("pool", "assemble", "task.ax", "--strict", "--solutions", "answers.json",
          "--db", "private.json", "-o", "capped_credit.ax")
    if source_digest(work) != last["source_sha256"]:
        raise Refused("source_mismatch")
    reports = json.loads(axiom("verify", "demo.ax", "--strict", "--json"))
    if (sorted(row["function_name"] for row in reports) != ["capped_credit__capped_credit", "deposit"]
            or any(row["status"] != "Proved" or row["solver_sha256"] != chain.pins["solver"]
                   for row in reports)):
        raise Refused("incomplete_proof")
    axiom("emit-rust", "demo.ax", "-o", "generated.rs")
    if source_digest(work) != last["source_sha256"]:
        raise Refused("source_changed")

    rustc = shutil.which("rustc")
    if not rustc:
        raise Refused("rustc_unavailable")
    write_source(work / "acceptance.rs", (HERE / "acceptance.rs").read_text("utf8"))
    exe = work / ("acceptance.exe" if os.name == "nt" else "acceptance")
    subprocess.run([rustc, "--edition=2021", "-O", "acceptance.rs", "-o", exe],
                   cwd=work, check=True, timeout=60, capture_output=True)
    output = subprocess.run([exe], cwd=work, check=True, timeout=10, capture_output=True)
    if output.stdout.strip() != b"500":
        raise Refused("host_check_incomplete")
    chain.check()
    return dict(status="accepted", pins=chain.pins, source_sha256=source_digest(work), cases=500,
                solver_version=reports[0]["solver_version"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lock", type=Path, required=True)
    parser.add_argument("--trace", type=Path, required=True)
    args = parser.parse_args()
    try:
        chain = Toolchain(args.lock)
        trace = json.loads(args.trace.read_text("utf8"))
        with tempfile.TemporaryDirectory() as tmp:
            result = accept(chain, trace, Path(tmp))
        print(json.dumps(result))
        return 0
    except Refused as error:
        status = str(error)
    except Exception as error:
        status = type(error).__name__
    print(json.dumps(dict(status=status)))
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
