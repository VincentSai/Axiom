#!/usr/bin/env python3
"""Official Axiom GitHub Action driver (stdlib-only, cross-platform).

All inputs are read strictly from environment variables (never shell-interpolated).
No subprocess call uses shell=True. Release archives are SHA-256 verified and
extracted with strict path-traversal and symlink guards.
"""

from __future__ import annotations

import hashlib
import json
import os
import pathlib
import platform
import re
import shlex
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import urllib.error
import urllib.request
import zipfile
from typing import Any, Dict, List, Optional, Tuple

SHA256_RE = re.compile(r"^[0-9a-fA-F]{64}$")
SAFE_TAG_RE = re.compile(r"^v?[0-9A-Za-z][0-9A-Za-z._-]*$")
DEFAULT_REPO = "VincentSai/Axiom"
DEFAULT_VERSION = "v1.4.2"
LATEST_DRIFT_WARNING = (
    "Using `version: 'latest'` floats on the newest Axiom CLI release. "
    "Verification results may drift across CLI releases; pin an explicit release tag "
    f"(e.g., `version: '{DEFAULT_VERSION}'`) for reproducible CI."
)


class ActionError(RuntimeError):
    """Fail-closed action configuration or execution error."""


def parse_bool(raw: Optional[str], default: bool, name: str) -> bool:
    if raw is None or raw.strip() == "":
        return default
    val = raw.strip().lower()
    if val in ("true", "1", "yes"):
        return True
    if val in ("false", "0", "no"):
        return False
    raise ActionError(f"Invalid boolean value for `{name}`: {raw!r} (expected 'true' or 'false')")


def parse_optional_positive_int(raw: Optional[str], name: str) -> Optional[int]:
    if raw is None or raw.strip() == "":
        return None
    try:
        value = int(raw.strip())
    except ValueError as exc:
        raise ActionError(f"Invalid integer value for `{name}`: {raw!r}") from exc
    if value <= 0:
        raise ActionError(f"`{name}` must be a positive integer, got {value}")
    return value


def parse_optional_sha256(raw: Optional[str], name: str) -> Optional[str]:
    if raw is None or raw.strip() == "":
        return None
    digest = raw.strip().lower()
    if not SHA256_RE.match(digest):
        raise ActionError(f"`{name}` must be a 64-character hex SHA-256 digest, got {raw!r}")
    return digest


def parse_paths(raw: Optional[str]) -> List[str]:
    if raw is None or raw.strip() == "":
        raise ActionError("`paths` input is required and cannot be empty")
    paths: List[str] = []
    for line in raw.splitlines():
        stripped = line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        paths.extend(shlex.split(stripped, posix=(os.name != "nt")))
    cleaned = [p.strip() for p in paths if p.strip()]
    if not cleaned:
        raise ActionError("`paths` input resolved to zero paths")
    return cleaned


def detect_release_target() -> Tuple[str, str, str]:
    """Return (target_triple, archive_ext, binary_name) for the current runner."""
    system = platform.system().lower()
    machine = platform.machine().lower()

    if system == "linux":
        if machine in ("x86_64", "amd64"):
            return ("x86_64-unknown-linux-gnu", "tar.gz", "axiom")
    elif system == "windows":
        if machine in ("amd64", "x86_64"):
            return ("x86_64-pc-windows-msvc", "zip", "axiom.exe")
    elif system == "darwin":
        if machine in ("arm64", "aarch64"):
            return ("aarch64-apple-darwin", "tar.gz", "axiom")
        if machine in ("x86_64", "amd64"):
            return ("x86_64-apple-darwin", "tar.gz", "axiom")

    raise ActionError(
        f"Unsupported runner platform for prebuilt Axiom binaries: system={system!r}, machine={machine!r}. "
        "Use `version: source` or provide `axiom-bin`."
    )


def parse_sha256_file(text: str, expected_filename: str) -> str:
    """Parse a standard `<hex>  <filename>` or single-digest `.sha256` file."""
    for line in text.splitlines():
        stripped = line.strip()
        if not stripped:
            continue
        parts = stripped.split()
        if len(parts) == 1 and SHA256_RE.match(parts[0]):
            return parts[0].lower()
        if len(parts) >= 2 and SHA256_RE.match(parts[0]):
            fname = parts[1].lstrip("*")
            if pathlib.PurePosixPath(fname).name == pathlib.PurePosixPath(expected_filename).name:
                return parts[0].lower()
    raise ActionError(f"Could not parse SHA-256 digest for `{expected_filename}` from checksum file")


