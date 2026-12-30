#!/usr/bin/env python3
"""Unit and live-Z3 end-to-end tests for the official Axiom GitHub Action driver."""

from __future__ import annotations

import contextlib
import hashlib
import io
import json
import os
import pathlib
import re
import sys
import tarfile
import tempfile
import unittest
from unittest import mock
import zipfile

ACTION_DIR = pathlib.Path(__file__).resolve().parent
REPO_ROOT = ACTION_DIR.parents[2]
sys.path.insert(0, str(ACTION_DIR))

import run_action  # noqa: E402


def find_test_axiom_bin() -> pathlib.Path:
    env_bin = os.environ.get("AXIOM_TEST_BIN")
    if env_bin:
        p = pathlib.Path(env_bin).resolve()
        if p.is_file():
            return p
        raise RuntimeError(f"AXIOM_TEST_BIN does not exist: {p}")

    exe = "axiom.exe" if os.name == "nt" else "axiom"
    for candidate in (
        REPO_ROOT / "target" / "release" / exe,
        REPO_ROOT / "target" / "debug" / exe,
    ):
        if candidate.is_file():
            return candidate.resolve()
    raise RuntimeError("Could not find axiom binary; build `cargo build -p axiom-cli` or set AXIOM_TEST_BIN.")


def parse_cargo_workspace_version(cargo_toml: pathlib.Path) -> str:
    in_workspace_pkg = False
    for raw_line in cargo_toml.read_text(encoding="utf-8").splitlines():
        stripped = raw_line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        if stripped.startswith("[") and stripped.endswith("]"):
            in_workspace_pkg = stripped == "[workspace.package]"
            continue
        if in_workspace_pkg:
            m = re.match(r"""^version\s*=\s*"([^"]+)"\s*$""", stripped)
            if m:
                return m.group(1)
    raise RuntimeError(f"Could not find [workspace.package].version in {cargo_toml}")


def parse_action_default_version(action_yml: pathlib.Path) -> str:
    in_inputs = False
    in_version = False
    for raw_line in action_yml.read_text(encoding="utf-8").splitlines():
        stripped = raw_line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        indent = len(raw_line) - len(raw_line.lstrip(" "))
        if indent == 0:
            in_inputs = stripped == "inputs:"
            in_version = False
            continue
        if in_inputs and indent == 2:
            in_version = stripped == "version:"
            continue
        if in_inputs and in_version and indent == 4 and stripped.startswith("default:"):
            m = re.match(r"""^default:\s*(?:'([^']*)'|"([^"]*)"|([^#\s]+))(?:\s+#.*)?$""", stripped)
            if m:
                return next(g for g in m.groups() if g is not None)
    raise RuntimeError(f"Could not find inputs.version.default in {action_yml}")


def parse_github_outputs(path: pathlib.Path) -> dict[str, str]:
    values: dict[str, str] = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        if "=" in line:
            k, v = line.split("=", 1)
            values[k] = v
    return values


