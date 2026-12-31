"""Bounded differential checks of ordered matches, lists and wrapped results."""
import argparse
from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import random
import subprocess
import tempfile
import time


def generate(seed, index, depth, simple=False):
    rng = random.Random(f"ordered-v1/{seed}/{index}")
    a, b, c, d, e = rng.sample(range(1, 99), 5)
    wrapped = index % 2 == 1
    first = rng.choice([True, False])
    flag = str(first).lower()
    # The truth table enumerates the full input domain independently of match order.
    def expected(value, outer):
        if not outer:
            return [e]
        if value is None:
            return []
        return [a, b] if value == first else [c, d]

    cases = [(value, outer, expected(value, outer)) for outer in (True, False)
             for value in (True, False, None)]
    ty = "Option<List<Int>>" if wrapped else "List<Int>"
    def wrap(x):
        return f"Option.Some({x})" if wrapped else x

    left = f"push([{a}], {b})"
    right = f"concat([{c}], [{d}])"
    if rng.randrange(2):
        left, right = f"concat([{a}], [{b}])", f"push([{c}], {d})"
    if simple:
        left, right = f"[{a},{b}]", f"[{c},{d}]"
    body = (f"match b {{ Some({flag}) => {wrap(left)}, Some(_) => {wrap(right)}, "
            f"None => {wrap('[]')} }}")
    for _ in range(depth):
        body = f"if outer {{ {body} }} else {{ {wrap(f'[{e}]')} }}"
    yes, no = expected(True, True), expected(False, True)
    spec = (f"if outer {{ match b {{ Some(v) => if v {{ xs == {yes} }} else {{ xs == {no} }}, "
            f"None => len(xs) == 0 }} }} else {{ xs == [{e}] }}")
    spec = ("match result { Some(xs) => " + spec + ", None => false }"
            if wrapped else spec.replace("xs", "result"))
    program = f"fn choose(b: Option<Bool>, outer: Bool) -> {ty}\n    ensures {{ {spec} }}\n{{ {body} }}\n"
    return program, cases, wrapped


def evaluate(program, cases, wrapped, args, deadline):
    with tempfile.TemporaryDirectory(prefix="ordered-") as tmp:
        root = Path(tmp)
        def run(*cmd):
            left = deadline - time.monotonic()
            if left <= 0:
                raise TimeoutError
            return subprocess.run(cmd, cwd=root, capture_output=True, timeout=left)

        entry = root / "case.ax"
        entry.write_text(program, encoding="utf8")
        proof = run(args.axiom, "verify", entry, "--strict", "--json")
        rows = json.loads(proof.stdout or b"[]")
        statuses = [row["status"] for row in rows]
        if proof.returncode or statuses != ["Proved"]:
            kind = "unknown" if "Unknown" in statuses else "unsupported" if "Skipped" in statuses else "rejected"
            return dict(status=kind, verification=statuses)
        rs = root / "main.rs"
        if run(args.axiom, "emit-rust", entry, "-o", rs).returncode:
            return dict(status="export_failed")
        with rs.open("a", encoding="utf8") as f:
            f.write("\nfn main() {\n")
            for value, outer, _ in cases:
                arg = "None" if value is None else f"Some({str(value).lower()})"
                f.write(f"let result = choose({arg},{str(outer).lower()});\n")
                if wrapped:
                    f.write('if let Some(result) = result {\n')
                if args.inject_fault:
                    f.write("let mut result=result; result.push(-1);\n")
                f.write('println!("{:?}",result);\n')
                if wrapped:
                    f.write('} else { println!("null"); }\n')
            f.write("}\n")
        observed = {}
        for profile, flags in [("debug", []), ("release", ["-O"])]:
            exe = root / (profile + (".exe" if os.name == "nt" else ""))
            compile_rs = run("rustc", "--edition=2021", *flags, rs, "-o", exe)
            if compile_rs.returncode:
                return dict(status="compile_failed", profile=profile)
            output = run(exe)
            if output.returncode:
                return dict(status="runtime_failed", profile=profile)
            observed[profile] = [json.loads(line) for line in output.stdout.splitlines()]
            if len(observed[profile]) != len(cases):
                return dict(status="incomplete")
        for i, (value, outer, expected) in enumerate(cases):
            actual = {p: xs[i] for p, xs in observed.items()}
            if any(xs != expected for xs in actual.values()):
                return dict(status="divergence", input=[value, outer], expected=expected, observed=actual)
        return dict(status="passed", inputs=len(cases))


def check(args, seed, index, depth, deadline, known):
    program, cases, wrapped = generate(seed, index, depth)
    record = dict(seed=seed, index=index, depth=depth, program=program)
    try:
        result = evaluate(program, cases, wrapped, args, deadline)
        record.update(result)
        if result["status"] == "divergence":
            record["minimal"] = program
            for simple in (False, True):
                smaller = generate(seed, index, 1, simple)[0]
                if len(smaller) < len(record["minimal"]) and evaluate(
                        smaller, cases, wrapped, args, deadline) == result:
                    record["minimal"] = smaller
            signature = hashlib.sha256((program + json.dumps(result, sort_keys=True)).encode()).hexdigest()
            record["signature"] = signature
            if not args.inject_fault and signature in known:
                record["status"] = "known_divergence"
    except (TimeoutError, subprocess.TimeoutExpired):
        if "minimal" in record:
            record["shrink_timeout"] = True
        else:
            record["status"] = "timeout"
    except (OSError, ValueError, KeyError, TypeError) as exc:
        record.setdefault("status", "tool_error")
        record["error"] = type(exc).__name__
    return record


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--axiom", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--seed", type=int, default=617)
    p.add_argument("--depth", type=int, choices=range(1, 6), default=2)
    p.add_argument("--cases", type=int, default=2)
    p.add_argument("--timeout", type=int, default=120)
    p.add_argument("--inject-fault", action="store_true")
    p.add_argument("--known", type=Path, help="JSON array of confirmed discrepancy signatures")
    p.add_argument("--replay", type=Path, help="Regenerate cases from the report's parameters")
    args = p.parse_args()
    args.axiom = args.axiom.resolve(strict=True)
    if not (1 <= args.timeout <= 1800 and 1 <= args.cases <= 100):
        p.error("cases must be 1..100 and timeout 1..1800 seconds")
    known = set(json.loads(args.known.read_text("utf8"))) if args.known else set()
    specs = [(args.seed, i, args.depth) for i in range(args.cases)]
    if args.replay:
        # Never execute programs or shell fragments supplied by a report.
        specs = [(s["seed"], s["index"], s["depth"]) for s in json.loads(args.replay.read_text("utf8"))["cases"]]
    if not (1 <= len(specs) <= 100 and all(type(n) is int and abs(n) < 2**64 and
            type(i) is int and 0 <= i < 100 and type(d) is int and 1 <= d <= 5 for n,i,d in specs)):
        p.error("invalid generation parameters")
    deadline = time.monotonic() + args.timeout
    cases = [check(args, *spec, deadline, known) for spec in specs]
    counts = Counter(c["status"] for c in cases)
    report = dict(version=1, fault_injected=args.inject_fault, counts=counts, cases=cases)
    args.out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf8")
    print(json.dumps(counts))
    return int(bool(set(counts) - {"passed", "known_divergence"}))


if __name__ == "__main__":
    raise SystemExit(main())
