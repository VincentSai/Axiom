//! Content-addressed, offline-auditable proof certificates for Axiom verification runs.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{compute_module_hash, current_verification_profile_hash, CURRENT_VERIFICATION_PROFILE};

/// Current schema version for serialized [`ProofCertificate`] artifacts.
pub const CERTIFICATE_SCHEMA_VERSION: &str = "1.0.0";

/// Solver provenance recorded inside a [`ProofCertificate`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertSolverInfo {
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// Digest record for an imported dependency file covered by a [`CertifiedFile`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertifiedImport {
    pub path: String,
    pub source_sha256: String,
}

/// Per-function verification and contract-strength evidence inside a [`CertifiedFile`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertifiedFunction {
    pub name: String,
    pub status: String,
    pub has_contracts: bool,
    pub obligations_checked: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub falsification_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mutants_killed: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mutants_tested: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mutants_equivalent: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mutants_total_generated: Option<usize>,
}

/// Per-file source digest and function evidence inside a [`ProofCertificate`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertifiedFile {
    pub path: String,
    pub source_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ast_module_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub imported_files: Vec<CertifiedImport>,
    pub functions: Vec<CertifiedFunction>,
}

/// Offline-auditable, content-addressed proof certificate covering one or more Axiom source files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofCertificate {
    pub schema_version: String,
    pub axiom_version: String,
    pub verification_profile: String,
    pub verification_profile_hash: String,
    pub solver: CertSolverInfo,
    pub strict: bool,
    pub contract_strength_checked: bool,
    pub files: Vec<CertifiedFile>,
    pub certificate_sha256: String,
}

impl ProofCertificate {
    /// Computes the deterministic SHA-256 hex digest over canonical JSON serialization
    /// with `certificate_sha256` cleared to `""`.
    pub fn compute_sha256(&self) -> String {
        let mut canonical = self.clone();
        canonical.certificate_sha256.clear();
        let bytes = serde_json::to_vec(&canonical)
            .expect("ProofCertificate canonical JSON serialization cannot fail");
        sha256_hex(&bytes)
    }

    /// Stamps `schema_version` and computes `certificate_sha256`.
    pub fn seal(mut self) -> Self {
        self.schema_version = CERTIFICATE_SCHEMA_VERSION.to_owned();
        self.certificate_sha256 = self.compute_sha256();
        self
    }
}

/// Computes the lowercase 64-character SHA-256 hex digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    format!("{digest:x}")
}

/// Parses Axiom source text and returns its canonical `#mod_<sha256>` AST module hash, if parseable.
pub fn source_ast_module_hash(source: &str) -> Option<String> {
    axiom_parser::parse_module(source)
        .ok()
        .map(|module| compute_module_hash(&module).as_str().to_owned())
}

/// Loads an Axiom entry file together with its transitive `import`s and returns
/// the canonical `#mod_<sha256>` hash of the merged AST module, if loadable.
pub fn source_ast_module_hash_for_path(path: &Path) -> Option<String> {
    axiom_parser::load_module_with_imports(path)
        .ok()
        .map(|(m, _)| compute_module_hash(&m).as_str().to_owned())
}

fn resolve_cert_path(raw: &str, base_dir: Option<&Path>) -> PathBuf {
    let raw_path = Path::new(raw);
    if raw_path.is_relative() {
        match base_dir {
            Some(dir) => dir.join(raw_path),
            None => raw_path.to_path_buf(),
        }
    } else {
        raw_path.to_path_buf()
    }
}

fn is_valid_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Options governing offline auditing of a [`ProofCertificate`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CertAuditOptions {
    pub base_dir: Option<PathBuf>,
    pub require_strong: bool,
    pub pinned_solver_sha256: Option<String>,
}

/// Boolean audit facts fed into the certificate audit gate policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertAuditFacts {
    pub integrity_ok: bool,
    pub profile_matches: bool,
    pub solver_hash_ok: bool,
    pub files_match: bool,
    pub all_proved: bool,
    pub all_strong: bool,
}

/// Outcome of auditing a [`ProofCertificate`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertAuditReport {
    pub passed: bool,
    pub facts: CertAuditFacts,
    pub failures: Vec<String>,
}