class TestRunActionUnit(unittest.TestCase):
    def test_parse_bool(self) -> None:
        self.assertTrue(run_action.parse_bool("true", False, "x"))
        self.assertTrue(run_action.parse_bool("TRUE", False, "x"))
        self.assertFalse(run_action.parse_bool("false", True, "x"))
        self.assertTrue(run_action.parse_bool("", True, "x"))
        with self.assertRaises(run_action.ActionError):
            run_action.parse_bool("maybe", False, "x")

    def test_parse_optional_positive_int(self) -> None:
        self.assertIsNone(run_action.parse_optional_positive_int("", "max-mutants"))
        self.assertEqual(run_action.parse_optional_positive_int("12", "max-mutants"), 12)
        with self.assertRaises(run_action.ActionError):
            run_action.parse_optional_positive_int("0", "max-mutants")
        with self.assertRaises(run_action.ActionError):
            run_action.parse_optional_positive_int("abc", "max-mutants")

    def test_parse_optional_sha256(self) -> None:
        good = "A" * 64
        self.assertEqual(run_action.parse_optional_sha256(good, "pin"), "a" * 64)
        self.assertIsNone(run_action.parse_optional_sha256("   ", "pin"))
        with self.assertRaises(run_action.ActionError):
            run_action.parse_optional_sha256("deadbeef", "pin")

    def test_parse_paths(self) -> None:
        raw = """
        # comment ignored
        examples/option_result_demo.ax
        examples/list_quantifier_demo.ax  examples/namespaced_demo/main.ax
        """
        self.assertEqual(
            run_action.parse_paths(raw),
            [
                "examples/option_result_demo.ax",
                "examples/list_quantifier_demo.ax",
                "examples/namespaced_demo/main.ax",
            ],
        )
        with self.assertRaises(run_action.ActionError):
            run_action.parse_paths("   \n# only comments\n")

    def test_sha256_file_parse_and_verify(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            payload = pathlib.Path(tmpdir) / "axiom-test.tar.gz"
            payload.write_bytes(b"authentic-release-bytes")
            digest = hashlib.sha256(b"authentic-release-bytes").hexdigest()

            parsed = run_action.parse_sha256_file(f"{digest}  axiom-test.tar.gz\n", "axiom-test.tar.gz")
            self.assertEqual(parsed, digest)
            self.assertEqual(run_action.verify_file_sha256(payload, parsed), digest)

            with self.assertRaises(run_action.ActionError):
                run_action.verify_file_sha256(payload, "0" * 64)

    def test_safe_extract_zip_rejects_traversal(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            tmp = pathlib.Path(tmpdir)
            evil_zip = tmp / "evil.zip"
            with zipfile.ZipFile(evil_zip, "w") as zf:
                zf.writestr("../escape.txt", "boom")
            with self.assertRaises(run_action.ActionError):
                run_action.safe_extract_zip(evil_zip, tmp / "out")

            abs_zip = tmp / "abs.zip"
            with zipfile.ZipFile(abs_zip, "w") as zf:
                zf.writestr("C:\\Windows\\evil.txt", "boom")
            with self.assertRaises(run_action.ActionError):
                run_action.safe_extract_zip(abs_zip, tmp / "out2")

    def test_safe_extract_tar_rejects_traversal_and_escape_symlink(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            tmp = pathlib.Path(tmpdir)
            evil_tar = tmp / "evil.tar.gz"
            with tarfile.open(evil_tar, "w:gz") as tf:
                data = b"boom"
                info = tarfile.TarInfo(name="../escape.txt")
                info.size = len(data)
                tf.addfile(info, io.BytesIO(data))
            with self.assertRaises(run_action.ActionError):
                run_action.safe_extract_tar(evil_tar, tmp / "out")

            sym_tar = tmp / "sym.tar.gz"
            with tarfile.open(sym_tar, "w:gz") as tf:
                info = tarfile.TarInfo(name="bad_link")
                info.type = tarfile.SYMTYPE
                info.linkname = "../../etc/passwd"
                tf.addfile(info)
            with self.assertRaises(run_action.ActionError):
                run_action.safe_extract_tar(sym_tar, tmp / "out2")

    def test_action_yml_default_version_matches_cargo_workspace_version(self) -> None:
        cargo_version = parse_cargo_workspace_version(REPO_ROOT / "Cargo.toml")
        expected_tag = f"v{cargo_version}"
        action_default = parse_action_default_version(REPO_ROOT / "action.yml")
        self.assertEqual(action_default, expected_tag)
        self.assertEqual(run_action.DEFAULT_VERSION, expected_tag)

    def test_resolve_axiom_bin_defaults_to_pinned_version(self) -> None:
        expected_tag = f"v{parse_cargo_workspace_version(REPO_ROOT / 'Cargo.toml')}"
        with tempfile.TemporaryDirectory() as tmpdir:
            fake_bin = pathlib.Path(tmpdir) / "axiom"
            fake_bin.write_bytes(b"")
            for raw_version in (None, "", "   "):
                env = {"RUNNER_TEMP": tmpdir}
                if raw_version is not None:
                    env["INPUT_VERSION"] = raw_version
                with mock.patch.object(
                    run_action, "download_release_binary", return_value=fake_bin
                ) as dl_mock:
                    resolved = run_action.resolve_axiom_bin(env, pathlib.Path(tmpdir))
                    self.assertEqual(resolved, fake_bin)
                    dl_mock.assert_called_once()
                    self.assertEqual(dl_mock.call_args.args[1], expected_tag)


class TestRunActionLiveE2E(unittest.TestCase):
    def setUp(self) -> None:
        self.axiom_bin = find_test_axiom_bin()

    def test_pass_with_fmt_strength_cert_audit_and_sarif(self) -> None:
        with tempfile.TemporaryDirectory(prefix="axiom-action-pass-") as tmpdir:
            tmp = pathlib.Path(tmpdir)
            gh_out = tmp / "github_output.txt"
            gh_sum = tmp / "github_summary.md"
            cert_path = tmp / "ci.cert.json"
            sarif_path = tmp / "ci.sarif.json"

            env = dict(os.environ)
            env.pop("INPUT_VERSION", None)
            env.update(
                {
                    "INPUT_AXIOM_BIN": str(self.axiom_bin),
                    "INPUT_WORKING_DIRECTORY": str(REPO_ROOT),
                    "INPUT_PATHS": "\n".join(
                        [
                            "examples/option_result_demo.ax",
                            "examples/list_quantifier_demo.ax",
                            "examples/namespaced_demo/main.ax",
                        ]
                    ),
                    "INPUT_STRICT": "true",
                    "INPUT_CHECK_CONTRACT_STRENGTH": "true",
                    "INPUT_FAIL_ON_WEAK": "true",
                    "INPUT_FORMAT_CHECK": "true",
                    "INPUT_EMIT_CERT": str(cert_path),
                    "INPUT_AUDIT_CERT": "true",
                    "INPUT_SARIF_FILE": str(sarif_path),
                    "INPUT_UPLOAD_SARIF": "false",
                    "GITHUB_OUTPUT": str(gh_out),
                    "GITHUB_STEP_SUMMARY": str(gh_sum),
                }
            )
            rc = run_action.main(env)
            self.assertEqual(rc, 0, f"expected pass, summary={gh_sum.read_text(encoding='utf-8') if gh_sum.exists() else ''}")

            outputs = parse_github_outputs(gh_out)
            self.assertEqual(outputs["status"], "passed")
            self.assertTrue(len(outputs["solver-sha256"]) == 64)
            self.assertTrue(outputs["verification-profile"].startswith("axiom-smt-"))
            self.assertTrue(cert_path.is_file())
            self.assertTrue(sarif_path.is_file())

            cert_doc = json.loads(cert_path.read_text(encoding="utf-8"))
            self.assertEqual(cert_doc.get("schema_version"), "1.0.0")
            self.assertTrue(cert_doc.get("contract_strength_checked"))

            sarif_doc = json.loads(sarif_path.read_text(encoding="utf-8"))
            self.assertTrue(sarif_doc.get("runs"))

            summary = gh_sum.read_text(encoding="utf-8")
            self.assertIn("Axiom Verification: PASSED", summary)
            self.assertIn("audited PASS", summary)
            self.assertNotIn("version: 'latest'", summary)

    def test_explicit_latest_emits_drift_warning_and_summary_note(self) -> None:
        with tempfile.TemporaryDirectory(prefix="axiom-action-latest-") as tmpdir:
            tmp = pathlib.Path(tmpdir)
            gh_out = tmp / "github_output.txt"
            gh_sum = tmp / "github_summary.md"

            env = dict(os.environ)
            env.update(
                {
                    "INPUT_AXIOM_BIN": str(self.axiom_bin),
                    "INPUT_VERSION": "latest",
                    "INPUT_WORKING_DIRECTORY": str(REPO_ROOT),
                    "INPUT_PATHS": "examples/option_result_demo.ax",
                    "INPUT_STRICT": "true",
                    "INPUT_CHECK_CONTRACT_STRENGTH": "false",
                    "INPUT_FAIL_ON_WEAK": "false",
                    "INPUT_FORMAT_CHECK": "false",
                    "INPUT_EMIT_CERT": "",
                    "INPUT_AUDIT_CERT": "false",
                    "INPUT_SARIF_FILE": "",
                    "INPUT_UPLOAD_SARIF": "false",
                    "GITHUB_OUTPUT": str(gh_out),
                    "GITHUB_STEP_SUMMARY": str(gh_sum),
                }
            )
            stdout_buf = io.StringIO()
            with contextlib.redirect_stdout(stdout_buf):
                rc = run_action.main(env)
            self.assertEqual(rc, 0, f"expected pass, summary={gh_sum.read_text(encoding='utf-8') if gh_sum.exists() else ''}")

            stdout_text = stdout_buf.getvalue()
            self.assertIn("::warning::", stdout_text)
            self.assertIn("version: 'latest'", stdout_text)
            self.assertIn("drift", stdout_text.lower())

            summary = gh_sum.read_text(encoding="utf-8")
            self.assertIn("Axiom Verification: PASSED", summary)
            self.assertIn("version: 'latest'", summary)
            self.assertIn("drift", summary.lower())

    def test_fail_closed_writes_sarif_with_ax004(self) -> None:
        with tempfile.TemporaryDirectory(prefix="axiom-action-fail-") as tmpdir:
            tmp = pathlib.Path(tmpdir)
            gh_out = tmp / "github_output.txt"
            gh_sum = tmp / "github_summary.md"
            sarif_path = tmp / "fail.sarif.json"

            env = dict(os.environ)
            env.pop("INPUT_VERSION", None)
            env.update(
                {
                    "INPUT_AXIOM_BIN": str(self.axiom_bin),
                    "INPUT_WORKING_DIRECTORY": str(REPO_ROOT),
                    "INPUT_PATHS": "examples/hole_quickstart.ax",
                    "INPUT_STRICT": "true",
                    "INPUT_CHECK_CONTRACT_STRENGTH": "false",
                    "INPUT_FAIL_ON_WEAK": "false",
                    "INPUT_FORMAT_CHECK": "false",
                    "INPUT_EMIT_CERT": "",
                    "INPUT_AUDIT_CERT": "false",
                    "INPUT_SARIF_FILE": str(sarif_path),
                    "INPUT_UPLOAD_SARIF": "false",
                    "GITHUB_OUTPUT": str(gh_out),
                    "GITHUB_STEP_SUMMARY": str(gh_sum),
                }
            )
            rc = run_action.main(env)
            self.assertNotEqual(rc, 0, "expected unresolved hole to fail closed")

            outputs = parse_github_outputs(gh_out)
            self.assertEqual(outputs["status"], "failed")
            self.assertTrue(sarif_path.is_file(), "SARIF file must still be emitted on failure")

            sarif_doc = json.loads(sarif_path.read_text(encoding="utf-8"))
            rule_ids = {
                res.get("ruleId")
                for run in sarif_doc.get("runs") or []
                for res in run.get("results") or []
            }
            self.assertIn("AX004", rule_ids, f"expected AX004 in SARIF results, got {rule_ids}")

            summary = gh_sum.read_text(encoding="utf-8")
            self.assertIn("Axiom Verification: FAILED", summary)


    def test_release_workflow_is_atomic_12_assets_with_action_smoke_job(self) -> None:
        workflow_path = (
            pathlib.Path(__file__).resolve().parents[2] / "workflows" / "release.yml"
        )
        text = workflow_path.read_text(encoding="utf-8")

        # Exactly one GitHub Release publish step (atomic, only in publish-release).
        self.assertEqual(
            text.count("softprops/action-gh-release@v2"),
            1,
            "release.yml must publish atomically from a single softprops/action-gh-release@v2 step",
        )
        self.assertEqual(text.count("actions/upload-artifact@v4"), 3)
        self.assertIn("actions/download-artifact@v4", text)

        publish_idx = text.index("  publish-release:")
        verify_action_idx = text.index("  verify-published-action:")
        publish_block = text[publish_idx:verify_action_idx]
        verify_action_block = text[verify_action_idx:]

        self.assertIn(
            "needs: [verify-before-release, build-and-release, package-skills]",
            publish_block,
        )
        self.assertIn("softprops/action-gh-release@v2", publish_block)
        for expected_snippet in [
            "release_gate.cert.json",
            "axiom-skills-{tag}.zip",
            "axiom-{tag}-x86_64-pc-windows-msvc.zip",
            "axiom-{tag}-x86_64-unknown-linux-gnu.tar.gz",
            "axiom-{tag}-aarch64-apple-darwin.tar.gz",
            "axiom-{tag}-x86_64-apple-darwin.tar.gz",
            "len(actual_files) != 12",
        ]:
            self.assertIn(expected_snippet, publish_block)

        self.assertIn("needs: publish-release", verify_action_block)
        self.assertIn("ubuntu-latest", verify_action_block)
        self.assertIn("windows-latest", verify_action_block)
        self.assertIn("uses: ./", verify_action_block)
        self.assertIn("version: ${{ github.ref_name }}", verify_action_block)
        self.assertNotIn("axiom-bin:", verify_action_block)

    def test_ci_workflow_runs_wasm_ts_demo_and_zero_api_benchmark_validators(self) -> None:
        ci_path = pathlib.Path(__file__).resolve().parents[2] / "workflows" / "ci.yml"
        text = ci_path.read_text(encoding="utf-8")
        self.assertEqual(text.count("  examples-and-benchmarks:"), 1)
        for expected in [
            "  examples-and-benchmarks:",
            "wasm32-wasip2",
            "examples/wasm_ts_demo",
            "npm ci",
            "npm run build:wasm",
            "npm run typecheck",
            "npm test",
            "python3 examples/benchmark_hole_eval/run_eval.py --validate-suite",
            "python3 examples/benchmark_llm/run_benchmark.py --validate-suite",
            "examples/benchmark_hole_eval/test_run_eval.py",
        ]:
            self.assertIn(expected, text)


if __name__ == "__main__":
    unittest.main(verbosity=2)