def verify_file_sha256(path: pathlib.Path, expected_hex: str) -> str:
    hasher = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(65536), b""):
            hasher.update(chunk)
    actual = hasher.hexdigest().lower()
    expected = expected_hex.strip().lower()
    if actual != expected:
        raise ActionError(
            f"SHA-256 mismatch for {path.name}: expected {expected}, got {actual} (fail-closed)"
        )
    return actual


def _is_within_directory(base_dir: pathlib.Path, target: pathlib.Path) -> bool:
    base_resolved = base_dir.resolve()
    target_resolved = target.resolve()
    try:
        target_resolved.relative_to(base_resolved)
        return True
    except ValueError:
        return False


def _validate_archive_member_path(member_name: str, dest_dir: pathlib.Path) -> pathlib.Path:
    if not member_name or "\x00" in member_name:
        raise ActionError(f"Unsafe archive member name: {member_name!r}")
    normalized = member_name.replace("\\", "/")
    if normalized.startswith("/") or re.match(r"^[A-Za-z]:", normalized):
        raise ActionError(f"Refusing absolute archive member path: {member_name!r}")
    parts = pathlib.PurePosixPath(normalized).parts
    if any(part == ".." for part in parts):
        raise ActionError(f"Refusing path-traversal archive member: {member_name!r}")
    target = dest_dir.joinpath(*parts)
    if not _is_within_directory(dest_dir, target):
        raise ActionError(f"Archive member escapes extraction directory: {member_name!r}")
    return target


def safe_extract_zip(archive_path: pathlib.Path, dest_dir: pathlib.Path) -> None:
    dest_dir.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(archive_path, "r") as zf:
        for info in zf.infolist():
            target = _validate_archive_member_path(info.filename, dest_dir)
            unix_mode = (info.external_attr >> 16) & 0o170000
            if unix_mode == stat.S_IFLNK:
                raise ActionError(f"Refusing symlink member in zip archive: {info.filename!r}")
            if info.is_dir():
                target.mkdir(parents=True, exist_ok=True)
            else:
                target.parent.mkdir(parents=True, exist_ok=True)
                with zf.open(info, "r") as src, target.open("wb") as dst:
                    shutil.copyfileobj(src, dst)


def safe_extract_tar(archive_path: pathlib.Path, dest_dir: pathlib.Path) -> None:
    dest_dir.mkdir(parents=True, exist_ok=True)
    with tarfile.open(archive_path, "r:gz") as tf:
        for member in tf.getmembers():
            target = _validate_archive_member_path(member.name, dest_dir)
            if member.issym() or member.islnk():
                link_target = (target.parent / member.linkname).resolve()
                if member.linkname.startswith("/") or not _is_within_directory(dest_dir, link_target):
                    raise ActionError(
                        f"Refusing symlink/hardlink escaping extraction dir: {member.name!r} -> {member.linkname!r}"
                    )
                continue
            if member.isdev() or member.isfifo():
                raise ActionError(f"Refusing special file in tar archive: {member.name!r}")
            if member.isdir():
                target.mkdir(parents=True, exist_ok=True)
            elif member.isfile():
                target.parent.mkdir(parents=True, exist_ok=True)
                src = tf.extractfile(member)
                if src is None:
                    continue
                with src, target.open("wb") as dst:
                    shutil.copyfileobj(src, dst)
                if os.name != "nt":
                    os.chmod(target, member.mode & 0o755)


def _github_request(url: str, token: Optional[str]) -> bytes:
    headers = {
        "User-Agent": "axiom-github-action",
        "Accept": "application/vnd.github+json",
    }
    if token:
        headers["Authorization"] = f"Bearer {token}"
    req = urllib.request.Request(url, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=60) as resp:
            return resp.read()
    except urllib.error.HTTPError as exc:
        raise ActionError(f"GitHub request failed ({exc.code}) for {url}: {exc.reason}") from exc
    except urllib.error.URLError as exc:
        raise ActionError(f"Network error downloading {url}: {exc.reason}") from exc