/// Audits a [`ProofCertificate`] offline and evaluates the final gate decision with `policy`.
///
/// Policy argument order matches `gate_policy.ax::cert_audit_allows`:
/// `(integrity_ok, profile_matches, solver_hash_ok, files_match, all_proved, require_strong, all_strong)`.
pub fn audit_certificate_with_policy(
    cert: &ProofCertificate,
    opts: &CertAuditOptions,
    policy: impl Fn(bool, bool, bool, bool, bool, bool, bool) -> bool,
) -> CertAuditReport {
    let mut failures = Vec::new();

    // 1. Self-integrity (schema version + canonical SHA-256)
    let schema_ok = cert.schema_version == CERTIFICATE_SCHEMA_VERSION;
    if !schema_ok {
        failures.push(format!(
            "unsupported certificate schema version `{}` (expected `{CERTIFICATE_SCHEMA_VERSION}`)",
            cert.schema_version
        ));
    }
    let expected_digest = cert.compute_sha256();
    let digest_ok = cert.certificate_sha256.len() == 64
        && cert
            .certificate_sha256
            .eq_ignore_ascii_case(&expected_digest);
    if !digest_ok {
        failures.push(format!(
            "certificate_sha256 mismatch (recorded `{}`, computed `{expected_digest}`)",
            cert.certificate_sha256
        ));
    }
    let integrity_ok = schema_ok && digest_ok;

    // 2. Verification profile match
    let expected_profile_hash = current_verification_profile_hash();
    let profile_name_ok = cert.verification_profile == CURRENT_VERIFICATION_PROFILE;
    let profile_hash_ok = cert.verification_profile_hash == expected_profile_hash.as_str();
    if !profile_name_ok {
        failures.push(format!(
            "verification_profile mismatch (recorded `{}`, current `{CURRENT_VERIFICATION_PROFILE}`)",
            cert.verification_profile
        ));
    }
    if !profile_hash_ok {
        failures.push(format!(
            "verification_profile_hash mismatch (recorded `{}`, current `{expected_profile_hash}`)",
            cert.verification_profile_hash
        ));
    }
    let profile_matches = profile_name_ok && profile_hash_ok;

    // 3. Solver provenance & optional pin match
    let solver_version_trimmed = cert.solver.version.trim();
    let solver_version_ok = !solver_version_trimmed.is_empty()
        && !solver_version_trimmed.eq_ignore_ascii_case("unknown");
    if !solver_version_ok {
        failures.push(format!(
            "solver version must be non-empty and known, got `{}`",
            cert.solver.version
        ));
    }
    let solver_sha_present_and_valid = match &cert.solver.sha256 {
        Some(sha) if is_valid_sha256_hex(sha) => true,
        Some(invalid) => {
            failures.push(format!(
                "solver sha256 must be 64 hex characters, got `{invalid}`"
            ));
            false
        }
        None => {
            failures.push("solver sha256 is missing".to_owned());
            false
        }
    };
    let pin_ok = match (&opts.pinned_solver_sha256, &cert.solver.sha256) {
        (None, _) => true,
        (Some(pin), _) if !is_valid_sha256_hex(pin) => {
            failures.push(format!(
                "pinned_solver_sha256 must be 64 hex characters, got `{pin}`"
            ));
            false
        }
        (Some(pin), Some(sha)) if sha.eq_ignore_ascii_case(pin) => true,
        (Some(pin), Some(sha)) => {
            failures.push(format!(
                "solver sha256 `{sha}` does not match pinned_solver_sha256 `{pin}`"
            ));
            false
        }
        (Some(pin), None) => {
            failures.push(format!(
                "solver sha256 missing; cannot satisfy pinned_solver_sha256 `{pin}`"
            ));
            false
        }
    };
    let solver_hash_ok = solver_version_ok && solver_sha_present_and_valid && pin_ok;

    // 4. Files on disk match recorded digests (and optional AST module hashes)
    let mut files_match = !cert.files.is_empty();
    if cert.files.is_empty() {
        failures.push("certificate contains no certified files (fail-closed)".to_owned());
    }
    for file in &cert.files {
        let resolved = resolve_cert_path(&file.path, opts.base_dir.as_deref());

        let bytes = match fs::read(&resolved) {
            Ok(bytes) => bytes,
            Err(err) => {
                files_match = false;
                failures.push(format!(
                    "failed to read certified file `{}` (resolved `{}`): {err}",
                    file.path,
                    resolved.display()
                ));
                continue;
            }
        };

        let actual_sha = sha256_hex(&bytes);
        if !actual_sha.eq_ignore_ascii_case(&file.source_sha256) {
            files_match = false;
            failures.push(format!(
                "source_sha256 mismatch for `{}` (recorded `{}`, actual `{actual_sha}`)",
                file.path, file.source_sha256
            ));
        }

        let mut recorded_import_canonicals = HashSet::new();
        for imp in &file.imported_files {
            let imp_resolved = resolve_cert_path(&imp.path, opts.base_dir.as_deref());
            let imp_bytes = match fs::read(&imp_resolved) {
                Ok(bytes) => bytes,
                Err(err) => {
                    files_match = false;
                    failures.push(format!(
                        "failed to read imported file `{}` of `{}` (resolved `{}`): {err}",
                        imp.path,
                        file.path,
                        imp_resolved.display()
                    ));
                    continue;
                }
            };

            let actual_imp_sha = sha256_hex(&imp_bytes);
            if !actual_imp_sha.eq_ignore_ascii_case(&imp.source_sha256) {
                files_match = false;
                failures.push(format!(
                    "imported file source_sha256 mismatch for `{}` of `{}` (recorded `{}`, actual `{actual_imp_sha}`)",
                    imp.path, file.path, imp.source_sha256
                ));
            }

            match fs::canonicalize(&imp_resolved) {
                Ok(canon) => {
                    recorded_import_canonicals.insert(canon);
                }
                Err(err) => {
                    files_match = false;
                    failures.push(format!(
                        "failed to canonicalize imported file `{}` of `{}` (resolved `{}`): {err}",
                        imp.path,
                        file.path,
                        imp_resolved.display()
                    ));
                }
            }
        }

        if file.ast_module_hash.is_none() {
            files_match = false;
            failures.push(format!(
                "ast_module_hash is missing for `{}` (fail-closed)",
                file.path
            ));
        }

        match axiom_parser::load_module_with_imports(&resolved) {
            Err(err) => {
                files_match = false;
                failures.push(format!("failed to load imports for `{}`: {err}", file.path));
            }
            Ok((merged_module, loaded_paths)) => {
                match fs::canonicalize(&resolved) {
                    Ok(canonical_entry) => {
                        for dep in loaded_paths {
                            if dep != canonical_entry && !recorded_import_canonicals.contains(&dep)
                            {
                                files_match = false;
                                failures.push(format!(
                                    "imported dependency `{}` of `{}` is not recorded in certificate imported_files",
                                    dep.display(),
                                    file.path
                                ));
                            }
                        }
                    }
                    Err(err) => {
                        files_match = false;
                        failures.push(format!(
                            "failed to canonicalize certified file `{}` (resolved `{}`): {err}",
                            file.path,
                            resolved.display()
                        ));
                    }
                }

                if file.functions.is_empty() && !merged_module.functions.is_empty() {
                    files_match = false;
                    failures.push(format!(
                        "certificate functions list is empty for `{}` (expected {} function(s))",
                        file.path,
                        merged_module.functions.len()
                    ));
                }

                for func in &merged_module.functions {
                    let has_return_invariant = !merged_module
                        .expand_record_invariants_for_var("result", &func.return_type)
                        .is_empty();
                    let is_uncontracted_ghost =
                        func.is_ghost && func.ensures.is_empty() && !has_return_invariant;
                    let expected_has_contracts =
                        !is_uncontracted_ghost && (func.has_contracts() || has_return_invariant);

                    let matches: Vec<&CertifiedFunction> = file
                        .functions
                        .iter()
                        .filter(|cf| cf.name == func.name)
                        .collect();
                    if matches.is_empty() {
                        files_match = false;
                        failures.push(format!(
                            "function `{}` in `{}` is missing from certificate functions",
                            func.name, file.path
                        ));
                    } else if matches.len() > 1 {
                        files_match = false;
                        failures.push(format!(
                            "function `{}` in `{}` appears multiple times ({}) in certificate functions",
                            func.name,
                            file.path,
                            matches.len()
                        ));
                    } else if matches[0].has_contracts != expected_has_contracts {
                        files_match = false;
                        failures.push(format!(
                            "has_contracts mismatch for function `{}` in `{}` (recorded {}, expected {expected_has_contracts})",
                            func.name, file.path, matches[0].has_contracts
                        ));
                    }
                }

                if let Some(expected_ast_hash) = &file.ast_module_hash {
                    let actual_ast_hash = compute_module_hash(&merged_module);
                    if actual_ast_hash.as_str() != expected_ast_hash {
                        files_match = false;
                        failures.push(format!(
                            "ast_module_hash mismatch for `{}` (recorded `{expected_ast_hash}`, actual `{actual_ast_hash}`)",
                            file.path
                        ));
                    }
                }
            }
        }
    }

    // 5. All functions meet proof requirements
    let mut all_proved = !cert.files.is_empty();
    for file in &cert.files {
        for func in &file.functions {
            if func.has_contracts {
                if func.status != "Proved" {
                    all_proved = false;
                    failures.push(format!(
                        "contracted function `{}` in `{}` has status `{}` (expected `Proved`)",
                        func.name, file.path, func.status
                    ));
                }
            } else {
                let ok = match func.status.as_str() {
                    "Proved" | "Tested" | "Skipped" => true,
                    "Sampled" => !cert.strict,
                    _ => false,
                };
                if !ok {
                    all_proved = false;
                    failures.push(format!(
                        "uncontracted function `{}` in `{}` has disallowed status `{}` (strict={})",
                        func.name, file.path, func.status, cert.strict
                    ));
                }
            }
        }
    }

    // 6. All contracted functions are mutation-strong
    let mut all_strong = cert.contract_strength_checked && !cert.files.is_empty();
    if !cert.contract_strength_checked {
        all_strong = false;
        if opts.require_strong {
            failures.push(
                "contract strength was not checked (contract_strength_checked == false)".to_owned(),
            );
        }
    }
    for file in &cert.files {
        for func in &file.functions {
            if !func.has_contracts {
                continue;
            }
            let status_ok = func.falsification_status.as_deref() == Some("Strong");
            let tested = func.mutants_tested.unwrap_or(0);
            let equivalent = func.mutants_equivalent.unwrap_or(0);
            let killed_ok = tested > 0 && func.mutants_killed == func.mutants_tested;
            let not_truncated = match func.mutants_total_generated {
                Some(total) => tested.saturating_add(equivalent) >= total,
                None => false,
            };
            if !status_ok || !killed_ok || !not_truncated {
                all_strong = false;
                if opts.require_strong {
                    if !not_truncated {
                        match func.mutants_total_generated {
                            Some(total) => failures.push(format!(
                                "contracted function `{}` in `{}` has truncated mutation coverage (tested={tested}, equivalent={equivalent}, total_generated={:?})",
                                func.name,
                                file.path,
                                Some(total)
                            )),
                            None => failures.push(format!(
                                "contracted function `{}` in `{}` is missing mutants_total_generated (fail-closed for --require-strong)",
                                func.name,
                                file.path
                            )),
                        }
                    }
                    if !status_ok || !killed_ok {
                        failures.push(format!(
                            "contracted function `{}` in `{}` is not mutation-strong (falsification_status={:?}, killed={:?}, tested={:?})",
                            func.name,
                            file.path,
                            func.falsification_status,
                            func.mutants_killed,
                            func.mutants_tested
                        ));
                    }
                }
            }
        }
    }

    let facts = CertAuditFacts {
        integrity_ok,
        profile_matches,
        solver_hash_ok,
        files_match,
        all_proved,
        all_strong,
    };

    let passed = policy(
        facts.integrity_ok,
        facts.profile_matches,
        facts.solver_hash_ok,
        facts.files_match,
        facts.all_proved,
        opts.require_strong,
        facts.all_strong,
    );

    CertAuditReport {
        passed,
        facts,
        failures,
    }
}

