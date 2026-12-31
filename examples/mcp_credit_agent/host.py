"""Verify a proposed expression again and run a separately compiled Rust caller."""
import argparse
from dataclasses import dataclass
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from toolchain import CALLER, HERE, TASK, Refused, Toolchain, digest, source_digest, write_source


@dataclass(frozen=True)
class Case:
    source: Path
    hole: str
    target: str
    tests: int

    def fingerprint(self, work):
        return source_digest(work) if self.source == TASK else digest(work / "candidate.ax")


# Explicit allowlist. The benchmark manifest also contains solutions and is
# deliberately never opened by the blind runner.
SUITE = HERE.parent / "benchmark_hole_eval"
TASKS = SUITE / "tasks"
CASES = {
    "credit": Case(TASK, "credit", "capped_credit__capped_credit", 500),
    "t02": Case(TASKS / "t02_mid_block_pricing.ax", "t02_discount_expr", "build_quote", 20),
    "t04": Case(TASKS / "t04_tiered_prorate.ax", "t04_tiered_fee_impl", "tiered_fee_cents", 20),
    "t06": Case(TASKS / "t06_escrow_matrix.ax", "t06_escrow_transition_impl", "transition_escrow", 22),
    "t07": Case(TASKS / "t07_effect_sandbox.ax", "t07_reserve_margin_impl", "reserve_margin", 20),
}


def accept(chain, trace, work, name="credit"):
    case = CASES[name]
    credit = name == "credit"
    last = trace["rounds"][-1]
    if trace["pins"] != chain.pins or last["status"] != "proved" or last["failed_obligations"]:
        raise Refused("no_matching_proof")
    expression = last["expression"]
    if not isinstance(expression, str) or not 0 < len(expression) <= (2048 if credit else 32768):
        raise Refused("invalid_candidate")

    def axiom(*args):
        with chain.command(*args) as (cmd, env):
            process = subprocess.run(cmd, cwd=work, timeout=60, capture_output=True, env=env)
        if process.returncode:
            raise Refused(args[0] + "_failed")
        return process.stdout

    # The agent controls one expression. Parse and assemble it against the
    # host's own contract. Do not compile source or Rust supplied in a trace.
    write_source(work / "task.ax", case.source.read_text("utf8"))
    if "task_sha256" in trace and digest(work / "task.ax") != trace["task_sha256"]:
        raise Refused("source_mismatch")
    if credit:
        write_source(work / "demo.ax", CALLER.read_text("utf8"))
    write_source(work / "answers.json", json.dumps({case.hole: expression}))
    output_file = "capped_credit.ax" if credit else "candidate.ax"
    entry = "demo.ax" if credit else output_file
    axiom("pool", "assemble", "task.ax", "--strict", "--solutions", "answers.json",
          "--db", "private.json", "-o", output_file)
    if case.fingerprint(work) != last["source_sha256"]:
        raise Refused("source_mismatch")
    reports = json.loads(axiom("verify", entry, "--strict", "--json"))
    proved = [r for r in reports if r["status"] == "Proved"]
    targets = [r for r in proved if r["function_name"] == case.target]
    if (len(targets) != 1
            or (credit and sorted(r["function_name"] for r in reports) != [case.target, "deposit"])
            or any(r["solver_sha256"] != chain.pins["solver"] for r in proved)
            or any(r["status"] != "Proved" and
                   (credit or r["status"] != "Skipped" or r["has_contracts"] is not False)
                   for r in reports)):
        raise Refused("incomplete_proof")
    axiom("emit-rust", entry, "-o", "generated.rs")
    if case.fingerprint(work) != last["source_sha256"]:
        raise Refused("source_changed")

    rustc = shutil.which("rustc")
    if not rustc:
        raise Refused("rustc_unavailable")
    if credit:
        harness = (HERE / "acceptance.rs").read_text("utf8")
    else:
        oracle = SUITE / "hidden_oracle" / f"{name}_oracle.rs"
        harness = (work / "generated.rs").read_text("utf8") + "\n" + oracle.read_text("utf8")
    write_source(work / "acceptance.rs", harness)
    exe = work / ("acceptance.exe" if os.name == "nt" else "acceptance")
    subprocess.run([rustc, "--edition=2021", "-O", *([] if credit else ["--test"]), "acceptance.rs", "-o", exe],
                   cwd=work, check=True, timeout=60, capture_output=True)
    output = subprocess.run([exe], cwd=work, timeout=10, capture_output=True)
    if output.returncode:
        raise Refused("oracle_rejected")
    complete = (output.stdout.strip() == b"500" if credit else
                re.search(rb"test result: ok\. " + str(case.tests).encode() + rb" passed; 0 failed;", output.stdout))
    if not complete:
        raise Refused("host_check_incomplete")
    chain.check()
    return dict(status="accepted", pins=chain.pins, source_sha256=case.fingerprint(work), cases=case.tests,
                solver_version=targets[0]["solver_version"])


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
