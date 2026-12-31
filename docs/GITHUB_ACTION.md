# Axiom Official GitHub Action

The official composite GitHub Action ([`action.yml`](../action.yml)) runs fail-closed Z3 SMT verification, contract mutation falsification, lossless format checking, offline `ProofCertificate` auditing, and SARIF 2.1.0 Code Scanning uploads in GitHub Actions on **Ubuntu, macOS, and Windows**.

---

## Quickstart

The examples below target the `v1.4.2` tag once its release assets are available. Until then, use `v1.4.0` for both the Action ref and the CLI version to run a tagged build. To test this checkout in the Axiom repository, use `uses: ./` after `actions/checkout` and set `version: source` to build the CLI from the same source.

```yaml
name: Verify Axiom Core
on: [push, pull_request]

jobs:
  axiom:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      - name: Verify Axiom modules
        uses: VincentSai/Axiom@v1.4.2
        with:
          paths: |
            examples/option_result_demo.ax
            examples/list_quantifier_demo.ax
          version: 'v1.4.2'
          strict: 'true'
          check-contract-strength: 'true'
          fail-on-weak: 'true'
```

---

## Full Security Gate (SARIF Code Scanning + ProofCertificate + Solver Pinning)

```yaml
name: Axiom Formal Security Gate
on:
  push:
    branches: [main, master]
  pull_request:

permissions:
  contents: read
  security-events: write

jobs:
  verify:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      - name: Run Axiom Formal Verification
        id: axiom
        uses: VincentSai/Axiom@v1.4.2
        with:
          paths: |
            src/core/ledger.ax
            src/core/policy.ax
          version: 'v1.4.2'
          strict: 'true'
          check-contract-strength: 'true'
          fail-on-weak: 'true'
          format-check: 'true'
          emit-cert: 'artifacts/release_gate.cert.json'
          audit-cert: 'true'
          upload-sarif: 'true'
          sarif-category: 'axiom-verify'
          # Optional: pin exact Z3 binary SHA-256 digest
          # pin-solver-sha256: '<64-hex-sha256>'

      - name: Upload ProofCertificate artifact
        if: steps.axiom.outputs.cert-file != ''
        uses: actions/upload-artifact@v4
        with:
          name: axiom-proof-certificate
          path: ${{ steps.axiom.outputs.cert-file }}
```

> **Note**: SARIF 2.1.0 reports are written **even when verification fails** so GitHub Code Scanning receives `AX001`–`AX009` findings (including `AX004` unresolved holes and contract violations) on failing pull requests.

---

## Inputs

| Input | Required | Default | Description |
| :--- | :---: | :--- | :--- |
| `paths` | yes | — | One or more `.ax` files or directories (whitespace- or newline-separated; `#` comment lines ignored). |
| `version` | no | `'v1.4.2'` | Pinned release tag (recommended, e.g., `v1.4.2`). Also accepts `'latest'` (explicit opt-in; emits a drift warning in logs and Job Summary), `'source'` (build from action repo), or `'path'` (use pre-installed `axiom` on `PATH`). |
| `axiom-bin` | no | `''` | Explicit path to a prebuilt `axiom` binary (overrides `version`). |
| `repository` | no | `'VincentSai/Axiom'` | GitHub repository slug hosting Axiom release archives. |
| `github-token` | no | `${{ github.token }}` | Optional token for GitHub Releases API requests. |
| `install-z3` | no | `'true'` | Automatically install Microsoft Z3 if missing (`apt-get` on Linux, `brew` on macOS, `choco` on Windows with real `z3.exe` resolution). |
| `strict` | no | `'true'` | Require formal Z3 proofs (`Proved`); reject `Sampled` and `Skipped`. |
| `check-contract-strength` | no | `'false'` | Run mutation-based contract falsification to detect weak specifications. |
| `fail-on-weak` | no | `'false'` | Fail the action on weak specifications (automatically enables `check-contract-strength`). |
| `max-mutants` | no | `''` | Optional cap on deterministic AST mutants evaluated per function. |
| `format-check` | no | `'false'` | Run lossless `axiom fmt --check` before verification. |
| `emit-cert` | no | `''` | Output path for a sealed offline-auditable `ProofCertificate` JSON file. |
| `audit-cert` | no | `'true'` | Run `axiom audit-cert` on the emitted certificate (`--require-strong` when contract strength is enabled). |
| `sarif-file` | no | `''` | Path to write a SARIF 2.1.0 report (auto-defaults to `$RUNNER_TEMP/axiom.sarif.json` when `upload-sarif: 'true'`). |
| `upload-sarif` | no | `'false'` | Upload SARIF results to GitHub Code Scanning (`github/codeql-action/upload-sarif@v3`). |
| `sarif-category` | no | `'axiom-verify'` | Category label for uploaded SARIF results. |
| `pin-solver-sha256` | no | `''` | Optional 64-hex SHA-256 digest pinning the expected Z3 solver binary. |
| `working-directory` | no | `'.'` | Working directory for Axiom commands. |

## Outputs

| Output | Description |
| :--- | :--- |
| `status` | `'passed'` or `'failed'`. |
| `axiom-bin` | Resolved path to the Axiom CLI binary used. |
| `solver-sha256` | SHA-256 digest of the sealed Z3 binary reported by `axiom doctor --json`. |
| `verification-profile` | Active Axiom verification profile identifier. |
| `cert-file` | Absolute path to the emitted `ProofCertificate` JSON file (if requested). |
| `sarif-file` | Absolute path to the generated SARIF 2.1.0 report (if generated). |

---

## Security & Trust Guarantees

- **No shell interpolation of inputs**: All action inputs are passed strictly through `env:` to the stdlib-only driver [`.github/actions/axiom-verify/run_action.py`](../.github/actions/axiom-verify/run_action.py); zero `shell=True` calls are used.
- **Verified release downloads**: Prebuilt release archives are matched against their published `.sha256` checksum asset and fail closed on any missing checksum or digest mismatch.
- **Safe archive extraction**: Zip and tar extractors reject absolute paths, drive-letter paths, `..` traversal, special device files, and symlinks escaping the extraction directory.
- **Fail-closed verification**: Verification runs `axiom doctor --json`, optional `axiom fmt --check`, single-pass `axiom verify` (JSON or SARIF), and optional `axiom audit-cert`, writing a structured Markdown Job Summary on both pass and fail.