/// Audits a [`ProofCertificate`] offline using the default fail-closed conjunction policy.
pub fn audit_certificate(cert: &ProofCertificate, opts: &CertAuditOptions) -> CertAuditReport {
    audit_certificate_with_policy(
        cert,
        opts,
        |integrity_ok,
         profile_matches,
         solver_hash_ok,
         files_match,
         all_proved,
         require_strong,
         all_strong| {
            integrity_ok
                && profile_matches
                && solver_hash_ok
                && files_match
                && all_proved
                && (!require_strong || all_strong)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    const VALID_SOLVER_SHA: &str =
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "axiom_cert_test_{label}_{}_{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn make_valid_cert(dir: &Path, filename: &str, source: &str) -> ProofCertificate {
        let file_path = dir.join(filename);
        fs::write(&file_path, source.as_bytes()).expect("write source file");
        let source_sha256 = sha256_hex(source.as_bytes());
        let ast_module_hash = source_ast_module_hash(source);

        ProofCertificate {
            schema_version: String::new(),
            axiom_version: "0.1.0".to_owned(),
            verification_profile: CURRENT_VERIFICATION_PROFILE.to_owned(),
            verification_profile_hash: current_verification_profile_hash().as_str().to_owned(),
            solver: CertSolverInfo {
                name: "z3".to_owned(),
                version: "4.13.0".to_owned(),
                sha256: Some(VALID_SOLVER_SHA.to_owned()),
            },
            strict: true,
            contract_strength_checked: true,
            files: vec![CertifiedFile {
                path: filename.to_owned(),
                source_sha256,
                ast_module_hash,
                imported_files: Vec::new(),
                functions: vec![CertifiedFunction {
                    name: "inc".to_owned(),
                    status: "Proved".to_owned(),
                    has_contracts: true,
                    obligations_checked: 2,
                    falsification_status: Some("Strong".to_owned()),
                    mutants_killed: Some(3),
                    mutants_tested: Some(3),
                    mutants_equivalent: Some(0),
                    mutants_total_generated: Some(3),
                }],
            }],
            certificate_sha256: String::new(),
        }
        .seal()
    }

    const SAMPLE_SOURCE: &str = r#"
fn inc(x: Int) -> Int
    requires { x >= 0 }
    ensures { result == x + 1 }
{
    x + 1
}
"#;

    #[test]
    fn valid_certificate_passes_audit_and_strength_check() {
        let dir = unique_temp_dir("valid");
        let cert = make_valid_cert(&dir, "inc.ax", SAMPLE_SOURCE);
        assert_eq!(cert.schema_version, CERTIFICATE_SCHEMA_VERSION);
        assert_eq!(cert.certificate_sha256.len(), 64);
        assert!(cert.files[0].ast_module_hash.is_some());

        let report = audit_certificate(
            &cert,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: true,
                pinned_solver_sha256: Some(VALID_SOLVER_SHA.to_ascii_uppercase()),
            },
        );
        assert!(report.passed, "expected pass, got: {report:?}");
        assert!(report.failures.is_empty());
        assert_eq!(
            report.facts,
            CertAuditFacts {
                integrity_ok: true,
                profile_matches: true,
                solver_hash_ok: true,
                files_match: true,
                all_proved: true,
                all_strong: true,
            }
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tampered_certificate_sha256_fails_integrity() {
        let dir = unique_temp_dir("tampered_sha");
        let mut cert = make_valid_cert(&dir, "inc.ax", SAMPLE_SOURCE);
        cert.certificate_sha256 = "f".repeat(64);

        let report = audit_certificate(
            &cert,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: false,
                pinned_solver_sha256: None,
            },
        );
        assert!(!report.passed);
        assert!(!report.facts.integrity_ok);
        assert!(report.facts.profile_matches);
        assert!(report.facts.solver_hash_ok);
        assert!(report.facts.files_match);
        assert!(report.facts.all_proved);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tampered_payload_without_resealing_fails_integrity() {
        let dir = unique_temp_dir("tampered_payload");
        let mut cert = make_valid_cert(&dir, "inc.ax", SAMPLE_SOURCE);
        cert.axiom_version = "9.9.9".to_owned();

        let report = audit_certificate(
            &cert,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: false,
                pinned_solver_sha256: None,
            },
        );
        assert!(!report.passed);
        assert!(!report.facts.integrity_ok);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_verification_profile_hash_fails() {
        let dir = unique_temp_dir("stale_profile");
        let mut cert = make_valid_cert(&dir, "inc.ax", SAMPLE_SOURCE);
        cert.verification_profile_hash = format!("#vprof_{}", "a".repeat(64));
        cert = cert.seal();

        let report = audit_certificate(
            &cert,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: false,
                pinned_solver_sha256: None,
            },
        );
        assert!(!report.passed);
        assert!(report.facts.integrity_ok);
        assert!(!report.facts.profile_matches);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tampered_source_file_on_disk_fails_files_match() {
        let dir = unique_temp_dir("tampered_file");
        let cert = make_valid_cert(&dir, "inc.ax", SAMPLE_SOURCE);
        fs::write(
            dir.join("inc.ax"),
            SAMPLE_SOURCE.replace("x + 1", "x + 2").as_bytes(),
        )
        .expect("tamper source");

        let report = audit_certificate(
            &cert,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: false,
                pinned_solver_sha256: None,
            },
        );
        assert!(!report.passed);
        assert!(!report.facts.files_match);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn mismatched_ast_module_hash_fails_files_match() {
        let dir = unique_temp_dir("bad_ast_hash");
        let mut cert = make_valid_cert(&dir, "inc.ax", SAMPLE_SOURCE);
        cert.files[0].ast_module_hash = Some(format!("#mod_{}", "b".repeat(64)));
        cert = cert.seal();

        let report = audit_certificate(
            &cert,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: false,
                pinned_solver_sha256: None,
            },
        );
        assert!(!report.passed);
        assert!(!report.facts.files_match);
        assert!(report
            .failures
            .iter()
            .any(|msg| msg.contains("ast_module_hash mismatch")));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pinned_solver_hash_mismatch_and_invalid_pin_fail() {
        let dir = unique_temp_dir("solver_pin");
        let cert = make_valid_cert(&dir, "inc.ax", SAMPLE_SOURCE);

        let mismatch = audit_certificate(
            &cert,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: false,
                pinned_solver_sha256: Some("f".repeat(64)),
            },
        );
        assert!(!mismatch.passed);
        assert!(!mismatch.facts.solver_hash_ok);

        let invalid_pin = audit_certificate(
            &cert,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: false,
                pinned_solver_sha256: Some("not-a-sha".to_owned()),
            },
        );
        assert!(!invalid_pin.passed);
        assert!(!invalid_pin.facts.solver_hash_ok);

        let mut unknown_ver = cert.clone();
        unknown_ver.solver.version = "unknown".to_owned();
        unknown_ver = unknown_ver.seal();
        let ver_fail = audit_certificate(
            &unknown_ver,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: false,
                pinned_solver_sha256: None,
            },
        );
        assert!(!ver_fail.passed);
        assert!(!ver_fail.facts.solver_hash_ok);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn require_strong_rejects_weak_untested_and_zero_mutants() {
        let dir = unique_temp_dir("strength");

        // Unchecked contract strength: passes when require_strong=false, fails when true
        let mut unchecked = make_valid_cert(&dir, "inc.ax", SAMPLE_SOURCE);
        unchecked.contract_strength_checked = false;
        unchecked.files[0].functions[0].falsification_status = None;
        unchecked.files[0].functions[0].mutants_killed = None;
        unchecked.files[0].functions[0].mutants_tested = None;
        unchecked = unchecked.seal();

        let lenient = audit_certificate(
            &unchecked,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: false,
                pinned_solver_sha256: None,
            },
        );
        assert!(lenient.passed);
        assert!(!lenient.facts.all_strong);
        assert!(lenient.failures.is_empty());

        let strict_strength = audit_certificate(
            &unchecked,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: true,
                pinned_solver_sha256: None,
            },
        );
        assert!(!strict_strength.passed);
        assert!(!strict_strength.facts.all_strong);
        assert!(!strict_strength.failures.is_empty());

        // WeakContract status
        let mut weak = make_valid_cert(&dir, "inc.ax", SAMPLE_SOURCE);
        weak.files[0].functions[0].falsification_status = Some("WeakContract".to_owned());
        weak.files[0].functions[0].mutants_killed = Some(1);
        weak.files[0].functions[0].mutants_tested = Some(3);
        weak = weak.seal();
        let weak_report = audit_certificate(
            &weak,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: true,
                pinned_solver_sha256: None,
            },
        );
        assert!(!weak_report.passed);
        assert!(!weak_report.facts.all_strong);

        // Zero mutants tested
        let mut zero = make_valid_cert(&dir, "inc.ax", SAMPLE_SOURCE);
        zero.files[0].functions[0].mutants_killed = Some(0);
        zero.files[0].functions[0].mutants_tested = Some(0);
        zero = zero.seal();
        let zero_report = audit_certificate(
            &zero,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: true,
                pinned_solver_sha256: None,
            },
        );
        assert!(!zero_report.passed);
        assert!(!zero_report.facts.all_strong);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_files_certificate_fails_closed() {
        let cert = ProofCertificate {
            schema_version: String::new(),
            axiom_version: "0.1.0".to_owned(),
            verification_profile: CURRENT_VERIFICATION_PROFILE.to_owned(),
            verification_profile_hash: current_verification_profile_hash().as_str().to_owned(),
            solver: CertSolverInfo {
                name: "z3".to_owned(),
                version: "4.13.0".to_owned(),
                sha256: Some(VALID_SOLVER_SHA.to_owned()),
            },
            strict: true,
            contract_strength_checked: true,
            files: Vec::new(),
            certificate_sha256: String::new(),
        }
        .seal();

        let report = audit_certificate(&cert, &CertAuditOptions::default());
        assert!(!report.passed);
        assert!(!report.facts.files_match);
        assert!(!report.facts.all_proved);
        assert!(!report.facts.all_strong);
    }

    #[test]
    fn strict_certificate_disallows_sampled_and_contracted_non_proved() {
        let dir = unique_temp_dir("proof_statuses");

        let mut sampled_strict = make_valid_cert(&dir, "inc.ax", SAMPLE_SOURCE);
        sampled_strict.strict = true;
        sampled_strict.files[0].functions.push(CertifiedFunction {
            name: "helper".to_owned(),
            status: "Sampled".to_owned(),
            has_contracts: false,
            obligations_checked: 0,
            falsification_status: None,
            mutants_killed: None,
            mutants_tested: None,
            mutants_equivalent: None,
            mutants_total_generated: None,
        });
        sampled_strict = sampled_strict.seal();
        let report = audit_certificate(
            &sampled_strict,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: false,
                pinned_solver_sha256: None,
            },
        );
        assert!(!report.passed);
        assert!(!report.facts.all_proved);

        let mut sampled_non_strict = sampled_strict.clone();
        sampled_non_strict.strict = false;
        sampled_non_strict = sampled_non_strict.seal();
        let ok_report = audit_certificate(
            &sampled_non_strict,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: false,
                pinned_solver_sha256: None,
            },
        );
        assert!(ok_report.passed);
        assert!(ok_report.facts.all_proved);

        let mut skipped_contracted = make_valid_cert(&dir, "inc.ax", SAMPLE_SOURCE);
        skipped_contracted.files[0].functions[0].status = "Skipped".to_owned();
        skipped_contracted = skipped_contracted.seal();
        let skipped_report = audit_certificate(
            &skipped_contracted,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: false,
                pinned_solver_sha256: None,
            },
        );
        assert!(!skipped_report.passed);
        assert!(!skipped_report.facts.all_proved);

        let _ = fs::remove_dir_all(&dir);
    }

    const HELPER_SOURCE: &str = r#"
