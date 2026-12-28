#!/usr/bin/env python3
"""Stdlib-only validator for examples/benchmark_ab_v13.

Proves for every task in tasks.json:
  1. Axiom template fails closed with AX004 (UnresolvedHole).
  2. Rust template fails `rustc --test` / test execution (todo!).
  3. Axiom reference expression patches cleanly into its template, passes
     `axiom verify --strict --check-contract-strength --fail-on-weak`,
     transpiles via `axiom emit-rust`, AND passes hidden_acceptance/<id>.rs
     compiled with `rustc --test --edition=2021 -C debug-assertions=yes`.
  4. Rust reference solution passes BOTH rust_local_tests AND hidden_acceptance/<id>.rs.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any


PACK_DIR = Path(__file__).resolve().parent


def locate_axiom_bin(explicit: str | None) -> Path:
    candidates: list[Path] = []
    if explicit:
        candidates.append(Path(explicit))
    env_bin = os.environ.get("AXIOM_BIN")
    if env_bin:
        candidates.append(Path(env_bin))
    candidates.extend([
        Path(r"d:\Workspace\Axiom\target\release\axiom.exe"),
        PACK_DIR.parents[1] / "target" / "release" / ("axiom.exe" if os.name == "nt" else "axiom"),
        PACK_DIR.parents[1] / "target" / "debug" / ("axiom.exe" if os.name == "nt" else "axiom"),
    ])
    for cand in candidates:
        if cand.is_file():
            return cand
    found = shutil.which("axiom")
    if found:
        return Path(found)
    raise FileNotFoundError("Could not locate axiom binary; pass --axiom-bin <path>.")


def run_cmd(cmd: list[str], cwd: Path | None = None, timeout: int = 120) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        cmd,
        cwd=str(cwd) if cwd else None,
        text=True,
        capture_output=True,
        timeout=timeout,
        encoding="utf-8",
        errors="replace",
    )


def format_shims(shims: list[dict[str, Any]]) -> str:
    if not shims:
        return ""
    lines: list[str] = []
    for shim in shims:
        lines.append(f"pub mod {shim['mod']} {{")
        for exp in shim["exports"]:
            lines.append(f"    {exp}")
        lines.append("}")
    return "\n".join(lines) + "\n"


def compile_and_run_rust_test(
    lib_source_path: Path,
    support_files: list[Path],
    test_file: Path,
    shim_code: str,
    tmp_dir: Path,
    label: str,
) -> tuple[bool, str]:
    crate_dir = tmp_dir / label
    crate_dir.mkdir(parents=True, exist_ok=True)
    for sf in support_files:
        shutil.copy2(sf, crate_dir / sf.name)
    shutil.copy2(lib_source_path, crate_dir / "lib.rs")
    shutil.copy2(test_file, crate_dir / "suite_tests.rs")

    harness = crate_dir / "harness.rs"
    exe_path = crate_dir / ("test_bin.exe" if os.name == "nt" else "test_bin")
    merged_lib = crate_dir / "lib.rs"
    shim_block = f"\n{shim_code}\n" if shim_code else "\n"
    merged_lib.write_text(
        merged_lib.read_text(encoding="utf-8")
        + shim_block
        + "#[cfg(test)]\n#[path = \"suite_tests.rs\"]\nmod suite_tests;\n",
        encoding="utf-8",
    )
    harness.write_text(
        "#![allow(dead_code, unused_imports)]\n"
        "include!(\"lib.rs\");\n",
        encoding="utf-8",
    )

    compile_res = run_cmd([
        "rustc",
        "--edition=2021",
        "--test",
        "-C",
        "debug-assertions=yes",
        str(harness),
        "-o",
        str(exe_path),
    ], cwd=crate_dir)
    if compile_res.returncode != 0:
        return False, f"compile failed:\n{compile_res.stderr.strip()}"

    run_res = run_cmd([str(exe_path)], cwd=crate_dir)
    if run_res.returncode != 0:
        return False, f"tests failed:\n{run_res.stdout.strip()}\n{run_res.stderr.strip()}"
    return True, run_res.stdout.strip().splitlines()[-1] if run_res.stdout.strip() else "ok"


def validate_task(task: dict[str, Any], axiom_bin: Path, tmp_root: Path) -> tuple[bool, list[str]]:
    tid = task["id"]
    notes: list[str] = []
    ok_all = True
    task_tmp = tmp_root / tid
    task_tmp.mkdir(parents=True, exist_ok=True)

    # Check 1: Axiom template must fail closed with AX004 (UnresolvedHole)
    ax_entry = PACK_DIR / task["axiom_entry"]
    ax_support = [PACK_DIR / p for p in task["axiom_support_files"]]
    tmpl_sarif = run_cmd([str(axiom_bin), "verify", "--format", "sarif", str(ax_entry)])
    if tmpl_sarif.returncode == 0 or "AX004" not in tmpl_sarif.stdout:
        ok_all = False
        notes.append(
            f"[FAIL] 1. Axiom template did not fail closed with AX004 (rc={tmpl_sarif.returncode})"
        )
    else:
        notes.append("[PASS] 1. Axiom template fails closed (AX004)")

    # Check 2: Rust template must fail local tests
    rs_template = PACK_DIR / task["rust_template"]
    rs_support = [PACK_DIR / p for p in task["rust_support_files"]]
    rs_local_tests = PACK_DIR / task["rust_local_tests"]
    rs_hidden = PACK_DIR / task["hidden_acceptance_rs"]
    tmpl_rs_ok, tmpl_rs_msg = compile_and_run_rust_test(
        rs_template, rs_support, rs_local_tests, "", task_tmp, "rust_template"
    )
    if tmpl_rs_ok:
        ok_all = False
        notes.append(f"[FAIL] 2. Rust template unexpectedly passed local tests: {tmpl_rs_msg}")
    else:
        notes.append("[PASS] 2. Rust template fails rustc --test (unimplemented todo!)")

    # Check 3: Axiom reference expression patches cleanly, verifies strictly + strong, emits Rust, passes hidden
    ax_patch_dir = task_tmp / "axiom_patched"
    ax_patch_dir.mkdir(parents=True, exist_ok=True)
    for sf in ax_support:
        shutil.copy2(sf, ax_patch_dir / sf.name)
    patched_entry = ax_patch_dir / ax_entry.name
    ref_expr = (PACK_DIR / task["reference_axiom_expr"]).read_text(encoding="utf-8").strip()
    hole_token = f"?{task['axiom_hole_id']}"
    entry_src = ax_entry.read_text(encoding="utf-8")
    if hole_token not in entry_src:
        ok_all = False
        notes.append(f"[FAIL] 3. Hole token {hole_token} missing in {ax_entry}")
    else:
        patched_entry.write_text(entry_src.replace(hole_token, ref_expr, 1), encoding="utf-8")
        verify_res = run_cmd([
            str(axiom_bin),
            "verify",
            "--strict",
            "--check-contract-strength",
            "--fail-on-weak",
            str(patched_entry),
        ])
        if verify_res.returncode != 0:
            ok_all = False
            notes.append(
                f"[FAIL] 3a. Axiom verify --strict --check-contract-strength --fail-on-weak failed (rc={verify_res.returncode}):\n"
                f"{verify_res.stdout.strip()}\n{verify_res.stderr.strip()}"
            )
        else:
            emitted_rs = task_tmp / "axiom_emitted.rs"
            emit_res = run_cmd([
                str(axiom_bin),
                "emit-rust",
                str(patched_entry),
                "-o",
                str(emitted_rs),
            ])
            if emit_res.returncode != 0:
                ok_all = False
                notes.append(
                    f"[FAIL] 3b. axiom emit-rust failed (rc={emit_res.returncode}):\n"
                    f"{emit_res.stdout.strip()}\n{emit_res.stderr.strip()}"
                )
            else:
                shim_code = format_shims(task.get("axiom_module_shims", []))
                ax_h_ok, ax_h_msg = compile_and_run_rust_test(
                    emitted_rs, [], rs_hidden, shim_code, task_tmp, "axiom_hidden"
                )
                if not ax_h_ok:
                    ok_all = False
                    notes.append(f"[FAIL] 3c. Axiom emitted Rust failed hidden acceptance:\n{ax_h_msg}")
                else:
                    notes.append(f"[PASS] 3. Axiom reference verified strict+strong, emitted & passed hidden ({ax_h_msg})")

    # Check 4: Rust reference solution passes BOTH local tests and hidden acceptance
    rs_ref = PACK_DIR / task["reference_rust"]
    rs_l_ok, rs_l_msg = compile_and_run_rust_test(
        rs_ref, rs_support, rs_local_tests, "", task_tmp, "rust_ref_local"
    )
    rs_h_ok, rs_h_msg = compile_and_run_rust_test(
        rs_ref, rs_support, rs_hidden, "", task_tmp, "rust_ref_hidden"
    )
    if rs_l_ok and rs_h_ok:
        notes.append(f"[PASS] 4. Rust reference passed local ({rs_l_msg}) & hidden ({rs_h_msg})")
    else:
        ok_all = False
        if not rs_l_ok:
            notes.append(f"[FAIL] 4a. Rust reference failed local tests:\n{rs_l_msg}")
        if not rs_h_ok:
            notes.append(f"[FAIL] 4b. Rust reference failed hidden acceptance:\n{rs_h_msg}")

    return ok_all, notes


def main() -> int:
    parser = argparse.ArgumentParser(description="Validate examples/benchmark_ab_v13 task pack.")
    parser.add_argument("--axiom-bin", default=None, help="Path to axiom CLI binary.")
    parser.add_argument("--task", default=None, help="Validate a single task id only.")
    args = parser.parse_args()

    axiom_bin = locate_axiom_bin(args.axiom_bin)
    manifest = json.loads((PACK_DIR / "tasks.json").read_text(encoding="utf-8"))
    tasks = manifest["tasks"]
    if args.task:
        tasks = [t for t in tasks if t["id"] == args.task]
        if not tasks:
            print(f"Task not found: {args.task}", file=sys.stderr)
            return 2

    print(f"Using axiom binary: {axiom_bin}")
    print(f"Validating {len(tasks)} task(s) from {PACK_DIR / 'tasks.json'}\n")

    passed = 0
    with tempfile.TemporaryDirectory(prefix="axiom_ab_v13_") as td:
        tmp_root = Path(td)
        for task in tasks:
            ok, notes = validate_task(task, axiom_bin, tmp_root)
            status = "PASS" if ok else "FAIL"
            print(f"=== [{status}] {task['id']} ({task['category']}) ===")
            for n in notes:
                print(f"  {n}")
            if ok:
                passed += 1

    print(f"\nSummary: {passed}/{len(tasks)} tasks PASSED")
    return 0 if passed == len(tasks) else 1


if __name__ == "__main__":
    raise SystemExit(main())