def download_release_binary(
    repository: str,
    version: str,
    token: Optional[str],
    runner_temp: pathlib.Path,
) -> pathlib.Path:
    if not re.match(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$", repository):
        raise ActionError(f"Invalid GitHub repository slug: {repository!r}")
    if version.lower() == "latest":
        api_url = f"https://api.github.com/repos/{repository}/releases/latest"
    else:
        tag = version if version.startswith("v") else f"v{version}"
        if not SAFE_TAG_RE.match(tag):
            raise ActionError(f"Invalid release version/tag: {version!r}")
        api_url = f"https://api.github.com/repos/{repository}/releases/tags/{tag}"

    release_data = json.loads(_github_request(api_url, token).decode("utf-8"))
    tag = str(release_data.get("tag_name") or "").strip()
    if not tag or not SAFE_TAG_RE.match(tag):
        raise ActionError(f"Release response missing valid tag_name from {api_url}")

    target, ext, binary_name = detect_release_target()
    asset_name = f"axiom-{tag}-{target}.{ext}"
    checksum_name = f"{asset_name}.sha256"

    assets: Dict[str, str] = {}
    for item in release_data.get("assets") or []:
        name = item.get("name")
        dl_url = item.get("browser_download_url")
        if name and dl_url:
            assets[str(name)] = str(dl_url)

    if asset_name not in assets:
        raise ActionError(
            f"Release `{tag}` in `{repository}` does not contain expected asset `{asset_name}`."
        )
    if checksum_name not in assets:
        raise ActionError(
            f"Release `{tag}` in `{repository}` is missing checksum asset `{checksum_name}` (fail-closed)."
        )

    install_dir = runner_temp / f"axiom-bin-{tag}"
    bin_path = install_dir / binary_name
    if bin_path.is_file():
        return bin_path

    with tempfile.TemporaryDirectory(prefix="axiom-dl-") as tmpdir:
        tmp = pathlib.Path(tmpdir)
        archive_path = tmp / asset_name
        archive_bytes = _github_request(assets[asset_name], token)
        archive_path.write_bytes(archive_bytes)

        checksum_text = _github_request(assets[checksum_name], token).decode("utf-8")
        expected_sha = parse_sha256_file(checksum_text, asset_name)
        verify_file_sha256(archive_path, expected_sha)

        if install_dir.exists():
            shutil.rmtree(install_dir)
        if ext == "zip":
            safe_extract_zip(archive_path, install_dir)
        else:
            safe_extract_tar(archive_path, install_dir)

    if not bin_path.is_file():
        raise ActionError(f"Extracted archive `{asset_name}` did not contain `{binary_name}`")
    if os.name != "nt":
        current_mode = bin_path.stat().st_mode
        bin_path.chmod(current_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    return bin_path


def resolve_axiom_bin(env: Dict[str, str], working_dir: pathlib.Path) -> pathlib.Path:
    explicit_bin = (env.get("INPUT_AXIOM_BIN") or "").strip()
    if explicit_bin:
        candidate = pathlib.Path(explicit_bin)
        if not candidate.is_absolute():
            cwd_candidate = pathlib.Path.cwd() / candidate
            wd_candidate = working_dir / candidate
            if cwd_candidate.is_file():
                candidate = cwd_candidate
            elif wd_candidate.is_file():
                candidate = wd_candidate
        resolved = candidate.resolve()
        if not resolved.is_file():
            raise ActionError(f"`axiom-bin` does not exist or is not a file: {explicit_bin}")
        return resolved

    version = (env.get("INPUT_VERSION") or "").strip() or DEFAULT_VERSION
    if version.lower() == "path":
        found = shutil.which("axiom")
        if not found:
            raise ActionError("`version: path` selected, but `axiom` was not found on PATH")
        return pathlib.Path(found).resolve()

    if version.lower() == "source":
        action_path = pathlib.Path(env.get("ACTION_PATH") or pathlib.Path(__file__).resolve().parents[3])
        if not (action_path / "Cargo.toml").is_file():
            raise ActionError(f"`version: source` cannot find Cargo.toml in {action_path}")
        proc = subprocess.run(
            ["cargo", "build", "--release", "-p", "axiom-cli"],
            cwd=str(action_path),
            check=False,
        )
        if proc.returncode != 0:
            raise ActionError(f"`cargo build --release -p axiom-cli` failed (exit {proc.returncode})")
        exe_name = "axiom.exe" if os.name == "nt" else "axiom"
        built = (action_path / "target" / "release" / exe_name).resolve()
        if not built.is_file():
            raise ActionError(f"Expected built binary at {built}, but it was not found")
        return built

    repo = (env.get("INPUT_REPOSITORY") or DEFAULT_REPO).strip()
    token = (env.get("INPUT_GITHUB_TOKEN") or "").strip() or None
    runner_temp = pathlib.Path(env.get("RUNNER_TEMP") or tempfile.gettempdir())
    bin_path = download_release_binary(repo, version, token, runner_temp)

    github_path = env.get("GITHUB_PATH")
    if github_path:
        with open(github_path, "a", encoding="utf-8") as fh:
            fh.write(f"{bin_path.parent}\n")
    return bin_path


def run_cli(
    argv: List[str],
    cwd: pathlib.Path,
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        argv,
        cwd=str(cwd),
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )


def write_github_outputs(output_file: Optional[str], values: Dict[str, str]) -> None:
    if not output_file:
        return
    with open(output_file, "a", encoding="utf-8") as fh:
        for key, value in values.items():
            clean = value.replace("\r", "").replace("\n", " ")
            fh.write(f"{key}={clean}\n")


def write_step_summary(
    summary_file: Optional[str],
    status: str,
    paths: List[str],
    strict: bool,
    check_strength: bool,
    fail_on_weak: bool,
    format_check: bool,
    verification_profile: str,
    solver_version: str,
    solver_sha256: str,
    verify_rc: int,
    sarif_findings: Optional[int],
    cert_path: Optional[str],
    cert_audit_status: str,
    notes: List[str],
) -> None:
    if not summary_file:
        return
    badge = "PASSED" if status == "passed" else "FAILED"
    lines = [
        f"## Axiom Verification: {badge}",
        "",
        "| Field | Value |",
        "| :--- | :--- |",
        f"| **Status** | `{status}` |",
        f"| **Paths** | `{' '.join(paths)}` |",
        f"| **Mode** | `strict={str(strict).lower()}`, `check-contract-strength={str(check_strength).lower()}`, `fail-on-weak={str(fail_on_weak).lower()}`, `format-check={str(format_check).lower()}` |",
        f"| **Verification Profile** | `{verification_profile or 'unknown'}` |",
        f"| **Z3 Solver** | `{solver_version or 'unknown'}` |",
        f"| **Z3 SHA-256** | `{solver_sha256 or 'unknown'}` |",
        f"| **Verify Exit Code** | `{verify_rc}` |",
    ]
    if sarif_findings is not None:
        lines.append(f"| **SARIF Results** | `{sarif_findings}` |")
    if cert_path:
        lines.append(f"| **ProofCertificate** | `{cert_path}` ({cert_audit_status}) |")
    if notes:
        lines.extend(["", "### Details", ""])
        for note in notes:
            lines.append(f"- {note}")
    lines.append("")
    with open(summary_file, "a", encoding="utf-8") as fh:
        fh.write("\n".join(lines))


def count_sarif_results(sarif_doc: Dict[str, Any]) -> int:
    total = 0
    for run in sarif_doc.get("runs") or []:
        if isinstance(run, dict):
            total += len(run.get("results") or [])
    return total


def main(environ: Optional[Dict[str, str]] = None) -> int:
    env = dict(os.environ if environ is None else environ)
    output_file = env.get("GITHUB_OUTPUT")
    summary_file = env.get("GITHUB_STEP_SUMMARY")
    notes: List[str] = []

    solver_sha256 = ""
    solver_version = ""
    verification_profile = ""
    cert_file_out = ""
    sarif_file_out = ""
    axiom_bin_out = ""
    sarif_findings: Optional[int] = None
    cert_audit_status = "not requested"
    verify_rc = -1

    paths: List[str] = []
    strict = True
    check_strength = False
    fail_on_weak = False
    format_check = False

    try:
        paths = parse_paths(env.get("INPUT_PATHS"))
        strict = parse_bool(env.get("INPUT_STRICT"), True, "strict")
        check_strength = parse_bool(
            env.get("INPUT_CHECK_CONTRACT_STRENGTH"), False, "check-contract-strength"
        )
        fail_on_weak = parse_bool(env.get("INPUT_FAIL_ON_WEAK"), False, "fail-on-weak")
        if fail_on_weak:
            check_strength = True
        format_check = parse_bool(env.get("INPUT_FORMAT_CHECK"), False, "format-check")
        audit_cert = parse_bool(env.get("INPUT_AUDIT_CERT"), True, "audit-cert")
        upload_sarif = parse_bool(env.get("INPUT_UPLOAD_SARIF"), False, "upload-sarif")
        max_mutants = parse_optional_positive_int(env.get("INPUT_MAX_MUTANTS"), "max-mutants")
        pin_solver_sha256 = parse_optional_sha256(
            env.get("INPUT_PIN_SOLVER_SHA256"), "pin-solver-sha256"
        )

        working_dir_raw = (env.get("INPUT_WORKING_DIRECTORY") or ".").strip()
        working_dir = pathlib.Path(working_dir_raw).resolve()
        if not working_dir.is_dir():
            raise ActionError(f"`working-directory` does not exist or is not a directory: {working_dir_raw}")

        emit_cert_raw = (env.get("INPUT_EMIT_CERT") or "").strip()
        sarif_file_raw = (env.get("INPUT_SARIF_FILE") or "").strip()
        if upload_sarif and not sarif_file_raw:
            runner_temp = pathlib.Path(env.get("RUNNER_TEMP") or tempfile.gettempdir())
            sarif_file_raw = str(runner_temp / "axiom.sarif.json")

        requested_version = (env.get("INPUT_VERSION") or "").strip()
        if requested_version.lower() == "latest":
            print(f"::warning::{LATEST_DRIFT_WARNING}")
            notes.append(f"Warning: {LATEST_DRIFT_WARNING}")

        axiom_bin = resolve_axiom_bin(env, working_dir)
        axiom_bin_out = str(axiom_bin)
        print(f"Using Axiom binary: {axiom_bin}")

        # 1. Toolchain health & sealed Z3 identity (+ optional solver SHA-256 pinning)
        doctor_cmd = [str(axiom_bin), "doctor", "--json"]
        if pin_solver_sha256:
            doctor_cmd.extend(["--pin-solver-sha256", pin_solver_sha256])
        doctor_proc = run_cli(doctor_cmd, cwd=working_dir)
        if doctor_proc.stdout.strip():
            try:
                doctor_json = json.loads(doctor_proc.stdout)
                verification_profile = str(doctor_json.get("verification_profile") or "")
                solver_obj = doctor_json.get("solver") or {}
                if isinstance(solver_obj, dict):
                    solver_sha256 = str(solver_obj.get("sha256") or "")
                    solver_version = str(solver_obj.get("version") or "")
            except json.JSONDecodeError:
                pass
        if doctor_proc.returncode != 0:
            if doctor_proc.stderr.strip():
                print(doctor_proc.stderr.strip(), file=sys.stderr)
            raise ActionError(f"`axiom doctor` failed with exit code {doctor_proc.returncode}")

        # 2. Optional lossless formatting check
        if format_check:
            fmt_cmd = [str(axiom_bin), "fmt", *paths, "--check"]
            fmt_proc = run_cli(fmt_cmd, cwd=working_dir)
            if fmt_proc.stdout.strip():
                print(fmt_proc.stdout.strip())
            if fmt_proc.stderr.strip():
                print(fmt_proc.stderr.strip(), file=sys.stderr)
            if fmt_proc.returncode != 0:
                raise ActionError(f"`axiom fmt --check` failed with exit code {fmt_proc.returncode}")
            notes.append("Formatting check (`axiom fmt --check`) passed.")

        # 3. Single-pass fail-closed verification (SARIF or JSON)
        verify_cmd = [str(axiom_bin), "verify", *paths]
        if strict:
            verify_cmd.append("--strict")
        if check_strength:
            verify_cmd.append("--check-contract-strength")
        if fail_on_weak:
            verify_cmd.append("--fail-on-weak")
        if max_mutants is not None:
            verify_cmd.extend(["--max-mutants", str(max_mutants)])
        if emit_cert_raw:
            verify_cmd.extend(["--emit-cert", emit_cert_raw])
        if pin_solver_sha256:
            verify_cmd.extend(["--pin-solver-sha256", pin_solver_sha256])
        if sarif_file_raw:
            verify_cmd.extend(["--format", "sarif"])
        else:
            verify_cmd.extend(["--format", "json"])

        verify_proc = run_cli(verify_cmd, cwd=working_dir)
        verify_rc = verify_proc.returncode
        if verify_proc.stderr.strip():
            print(verify_proc.stderr.strip(), file=sys.stderr)

        # Persist SARIF immediately even when verification fails so Code Scanning receives alerts.
        if sarif_file_raw:
            sarif_dest = pathlib.Path(sarif_file_raw)
            if not sarif_dest.is_absolute():
                sarif_dest = (working_dir / sarif_dest).resolve()
            stdout_text = verify_proc.stdout.strip()
            if stdout_text:
                try:
                    sarif_doc = json.loads(stdout_text)
                    if isinstance(sarif_doc, dict) and "runs" in sarif_doc:
                        sarif_dest.parent.mkdir(parents=True, exist_ok=True)
                        sarif_dest.write_text(stdout_text + "\n", encoding="utf-8")
                        sarif_file_out = str(sarif_dest)
                        sarif_findings = count_sarif_results(sarif_doc)
                        notes.append(f"Wrote SARIF 2.1.0 report ({sarif_findings} result(s)) to `{sarif_dest}`.")
                    else:
                        notes.append("Verification stdout was JSON but lacked SARIF `runs`; skipped writing SARIF.")
                except json.JSONDecodeError as exc:
                    notes.append(f"Could not parse SARIF output as JSON: {exc}")
        elif verify_proc.stdout.strip():
            print(verify_proc.stdout.strip())

        if verify_rc != 0:
            raise ActionError(f"`axiom verify` failed with exit code {verify_rc}")

        # 4. Optional offline ProofCertificate audit
        if emit_cert_raw:
            cert_dest = pathlib.Path(emit_cert_raw)
            if not cert_dest.is_absolute():
                cert_dest = (working_dir / cert_dest).resolve()
            if not cert_dest.is_file():
                raise ActionError(f"Expected ProofCertificate at `{cert_dest}`, but it was not created")
            cert_file_out = str(cert_dest)

            if audit_cert:
                audit_cmd = [str(axiom_bin), "audit-cert", str(cert_dest)]
                if check_strength:
                    audit_cmd.append("--require-strong")
                if pin_solver_sha256:
                    audit_cmd.extend(["--pin-solver-sha256", pin_solver_sha256])
                audit_cmd.append("--json")
                audit_proc = run_cli(audit_cmd, cwd=working_dir)
                if audit_proc.stdout.strip():
                    print(audit_proc.stdout.strip())
                if audit_proc.stderr.strip():
                    print(audit_proc.stderr.strip(), file=sys.stderr)
                if audit_proc.returncode != 0:
                    cert_audit_status = "FAILED"
                    raise ActionError(f"`axiom audit-cert` failed with exit code {audit_proc.returncode}")
                cert_audit_status = "audited PASS"
                notes.append(f"ProofCertificate audited successfully (`{cert_dest}`).")
            else:
                cert_audit_status = "emitted (audit skipped)"

        write_github_outputs(
            output_file,
            {
                "status": "passed",
                "axiom-bin": axiom_bin_out,
                "solver-sha256": solver_sha256,
                "verification-profile": verification_profile,
                "cert-file": cert_file_out,
                "sarif-file": sarif_file_out,
            },
        )
        write_step_summary(
            summary_file,
            status="passed",
            paths=paths,
            strict=strict,
            check_strength=check_strength,
            fail_on_weak=fail_on_weak,
            format_check=format_check,
            verification_profile=verification_profile,
            solver_version=solver_version,
            solver_sha256=solver_sha256,
            verify_rc=verify_rc,
            sarif_findings=sarif_findings,
            cert_path=cert_file_out or None,
            cert_audit_status=cert_audit_status,
            notes=notes,
        )
        print("Axiom verification passed.")
        return 0

    except ActionError as exc:
        print(f"error: {exc}", file=sys.stderr)
        notes.append(str(exc))
        write_github_outputs(
            output_file,
            {
                "status": "failed",
                "axiom-bin": axiom_bin_out,
                "solver-sha256": solver_sha256,
                "verification-profile": verification_profile,
                "cert-file": cert_file_out,
                "sarif-file": sarif_file_out,
            },
        )
        write_step_summary(
            summary_file,
            status="failed",
            paths=paths or ["(unset)"],
            strict=strict,
            check_strength=check_strength,
            fail_on_weak=fail_on_weak,
            format_check=format_check,
            verification_profile=verification_profile,
            solver_version=solver_version,
            solver_sha256=solver_sha256,
            verify_rc=verify_rc,
            sarif_findings=sarif_findings,
            cert_path=cert_file_out or None,
            cert_audit_status=cert_audit_status,
            notes=notes,
        )
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