fn add_one(x: Int) -> Int
    requires { x >= 0 }
    ensures { result == x + 1 }
{
    x + 1
}
"#;

    const MAIN_WITH_IMPORT_SOURCE: &str = r#"
import "helper.ax";

fn inc_twice(x: Int) -> Int
    requires { x >= 0 }
    ensures { result == x + 2 }
{
    add_one(add_one(x))
}
"#;

    fn make_multifile_cert(dir: &Path) -> ProofCertificate {
        let helper_path = dir.join("helper.ax");
        let main_path = dir.join("main.ax");
        fs::write(&helper_path, HELPER_SOURCE.as_bytes()).expect("write helper.ax");
        fs::write(&main_path, MAIN_WITH_IMPORT_SOURCE.as_bytes()).expect("write main.ax");

        let ast_module_hash = source_ast_module_hash_for_path(&main_path);
        assert!(ast_module_hash.is_some());

        ProofCertificate {
            schema_version: String::new(),
            axiom_version: "1.2.0".to_owned(),
            verification_profile: CURRENT_VERIFICATION_PROFILE.to_owned(),
            verification_profile_hash: current_verification_profile_hash().as_str().to_owned(),
            solver: CertSolverInfo {
                name: "z3".to_owned(),
                version: "4.13.0".to_owned(),
                sha256: Some(VALID_SOLVER_SHA.to_owned()),
            },
            strict: true,
            contract_strength_checked: true,
            files: vec![CertifiedFile {
                path: "main.ax".to_owned(),
                source_sha256: sha256_hex(MAIN_WITH_IMPORT_SOURCE.as_bytes()),
                ast_module_hash,
                imported_files: vec![CertifiedImport {
                    path: "helper.ax".to_owned(),
                    source_sha256: sha256_hex(HELPER_SOURCE.as_bytes()),
                }],
                functions: vec![
                    CertifiedFunction {
                        name: "add_one".to_owned(),
                        status: "Proved".to_owned(),
                        has_contracts: true,
                        obligations_checked: 2,
                        falsification_status: Some("Strong".to_owned()),
                        mutants_killed: Some(3),
                        mutants_tested: Some(3),
                        mutants_equivalent: Some(0),
                        mutants_total_generated: Some(3),
                    },
                    CertifiedFunction {
                        name: "inc_twice".to_owned(),
                        status: "Proved".to_owned(),
                        has_contracts: true,
                        obligations_checked: 2,
                        falsification_status: Some("Strong".to_owned()),
                        mutants_killed: Some(3),
                        mutants_tested: Some(3),
                        mutants_equivalent: Some(0),
                        mutants_total_generated: Some(3),
                    },
                ],
            }],
            certificate_sha256: String::new(),
        }
        .seal()
    }

    #[test]
    fn multifile_certificate_passes_when_untouched() {
        let dir = unique_temp_dir("multifile_ok");
        let cert = make_multifile_cert(&dir);
        let report = audit_certificate(
            &cert,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: true,
                pinned_solver_sha256: None,
            },
        );
        assert!(report.passed, "expected pass, got: {report:?}");
        assert!(report.failures.is_empty());
        assert!(report.facts.files_match);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn multifile_certificate_fails_when_imported_file_modified() {
        let dir = unique_temp_dir("multifile_tampered_imp");
        let cert = make_multifile_cert(&dir);
        fs::write(
            dir.join("helper.ax"),
            HELPER_SOURCE.replace("x + 1", "x + 2").as_bytes(),
        )
        .expect("tamper helper.ax");

        let report = audit_certificate(
            &cert,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: true,
                pinned_solver_sha256: None,
            },
        );
        assert!(!report.passed);
        assert!(!report.facts.files_match);
        assert!(report
            .failures
            .iter()
            .any(|msg| msg.contains("imported file source_sha256 mismatch")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn multifile_certificate_fails_when_imported_file_omitted() {
        let dir = unique_temp_dir("multifile_omitted_imp");
        let mut cert = make_multifile_cert(&dir);
        cert.files[0].imported_files.clear();
        cert = cert.seal();

        let report = audit_certificate(
            &cert,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: true,
                pinned_solver_sha256: None,
            },
        );
        assert!(!report.passed);
        assert!(!report.facts.files_match);
        assert!(report
            .failures
            .iter()
            .any(|msg| msg.contains("is not recorded in certificate imported_files")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn multifile_certificate_fails_when_ast_module_hash_is_wrong_merged_module() {
        let dir = unique_temp_dir("multifile_wrong_ast");
        let mut cert = make_multifile_cert(&dir);
        // Hash of only the unmerged entry module does not match the merged module hash.
        cert.files[0].ast_module_hash = source_ast_module_hash(MAIN_WITH_IMPORT_SOURCE);
        cert = cert.seal();

        let report = audit_certificate(
            &cert,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: true,
                pinned_solver_sha256: None,
            },
        );
        assert!(!report.passed);
        assert!(!report.facts.files_match);
        assert!(report
            .failures
            .iter()
            .any(|msg| msg.contains("ast_module_hash mismatch")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn require_strong_rejects_truncated_and_accepts_full_with_equivalents() {
        let dir = unique_temp_dir("mutation_truncation");

        // Truncated without equivalents: 1 tested < 5 generated
        let mut truncated = make_valid_cert(&dir, "inc.ax", SAMPLE_SOURCE);
        truncated.files[0].functions[0].mutants_tested = Some(1);
        truncated.files[0].functions[0].mutants_killed = Some(1);
        truncated.files[0].functions[0].mutants_equivalent = None;
        truncated.files[0].functions[0].mutants_total_generated = Some(5);
        truncated = truncated.seal();

        let trunc_report = audit_certificate(
            &truncated,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: true,
                pinned_solver_sha256: None,
            },
        );
        assert!(!trunc_report.passed);
        assert!(!trunc_report.facts.all_strong);
        assert!(trunc_report
            .failures
            .iter()
            .any(|msg| msg.contains("truncated mutation coverage")));

        // Truncated even with equivalents: 1 tested + 2 equivalent < 5 generated
        let mut trunc_eq = make_valid_cert(&dir, "inc.ax", SAMPLE_SOURCE);
        trunc_eq.files[0].functions[0].mutants_tested = Some(1);
        trunc_eq.files[0].functions[0].mutants_killed = Some(1);
        trunc_eq.files[0].functions[0].mutants_equivalent = Some(2);
        trunc_eq.files[0].functions[0].mutants_total_generated = Some(5);
        trunc_eq = trunc_eq.seal();

        let trunc_eq_report = audit_certificate(
            &trunc_eq,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: true,
                pinned_solver_sha256: None,
            },
        );
        assert!(!trunc_eq_report.passed);
        assert!(!trunc_eq_report.facts.all_strong);
        assert!(trunc_eq_report
            .failures
            .iter()
            .any(|msg| msg.contains("truncated mutation coverage")));

        // Non-truncated with equivalents: 2 tested + 1 equivalent == 3 generated
        let mut full_eq = make_valid_cert(&dir, "inc.ax", SAMPLE_SOURCE);
        full_eq.files[0].functions[0].mutants_tested = Some(2);
        full_eq.files[0].functions[0].mutants_killed = Some(2);
        full_eq.files[0].functions[0].mutants_equivalent = Some(1);
        full_eq.files[0].functions[0].mutants_total_generated = Some(3);
        full_eq = full_eq.seal();

        let full_eq_report = audit_certificate(
            &full_eq,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: true,
                pinned_solver_sha256: None,
            },
        );
        assert!(
            full_eq_report.passed,
            "expected pass with equivalents covering total, got: {full_eq_report:?}"
        );
        assert!(full_eq_report.facts.all_strong);
        assert!(full_eq_report.failures.is_empty());

        // Zero total generated with zero tested must still fail require_strong
        let mut zero_total = make_valid_cert(&dir, "inc.ax", SAMPLE_SOURCE);
        zero_total.files[0].functions[0].mutants_tested = Some(0);
        zero_total.files[0].functions[0].mutants_killed = Some(0);
        zero_total.files[0].functions[0].mutants_equivalent = Some(0);
        zero_total.files[0].functions[0].mutants_total_generated = Some(0);
        zero_total = zero_total.seal();

        let zero_total_report = audit_certificate(
            &zero_total,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: true,
                pinned_solver_sha256: None,
            },
        );
        assert!(!zero_total_report.passed);
        assert!(!zero_total_report.facts.all_strong);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_functions_list_fails_files_match() {
        let dir = unique_temp_dir("empty_funcs");
        let mut cert = make_valid_cert(&dir, "inc.ax", SAMPLE_SOURCE);
        cert.files[0].functions.clear();
        cert = cert.seal();

        let report = audit_certificate(
            &cert,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: false,
                pinned_solver_sha256: None,
            },
        );
        assert!(!report.passed);
        assert!(!report.facts.files_match);
        assert!(report
            .failures
            .iter()
            .any(|msg| msg.contains("functions list is empty")));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn omitted_contracted_function_fails_files_match() {
        let dir = unique_temp_dir("omitted_contracted_func");
        let mut cert = make_multifile_cert(&dir);
        cert.files[0].functions.retain(|f| f.name != "add_one");
        cert = cert.seal();

        let report = audit_certificate(
            &cert,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: false,
                pinned_solver_sha256: None,
            },
        );
        assert!(!report.passed);
        assert!(!report.facts.files_match);
        assert!(report
            .failures
            .iter()
            .any(|msg| msg.contains("function `add_one`") && msg.contains("missing")));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn downgraded_has_contracts_false_fails_files_match() {
        let dir = unique_temp_dir("downgraded_has_contracts");
        let mut cert = make_valid_cert(&dir, "inc.ax", SAMPLE_SOURCE);
        cert.files[0].functions[0].has_contracts = false;
        cert = cert.seal();

        let report = audit_certificate(
            &cert,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: false,
                pinned_solver_sha256: None,
            },
        );
        assert!(!report.passed);
        assert!(!report.facts.files_match);
        assert!(report
            .failures
            .iter()
            .any(|msg| msg.contains("has_contracts mismatch") && msg.contains("inc")));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_ast_module_hash_fails_files_match() {
        let dir = unique_temp_dir("missing_ast_hash");
        let mut cert = make_valid_cert(&dir, "inc.ax", SAMPLE_SOURCE);
        cert.files[0].ast_module_hash = None;
        cert = cert.seal();

        let report = audit_certificate(
            &cert,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: false,
                pinned_solver_sha256: None,
            },
        );
        assert!(!report.passed);
        assert!(!report.facts.files_match);
        assert!(report
            .failures
            .iter()
            .any(|msg| msg.contains("ast_module_hash is missing")));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_mutants_total_generated_fails_require_strong() {
        let dir = unique_temp_dir("missing_total_generated");
        let mut cert = make_valid_cert(&dir, "inc.ax", SAMPLE_SOURCE);
        cert.files[0].functions[0].mutants_total_generated = None;
        cert = cert.seal();

        let strict_report = audit_certificate(
            &cert,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: true,
                pinned_solver_sha256: None,
            },
        );
        assert!(!strict_report.passed);
        assert!(!strict_report.facts.all_strong);
        assert!(strict_report
            .failures
            .iter()
            .any(|msg| msg.contains("missing mutants_total_generated")));

        let lenient_report = audit_certificate(
            &cert,
            &CertAuditOptions {
                base_dir: Some(dir.clone()),
                require_strong: false,
                pinned_solver_sha256: None,
            },
        );
        assert!(lenient_report.passed);
        assert!(!lenient_report.facts.all_strong);

        let _ = fs::remove_dir_all(&dir);
    }
}
