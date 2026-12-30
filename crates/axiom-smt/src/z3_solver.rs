//! Integration with external Z3 / SMT-LIB2 solvers.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::process_supervisor::{execute_process_until_deadline, TimeoutPolicy};
use crate::CounterExample;

/// Authoritative identity and cryptographic fingerprint of the verification solver backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolverIdentity {
    /// Solver backend descriptor (e.g. "Microsoft Z3 (SMT-LIB2)" or "internal_symbolic")
    pub backend: String,
    /// Absolute canonical path to the solver binary, if an external executable is used.
    pub path: Option<String>,
    /// Semantic version string returned by the solver.
    pub version: String,
    /// Cryptographic SHA-256 digest of the solver binary file.
    pub sha256: Option<String>,
    /// Whether the solver binary was located and is ready for execution.
    pub available: bool,
}

/// Result from invoking an external Z3 solver.
#[derive(Debug, Clone, PartialEq)]
pub enum Z3Result {
    /// Formula is unsatisfiable: the contract holds for all inputs!
    Unsat,
    /// Formula is satisfiable: a concrete counterexample violates the contract.
    Sat(CounterExample),
    /// Solver returned unknown or timed out.
    Unknown(String),
}

fn clean_canonicalize(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        let s = canon.to_string_lossy();
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            PathBuf::from(stripped)
        } else {
            canon
        }
    } else {
        path.to_path_buf()
    }
}

fn resolve_executable_in_path(name: &str) -> Option<PathBuf> {
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            #[cfg(windows)]
            {
                let cand1 = dir.join(format!("{name}.exe"));
                if cand1.is_file() {
                    return Some(cand1);
                }
                let cand2 = dir.join(name);
                if cand2.is_file() {
                    return Some(cand2);
                }
            }
            #[cfg(not(windows))]
            {
                let cand = dir.join(name);
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }
    None
}

/// 计算指定二进制文件的密码学 SHA-256 哈希
pub fn compute_file_sha256(path: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    if let Ok(bytes) = std::fs::read(path) {
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        Some(format!("{:x}", hasher.finalize()))
    } else {
        None
    }
}

fn find_real_z3_under(dir: &Path, max_depth: usize) -> Option<(u64, PathBuf)> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut best: Option<(u64, PathBuf)> = None;
    for entry in entries.flatten() {
        let entry_path = entry.path();
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.is_dir() {
            if max_depth > 0 {
                if let Some(candidate) = find_real_z3_under(&entry_path, max_depth - 1) {
                    if best
                        .as_ref()
                        .is_none_or(|(best_size, _)| candidate.0 > *best_size)
                    {
                        best = Some(candidate);
                    }
                }
            }
        } else if meta.is_file()
            && entry_path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("z3.exe"))
        {
            let size = meta.len();
            if best.as_ref().is_none_or(|(best_size, _)| size > *best_size) {
                best = Some((size, entry_path));
            }
        }
    }
    best
}

/// If `path` is a Chocolatey shim (`.../chocolatey/bin/z3.exe`), resolve it to the real
/// `z3.exe` binary under `.../chocolatey/lib/z3` so `SealedSolverBinary` seals and runs
/// the actual solver executable instead of a launcher shim.
fn unwrap_chocolatey_shim(path: &Path) -> PathBuf {
    let is_z3 = path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("z3.exe") || n.eq_ignore_ascii_case("z3"));
    if is_z3 {
        if let Some(bin_dir) = path.parent() {
            let is_bin = bin_dir
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("bin"));
            if is_bin {
                if let Some(choco_root) = bin_dir.parent() {
                    let is_choco = choco_root
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.eq_ignore_ascii_case("chocolatey"));
                    if is_choco {
                        let lib_z3 = choco_root.join("lib").join("z3");
                        if let Some((_, real_z3)) = find_real_z3_under(&lib_z3, 6) {
                            return clean_canonicalize(&real_z3);
                        }
                    }
                }
            }
        }
    }
    clean_canonicalize(path)
}

/// Locates the Z3 executable on the system.
/// Checks `AXIOM_Z3_PATH`, system `PATH` (with strict 2s timeout watchdog), and default user install paths.
/// Returns canonicalized absolute path to prevent provenance drift.
pub fn find_z3_executable() -> Option<PathBuf> {
    if let Ok(env_path) = std::env::var("AXIOM_Z3_PATH") {
        let p = PathBuf::from(env_path);
        if p.is_file() {
            return Some(clean_canonicalize(&p));
        }
    }

    // [Spec 4] Check system PATH with hard deadline watchdog (prevents permanent hang on frozen z3)
    if let Some(path_in_env) = resolve_executable_in_path("z3") {
        let resolved = unwrap_chocolatey_shim(&path_in_env);
        let mut probe_cmd = Command::new(&resolved);
        probe_cmd.arg("--version");
        let probe_deadline = std::time::Instant::now() + std::time::Duration::from_millis(2000);
        if let Ok(out) = execute_process_until_deadline(
            probe_cmd,
            None,
            probe_deadline,
            std::time::Duration::from_millis(10),
        ) {
            if out.status.success() {
                return Some(resolved);
            }
        }
    }

    // Common fallback directories on Windows / Unix
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_default();
    let candidates = [
        PathBuf::from(&home)
            .join(".axiom")
            .join("bin")
            .join("z3.exe"),
        PathBuf::from(&home).join(".axiom").join("bin").join("z3"),
        PathBuf::from("C:\\Program Files\\z3\\bin\\z3.exe"),
        PathBuf::from("/usr/bin/z3"),
        PathBuf::from("/usr/local/bin/z3"),
        PathBuf::from("/opt/homebrew/bin/z3"),
    ];

    for path in &candidates {
        if path.is_file() {
            return Some(clean_canonicalize(path));
        }
    }

    None
}

/// Retrieves the dynamically detected version string of Z3 executable with hard timeout watchdog and async I/O.
pub fn get_z3_version(z3_path: &Path) -> String {
    let mut cmd = Command::new(z3_path);
    cmd.arg("--version");
    let deadline = std::time::Instant::now() + TimeoutPolicy::DEFAULT_VERSION_PROBE.timeout;
    let poll_interval = TimeoutPolicy::DEFAULT_VERSION_PROBE.poll_interval;

    if let Ok(out) = execute_process_until_deadline(cmd, None, deadline, poll_interval) {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout);
            if let Some(pos) = s.find("version ") {
                let rest = &s[pos + 8..];
                let ver = rest.split_whitespace().next().unwrap_or("").trim();
                if !ver.is_empty() {
                    return ver.to_string();
                }
            }
        }
    }

    "unknown".to_string()
}

/// Queries and returns the canonical identity and cryptographic fingerprint of the system solver.
pub fn resolve_solver_identity() -> SolverIdentity {
    if let Some(z3_path) = find_z3_executable() {
        let version = get_z3_version(&z3_path);
        let sha256 = compute_file_sha256(&z3_path);
        let path_str = z3_path.to_string_lossy().to_string();
        SolverIdentity {
            backend: "Microsoft Z3 (SMT-LIB2)".to_string(),
            path: Some(path_str),
            version,
            sha256,
            available: true,
        }
    } else {
        SolverIdentity {
            backend: "internal_symbolic".to_string(),
            path: None,
            version: env!("CARGO_PKG_VERSION").to_string(),
            sha256: None,
            available: false,
        }
    }
}

/// Executes a verification query using the Z3 solver via standard input with a 10s timeout.
pub fn run_z3_query(z3_path: &Path, smt2_query: &str) -> Result<Z3Result, String> {
    run_z3_query_with_timeout(z3_path, smt2_query, 10000)
}

/// Executes a verification query using the Z3 solver with configurable hard timeout.
pub fn run_z3_query_with_timeout(
    z3_path: &Path,
    smt2_query: &str,
    timeout_ms: u32,
) -> Result<Z3Result, String> {
    // [Spec 4] 全局精确绝对截止时间控制，严格等于调用方设定的 timeout_ms
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms as u64);
    let poll_interval = std::time::Duration::from_millis(5);

    // Give Z3 a small margin to emit `unknown` cleanly before the strict wall-clock deadline fires,
    // so callers can run per-obligation isolation instead of treating a solver timeout as an I/O error.
    let z3_timeout_ms = timeout_ms.saturating_sub(500).max(timeout_ms / 2);
    let mut cmd = Command::new(z3_path);
    cmd.arg("-in")
        .arg("-smt2")
        .arg("-model")
        .arg(format!("-t:{}", z3_timeout_ms));

    // 移除脚本中手写的 `(get-model)`。
    // 在 SMT-LIB2 标准中，若证明不可满足 (unsat)，显式执行 (get-model) 会触发
    // "model is not available" 错误并使 Z3 进程以非零状态码退出。
    // 配合命令行参数 `-model`，Z3 会在满足 (sat) 时自动输出模型，
    // 而在证明成立 (unsat) 时干净地以状态码 0 退出，从而支持严格 fail-closed 校验 out.status.success()。
    let cleaned_query = smt2_query.replace("(get-model)", "");

    let out = execute_process_until_deadline(
        cmd,
        Some(cleaned_query.as_bytes()),
        deadline,
        poll_interval,
    )?;

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);

    // [P1 Spec 1] 强制 fail-closed 退出状态校验：任何非 0 退出（SIGSEGV、OOM、崩溃等）直接拒识为 Err
    if !out.status.success() {
        let code_str = match out.status.code() {
            Some(c) => format!("exit code {}", c),
            None => "terminated by signal".to_string(),
        };
        return Err(format!(
            "z3 process failed with {}: {}",
            code_str,
            stderr.trim()
        ));
    }

    if !stderr.is_empty() && stderr.contains("error") {
        return Err(format!("z3 error: {}", stderr.trim()));
    }

    parse_z3_output(&stdout)
}

/// Parses the output of `(check-sat)` and `(get-model)` from Z3.
pub fn parse_z3_output(stdout: &str) -> Result<Z3Result, String> {
    let trimmed = stdout.trim();
    if trimmed.starts_with("unsat") {
        return Ok(Z3Result::Unsat);
    }
    if trimmed.starts_with("unknown") || trimmed.starts_with("timeout") {
        return Ok(Z3Result::Unknown(trimmed.to_string()));
    }
    if trimmed.starts_with("sat") {
        let counter_example = parse_z3_model(trimmed);
        return Ok(Z3Result::Sat(counter_example));
    }

    Err(format!("unrecognized z3 output: {}", trimmed))
}

/// Extracts variable assignments from SMT-LIB2 model S-expressions.
/// e.g. `(model (define-fun x () Real 10.5) (define-fun y () Int (- 5)))`
fn parse_z3_model(output: &str) -> CounterExample {
    use crate::smtlib2::{parse_sexp_script, SExp};
    use crate::ModelValue;
    fn numeral(value: &SExp, real: bool) -> Option<String> {
        match value {
            SExp::Atom(n)
                if n.parse::<i64>().is_ok()
                    || real
                        && n.split_once('.').is_some_and(|(a, b)| {
                            !a.is_empty()
                                && !b.is_empty()
                                && a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit())
                        }) =>
            {
                Some(n.clone())
            }
            SExp::List(items) => match items.as_slice() {
                [op, n] if op.as_atom() == Some("-") => {
                    if !real {
                        return format!("-{}", n.as_atom()?)
                            .parse::<i64>()
                            .ok()
                            .map(|v| v.to_string());
                    }
                    Some(format!("-{}", numeral(n, true)?))
                }
                [op, a, b] if real && op.as_atom() == Some("/") => {
                    Some(format!("{}/{}", numeral(a, true)?, numeral(b, true)?))
                }
                _ => None,
            },
            _ => None,
        }
    }
    fn collect(form: &SExp, values: &mut crate::counterexample::Assignments) {
        let SExp::List(items) = form else {
            return;
        };
        if items.first().and_then(SExp::as_atom) != Some("define-fun") {
            if items
                .first()
                .and_then(SExp::as_atom)
                .is_none_or(|s| s == "model")
            {
                for item in items {
                    collect(item, values);
                }
            }
            return;
        }
        let [_, SExp::Atom(name), SExp::List(args), sort, value] = items.as_slice() else {
            return;
        };
        if !args.is_empty() || name == "result" {
            return;
        }
        let parsed = match sort.as_atom() {
            Some("Int") => numeral(value, false).map(ModelValue::Int),
            Some("Real") => numeral(value, true).map(ModelValue::Real),
            Some("Bool") => value
                .as_atom()
                .and_then(|s| s.parse().ok())
                .map(ModelValue::Bool),
            _ => None,
        };
        values.insert(name.clone(), parsed.unwrap_or(ModelValue::Unavailable));
    }
    let mut values = Default::default();
    for form in parse_sexp_script(output).unwrap_or_default() {
        collect(&form, &mut values);
    }
    CounterExample::from_model(values)
}

#[test]
fn malformed_or_composite_values_are_not_guessed_from_embedded_numerals() {
    let Z3Result::Sat(ce)=parse_z3_output("sat\n(model (define-fun x () Int (bogus 7)) (define-fun y () Int (- 9007199254740993)) (define-fun xs () (Seq Int) (seq.unit 42)))").unwrap() else {panic!()};
    assert_eq!(ce.exact_i64("y"), Some(-9007199254740993));
    for key in ["x", "xs"] {
        assert_eq!(ce.assignments()[key], crate::ModelValue::Unavailable);
        assert!(!ce.contains_key(key));
    }
}

/// A sealed, read-only solver binary stored in a content-addressed sandbox path.
/// Eliminates TOCTOU completely by ensuring that version probe, vacuity checks,
/// and SMT-LIB2 queries all execute against this immutable, byte-verified sandbox file.
/// 不可变的沙箱求解器密封产物（仅包含内容寻址的字段，解耦调用方来源路径）。
#[derive(Debug, Clone)]
pub struct SealedSolverArtifact {
    pub sealed_path: PathBuf,
    pub sha256: String,
    pub version: String,
}

/// A sealed, read-only solver binary stored in a content-addressed sandbox path.
/// Eliminates TOCTOU completely by ensuring that version probe, vacuity checks,
/// and SMT-LIB2 queries all execute against this immutable, byte-verified sandbox file.
#[derive(Debug, Clone)]
pub struct SealedSolverBinary {
    pub source_path: PathBuf,
    pub sealed_path: PathBuf,
    pub sha256: String,
    pub version: String,
}

static SEAL_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static SEALED_CACHE: std::sync::OnceLock<std::sync::RwLock<HashMap<String, SealedSolverArtifact>>> =
    std::sync::OnceLock::new();

fn get_sealed_cache() -> &'static std::sync::RwLock<HashMap<String, SealedSolverArtifact>> {
    SEALED_CACHE.get_or_init(|| std::sync::RwLock::new(HashMap::new()))
}

#[cfg(windows)]
mod os_file_lock {
    use std::fs::File;
    use std::os::windows::io::AsRawHandle;

    const LOCKFILE_EXCLUSIVE_LOCK: u32 = 0x00000002;
    const LOCKFILE_FAIL_IMMEDIATELY: u32 = 0x00000001;

    #[repr(C)]
    #[allow(clippy::upper_case_acronyms)]
    struct OVERLAPPED {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        h_event: *mut std::ffi::c_void,
    }

    extern "system" {
        fn LockFileEx(
            hFile: *mut std::ffi::c_void,
            dwFlags: u32,
            dwReserved: u32,
            nNumberOfBytesToLockLow: u32,
            nNumberOfBytesToLockHigh: u32,
            lpOverlapped: *mut OVERLAPPED,
        ) -> i32;
        fn UnlockFileEx(
            hFile: *mut std::ffi::c_void,
            dwReserved: u32,
            nNumberOfBytesToLockLow: u32,
            nNumberOfBytesToLockHigh: u32,
            lpOverlapped: *mut OVERLAPPED,
        ) -> i32;
    }

    pub(super) fn try_lock_exclusive(file: &File) -> bool {
        let handle = file.as_raw_handle();
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        let res = unsafe {
            LockFileEx(
                handle,
                LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                0,
                1,
                0,
                &mut overlapped,
            )
        };
        res != 0
    }

    pub(super) fn unlock(file: &File) {
        let handle = file.as_raw_handle();
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        unsafe {
            let _ = UnlockFileEx(handle, 0, 1, 0, &mut overlapped);
        }
    }
}

#[cfg(unix)]
mod os_file_lock {
    use std::fs::File;
    use std::os::unix::io::AsRawFd;

    pub(super) fn try_lock_exclusive(file: &File) -> bool {
        let fd = file.as_raw_fd();
        unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) == 0 }
    }

    pub(super) fn unlock(file: &File) {
        let fd = file.as_raw_fd();
        unsafe {
            let _ = libc::flock(fd, libc::LOCK_UN);
        }
    }
}

#[cfg(not(any(windows, unix)))]
mod os_file_lock {
    use std::fs::File;
    pub fn try_lock_exclusive(_file: &File) -> bool {
        true
    }
    pub fn unlock(_file: &File) {}
}

struct CrossProcessFileLock {
    file: std::fs::File,
}

impl Drop for CrossProcessFileLock {
    fn drop(&mut self) {
        os_file_lock::unlock(&self.file);
    }
}

impl SealedSolverBinary {
    /// Copies and seals a solver executable into an immutable, SHA-256-verified sandbox directory.
    /// Employs a process-wide mutex, high-entropy unique temporary files, and an "AlreadyExists
    /// verify-and-reuse winner" atomic protocol to ensure multi-threaded and multi-process concurrency safety.
    pub fn seal_from_path(source_path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(source_path).map_err(|e| {
            format!(
                "failed to read solver binary at {}: {e}",
                source_path.display()
            )
        })?;

        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        let sha256 = format!("{:x}", hasher.finalize());

        // 1. 快路径：先查进程内读写锁只读缓存，命中且物理文件有效直接现场组装传入的 source_path 返回
        if let Ok(cache) = get_sealed_cache().read() {
            if let Some(artifact) = cache.get(&sha256) {
                if artifact.sealed_path.is_file()
                    && compute_file_sha256(&artifact.sealed_path).as_deref() == Some(&sha256)
                {
                    return Ok(Self {
                        source_path: source_path.to_path_buf(),
                        sealed_path: artifact.sealed_path.clone(),
                        sha256: artifact.sha256.clone(),
                        version: artifact.version.clone(),
                    });
                }
            }
        }

        // 2. 慢路径：获取进程内互斥锁进行二次检测
        let _guard = SEAL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(cache) = get_sealed_cache().read() {
            if let Some(artifact) = cache.get(&sha256) {
                if artifact.sealed_path.is_file()
                    && compute_file_sha256(&artifact.sealed_path).as_deref() == Some(&sha256)
                {
                    return Ok(Self {
                        source_path: source_path.to_path_buf(),
                        sealed_path: artifact.sealed_path.clone(),
                        sha256: artifact.sha256.clone(),
                        version: artifact.version.clone(),
                    });
                }
            }
        }

        let temp_dir = std::env::temp_dir();
        let sandbox_dir = temp_dir.join("axiom_sealed_solvers").join(&sha256);
        let filename = if cfg!(windows) { "z3.exe" } else { "z3" };
        std::fs::create_dir_all(&sandbox_dir)
            .map_err(|e| format!("failed to create sealed solver directory: {e}"))?;

        let sealed_path = sandbox_dir.join(filename);

        // 3. 跨进程排他锁协议 (基于操作系统内核文件锁，进程退出/异常终止时由 OS 内核自动释放，杜绝 ABA 误删与慢进程驱逐)
        let lock_file_path = sandbox_dir.join(".seal.lock");
        let lock_file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_file_path)
            .map_err(|e| {
                format!(
                    "failed to open cross-process lock file at {}: {e}",
                    lock_file_path.display()
                )
            })?;

        let lock_deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let mut _file_guard = None;
        while std::time::Instant::now() < lock_deadline {
            if os_file_lock::try_lock_exclusive(&lock_file) {
                _file_guard = Some(CrossProcessFileLock { file: lock_file });
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        // 强锁保障：若超时未拿到跨进程锁，绝不无锁进入临界区，必须 Fail-Closed 返回错误
        if _file_guard.is_none() {
            return Err(format!(
                "failed to acquire cross-process lock for sealed solver at {} within deadline",
                lock_file_path.display()
            ));
        }

        // 4. “绝不破坏赢家”协议：锁内首先检查目标文件是否已存在且 SHA-256 完全吻合
        let already_valid =
            sealed_path.is_file() && compute_file_sha256(&sealed_path).as_deref() == Some(&sha256);

        if !already_valid {
            // 仅在目标文件不存在或内容已损坏时，清理并原子发布新文件
            if sealed_path.exists() {
                let mut perms = std::fs::metadata(&sealed_path)
                    .map(|m| m.permissions())
                    .ok();
                if let Some(ref mut p) = perms {
                    #[cfg(windows)]
                    p.set_readonly(false);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        p.set_mode(0o700);
                    }
                    let _ = std::fs::set_permissions(&sealed_path, p.clone());
                }
                let _ = std::fs::remove_file(&sealed_path);
            }

            let thread_id = format!("{:?}", std::thread::current().id());
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let temp_write_path = sandbox_dir.join(format!(
                "tmp_{}_{}_{}.bin",
                std::process::id(),
                thread_id.replace(|c: char| !c.is_alphanumeric(), "_"),
                nanos
            ));

            std::fs::write(&temp_write_path, &bytes)
                .map_err(|e| format!("failed to write sealed solver binary: {e}"))?;

            let mut perms = std::fs::metadata(&temp_write_path)
                .map_err(|e| e.to_string())?
                .permissions();
            #[cfg(windows)]
            perms.set_readonly(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                perms.set_mode(0o500);
            }
            let _ = std::fs::set_permissions(&temp_write_path, perms);

            if let Err(e) = std::fs::rename(&temp_write_path, &sealed_path) {
                let _ = std::fs::remove_file(&temp_write_path);
                // 检查是否已被并发竞争赢家成功发布且 SHA-256 完全匹配
                if sealed_path.is_file()
                    && compute_file_sha256(&sealed_path).as_deref() == Some(&sha256)
                {
                    // 并发发布赢家校验通过，优雅复用
                } else {
                    return Err(format!("failed to commit sealed solver binary: {e}"));
                }
            }
        }

        let verified_sha = compute_file_sha256(&sealed_path)
            .ok_or_else(|| "failed to hash sealed solver binary".to_string())?;
        if verified_sha != sha256 {
            return Err(format!(
                "sealed solver binary hash mismatch: expected {sha256}, got {verified_sha}"
            ));
        }

        let version = get_z3_version(&sealed_path);
        if version.is_empty() || version.eq_ignore_ascii_case("unknown") {
            return Err(format!(
                "sealed solver binary at {} failed version probe or reported unknown",
                sealed_path.display()
            ));
        }

        // 5. 写入进程内只读内容缓存（解耦 source_path）
        let artifact = SealedSolverArtifact {
            sealed_path: sealed_path.clone(),
            sha256: sha256.clone(),
            version: version.clone(),
        };

        if let Ok(mut cache) = get_sealed_cache().write() {
            cache.insert(sha256.clone(), artifact);
        }

        let sealed = Self {
            source_path: source_path.to_path_buf(),
            sealed_path,
            sha256,
            version,
        };

        Ok(sealed)
    }

    /// Verifies post-execution cryptographic integrity of the sealed binary file.
    pub fn verify_post_integrity(&self) -> bool {
        match compute_file_sha256(&self.sealed_path) {
            Some(ref h) => h == &self.sha256,
            None => false,
        }
    }
}

const SAT_SENTINEL: &str = "__AXIOM_SAT_END__";
const MODEL_SENTINEL: &str = "__AXIOM_MODEL_END__";

struct ActiveZ3Process {
    supervisor: crate::process_supervisor::ProcessSupervisor,
    stdin: Option<std::process::ChildStdin>,
    stdout_rx: std::sync::mpsc::Receiver<std::io::Result<String>>,
    stdout_thread: Option<std::thread::JoinHandle<()>>,
    stderr_buf: std::sync::Arc<std::sync::Mutex<String>>,
    stderr_thread: Option<std::thread::JoinHandle<()>>,
}

impl ActiveZ3Process {
    fn spawn(sealed_path: &Path, timeout_ms: u32) -> Result<Self, String> {
        use std::io::{BufRead, BufReader, Read};
        use std::process::Stdio;

        let mut cmd = Command::new(sealed_path);
        cmd.arg("-in")
            .arg("-smt2")
            .arg(format!("-t:{timeout_ms}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut supervisor = crate::process_supervisor::ProcessSupervisor::spawn(cmd)?;
        let stdin = supervisor
            .take_stdin()
            .ok_or_else(|| "failed to acquire stdin pipe for persistent Z3 worker".to_string())?;
        let stdout = supervisor
            .take_stdout()
            .ok_or_else(|| "failed to acquire stdout pipe for persistent Z3 worker".to_string())?;
        let stderr = supervisor
            .take_stderr()
            .ok_or_else(|| "failed to acquire stderr pipe for persistent Z3 worker".to_string())?;

        let (stdout_tx, stdout_rx) = std::sync::mpsc::channel();
        let stdout_thread = std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        if stdout_tx.send(Ok(line.clone())).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = stdout_tx.send(Err(e));
                        break;
                    }
                }
            }
        });

        let stderr_buf = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let stderr_buf_clone = stderr_buf.clone();
        let stderr_thread = std::thread::spawn(move || {
            let mut reader = BufReader::new(stderr);
            let mut chunk = [0u8; 1024];
            loop {
                match reader.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if let Ok(mut guard) = stderr_buf_clone.lock() {
                            if guard.len() < 8192 {
                                guard.push_str(&String::from_utf8_lossy(&chunk[..n]));
                            }
                        }
                    }
                }
            }
        });

        Ok(Self {
            supervisor,
            stdin: Some(stdin),
            stdout_rx,
            stdout_thread: Some(stdout_thread),
            stderr_buf,
            stderr_thread: Some(stderr_thread),
        })
    }

    fn drain_stderr(&self) -> String {
        if let Ok(mut guard) = self.stderr_buf.lock() {
            std::mem::take(&mut *guard)
        } else {
            String::new()
        }
    }

    fn shutdown_with_exit_detail(mut self) -> String {
        self.stdin.take();
        let mut exit_detail = String::new();
        let wait_deadline = std::time::Instant::now() + std::time::Duration::from_millis(150);
        let mut exited_status = None;
        while std::time::Instant::now() < wait_deadline {
            if let Ok(Some(status)) = self.supervisor.try_wait() {
                exited_status = Some(status);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        if exited_status.is_none() {
            let _ = self.supervisor.terminate();
            if let Ok(Some(status)) = self.supervisor.try_wait() {
                exited_status = Some(status);
            }
        }
        if let Some(h) = self.stdout_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.stderr_thread.take() {
            let _ = h.join();
        }
        if let Some(status) = exited_status {
            if !status.success() {
                exit_detail = match status.code() {
                    Some(c) => format!("exit code {c}"),
                    None => "terminated by signal".into(),
                };
            }
        }
        if let Ok(guard) = self.stderr_buf.lock() {
            let trimmed = guard.trim();
            if !trimmed.is_empty() {
                if !exit_detail.is_empty() {
                    exit_detail.push_str(": ");
                }
                exit_detail.push_str(trimmed);
            }
        }
        exit_detail
    }
}

impl Drop for ActiveZ3Process {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.supervisor.terminate();
        if let Some(h) = self.stdout_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.stderr_thread.take() {
            let _ = h.join();
        }
    }
}

/// Persistent interactive Z3 solver worker that reuses a single sealed Z3 process across queries.
/// Uses `(reset)` between queries, strips `(get-model)` before `(check-sat)`, and requests
/// `(get-model)` ONLY when `(check-sat)` returns `sat`. Respawns automatically after errors,
/// EOF, crashes, or hard-deadline timeouts, failing closed on any abnormal termination.
pub struct Z3PersistentWorker {
    sealed_path: PathBuf,
    timeout_ms: u32,
    active: Option<ActiveZ3Process>,
}

fn prepare_interactive_query_body(smt2_query: &str) -> String {
    let without_model = smt2_query.replace("(get-model)", "");
    let trimmed = without_model.trim();
    trimmed
        .strip_suffix("(check-sat)")
        .unwrap_or(trimmed)
        .trim()
        .to_string()
}

fn read_lines_until_sentinel(
    rx: &std::sync::mpsc::Receiver<std::io::Result<String>>,
    sentinel: &str,
    deadline: std::time::Instant,
) -> Result<Vec<String>, String> {
    let mut lines = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err("z3 persistent worker timed out".into());
        }
        match rx.recv_timeout(remaining) {
            Ok(Ok(line)) => {
                if line.trim().trim_matches('"') == sentinel {
                    return Ok(lines);
                }
                lines.push(line);
            }
            Ok(Err(e)) => {
                return Err(format!("z3 stdout read error: {e}"));
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                return Err("z3 persistent worker timed out".into());
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err("z3 persistent worker exited unexpectedly (EOF)".into());
            }
        }
    }
}

impl Z3PersistentWorker {
    /// Spawns a new persistent interactive Z3 worker backed by `sealed_path`.
    pub fn spawn(sealed_path: &Path, timeout_ms: u32) -> Result<Self, String> {
        let active = ActiveZ3Process::spawn(sealed_path, timeout_ms)?;
        Ok(Self {
            sealed_path: sealed_path.to_path_buf(),
            timeout_ms,
            active: Some(active),
        })
    }

    fn kill_active_with_context(&mut self, err: String) -> String {
        if let Some(proc) = self.active.take() {
            let detail = proc.shutdown_with_exit_detail();
            if !detail.is_empty() {
                return format!("{err} ({detail})");
            }
        }
        err
    }

    /// Runs a query using the worker's configured timeout.
    pub fn run_query(&mut self, smt2_query: &str) -> Result<Z3Result, String> {
        self.run_query_with_timeout(smt2_query, self.timeout_ms)
    }

    /// Runs a query on the persistent Z3 worker with a hard deadline watchdog.
    pub fn run_query_with_timeout(
        &mut self,
        smt2_query: &str,
        timeout_ms: u32,
    ) -> Result<Z3Result, String> {
        use std::io::Write;

        if self.timeout_ms != timeout_ms {
            self.active.take();
            self.timeout_ms = timeout_ms;
        }
        if self.active.is_none() {
            let z3_timeout_ms = timeout_ms.saturating_sub(500).max(timeout_ms / 2);
            self.active = Some(ActiveZ3Process::spawn(&self.sealed_path, z3_timeout_ms)?);
        }

        let deadline =
            std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms as u64);
        let body = prepare_interactive_query_body(smt2_query);
        let sat_payload = format!("(reset)\n{body}\n(check-sat)\n(echo \"{SAT_SENTINEL}\")\n");

        let write_res = (|| {
            let proc = self.active.as_mut().expect("active worker present");
            let _ = proc.drain_stderr();
            let stdin = proc
                .stdin
                .as_mut()
                .ok_or_else(|| "z3 persistent worker stdin closed".to_string())?;
            stdin
                .write_all(sat_payload.as_bytes())
                .map_err(|e| format!("failed to write query to persistent Z3 worker: {e}"))?;
            stdin
                .flush()
                .map_err(|e| format!("failed to flush persistent Z3 worker stdin: {e}"))
        })();
        if let Err(err) = write_res {
            return Err(self.kill_active_with_context(err));
        }

        let (sat_lines, sat_stderr) = {
            let proc = self.active.as_ref().expect("active worker present");
            let lines = read_lines_until_sentinel(&proc.stdout_rx, SAT_SENTINEL, deadline);
            let stderr = proc.drain_stderr();
            (lines, stderr)
        };
        let sat_lines = match sat_lines {
            Ok(lines) => lines,
            Err(err) => return Err(self.kill_active_with_context(err)),
        };
        if sat_stderr.to_ascii_lowercase().contains("error") {
            return Err(
                self.kill_active_with_context(format!("z3 stderr error: {}", sat_stderr.trim()))
            );
        }

        let sat_output = sat_lines.join("");
        let trimmed = sat_output.trim();
        let mut status_token: Option<&str> = None;
        for line in &sat_lines {
            let l = line.trim();
            if l.is_empty() {
                continue;
            }
            if l.contains("(error ") || l.starts_with("(error") {
                return Err(self.kill_active_with_context(format!("z3 error: {trimmed}")));
            }
            if l.starts_with("(warning") {
                continue;
            }
            if status_token.is_none() {
                status_token = Some(l);
            }
        }

        let status = status_token.unwrap_or(trimmed);
        if status.starts_with("unsat") {
            return Ok(Z3Result::Unsat);
        }
        if status.starts_with("unknown") || status.starts_with("timeout") {
            return Ok(Z3Result::Unknown(trimmed.to_string()));
        }
        if status.starts_with("sat") {
            let model_payload = format!("(get-model)\n(echo \"{MODEL_SENTINEL}\")\n");
            let model_write_res = (|| {
                let proc = self.active.as_mut().expect("active worker present");
                let stdin = proc
                    .stdin
                    .as_mut()
                    .ok_or_else(|| "z3 persistent worker stdin closed".to_string())?;
                stdin
                    .write_all(model_payload.as_bytes())
                    .map_err(|e| format!("failed to request model from Z3 worker: {e}"))?;
                stdin
                    .flush()
                    .map_err(|e| format!("failed to flush model request to Z3 worker: {e}"))
            })();
            if let Err(err) = model_write_res {
                return Err(self.kill_active_with_context(err));
            }

            let (model_lines, model_stderr) = {
                let proc = self.active.as_ref().expect("active worker present");
                let lines = read_lines_until_sentinel(&proc.stdout_rx, MODEL_SENTINEL, deadline);
                let stderr = proc.drain_stderr();
                (lines, stderr)
            };
            let model_lines = match model_lines {
                Ok(lines) => lines,
                Err(err) => return Err(self.kill_active_with_context(err)),
            };
            if model_stderr.to_ascii_lowercase().contains("error") {
                return Err(self.kill_active_with_context(format!(
                    "z3 stderr error: {}",
                    model_stderr.trim()
                )));
            }
            let model_output = model_lines.join("");
            if model_output.contains("(error ") || model_output.trim_start().starts_with("(error") {
                return Err(self
                    .kill_active_with_context(format!("z3 model error: {}", model_output.trim())));
            }
            return Ok(Z3Result::Sat(parse_z3_model(&model_output)));
        }

        Err(self.kill_active_with_context(format!("unrecognized z3 output: {trimmed}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_process_execution_deadline_watchdog_kills_hung_process() {
        #[cfg(windows)]
        let mut cmd = Command::new("powershell");
        #[cfg(windows)]
        cmd.args(["-Command", "Start-Sleep -Seconds 10"]);

        #[cfg(unix)]
        let mut cmd = Command::new("sleep");
        #[cfg(unix)]
        cmd.arg("10");

        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(150);
        let start = std::time::Instant::now();
        let res = execute_process_until_deadline(
            cmd,
            None,
            deadline,
            std::time::Duration::from_millis(10),
        );

        let elapsed = start.elapsed();
        assert!(
            res.is_err(),
            "expected process to be terminated due to deadline"
        );
        assert!(
            elapsed < std::time::Duration::from_secs(3),
            "process watchdog must kill process promptly without hanging, elapsed: {:?}",
            elapsed
        );
    }

    #[test]
    fn test_solver_identity_resolution() {
        let id = resolve_solver_identity();
        assert!(!id.backend.is_empty());
        assert!(!id.version.is_empty());
        if id.available {
            assert!(id.path.is_some());
            assert!(id.sha256.is_some());
        }
    }

    #[test]
    fn test_run_z3_query_non_zero_exit_fails_closed() {
        let temp_dir = std::env::temp_dir();
        #[cfg(windows)]
        let script_path = temp_dir.join("axiom_test_fail_solver.cmd");
        #[cfg(not(windows))]
        let script_path = temp_dir.join("axiom_test_fail_solver.sh");

        #[cfg(windows)]
        std::fs::write(&script_path, "@exit 42\r\n").unwrap();
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(&script_path, "#!/bin/sh\nexit 42\n").unwrap();
            let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&script_path, perms).unwrap();
        }

        let res = run_z3_query_with_timeout(&script_path, "(check-sat)", 2000);
        let _ = std::fs::remove_file(&script_path);

        assert!(res.is_err(), "Non-zero exit code must fail-closed");
        let err = res.unwrap_err();
        assert!(
            err.contains("42"),
            "Error message must report exit code 42, got: {}",
            err
        );
    }

    #[test]
    fn test_sealed_solver_binary_sandbox() {
        if let Some(z3_path) = find_z3_executable() {
            let original_sha = compute_file_sha256(&z3_path).expect("hash original z3");
            let sealed = SealedSolverBinary::seal_from_path(&z3_path)
                .expect("seal z3 executable should succeed");

            assert_eq!(sealed.sha256, original_sha);
            assert!(sealed.sealed_path.is_file());
            assert!(!sealed.version.is_empty() && !sealed.version.eq_ignore_ascii_case("unknown"));
            assert!(sealed.verify_post_integrity());

            // 再次密封同一文件验证幂等性与重用
            let sealed_cached = SealedSolverBinary::seal_from_path(&z3_path)
                .expect("re-sealing cached z3 should succeed");
            assert_eq!(sealed_cached.sha256, original_sha);
            assert_eq!(sealed_cached.sealed_path, sealed.sealed_path);
        }
    }

    #[test]
    fn test_sealed_solver_concurrent_seal() {
        if let Some(z3_path) = find_z3_executable() {
            let mut handles = Vec::new();
            for _ in 0..8 {
                let p = z3_path.clone();
                handles.push(std::thread::spawn(move || {
                    SealedSolverBinary::seal_from_path(&p)
                }));
            }

            let mut sealed_paths = Vec::new();
            for h in handles {
                let res = h.join().expect("thread should not panic");
                let sealed = res.expect("concurrent seal must succeed");
                assert!(sealed.verify_post_integrity());
                sealed_paths.push(sealed.sealed_path);
            }

            // 所有线程获得的 sealed_path 应当完全相同
            for p in &sealed_paths[1..] {
                assert_eq!(p, &sealed_paths[0]);
            }
        }
    }

    #[test]
    fn test_sealed_solver_provenance_decoupling() {
        if let Some(z3_path) = find_z3_executable() {
            let temp_dir = std::env::temp_dir();
            let copy_a = temp_dir.join("axiom_test_solver_a.exe");
            let copy_b = temp_dir.join("axiom_test_solver_b.exe");

            let _ = std::fs::copy(&z3_path, &copy_a);
            let _ = std::fs::copy(&z3_path, &copy_b);

            let sealed_a =
                SealedSolverBinary::seal_from_path(&copy_a).expect("seal copy a should succeed");
            let sealed_b =
                SealedSolverBinary::seal_from_path(&copy_b).expect("seal copy b should succeed");

            let _ = std::fs::remove_file(&copy_a);
            let _ = std::fs::remove_file(&copy_b);

            // 无论缓存是否命中，source_path 必须严格对应各自传入的真实来源路径，绝不可跨调用污染
            assert_eq!(sealed_a.source_path, copy_a);
            assert_eq!(sealed_b.source_path, copy_b);
            assert_ne!(sealed_a.source_path, sealed_b.source_path);

            // 但内容寻址的密封沙箱路径和哈希应当完全一致
            assert_eq!(sealed_a.sealed_path, sealed_b.sealed_path);
            assert_eq!(sealed_a.sha256, sealed_b.sha256);
        }
    }

    #[test]
    fn test_cross_process_file_lock_contention_and_crash_release() {
        let temp_dir = std::env::temp_dir();
        let unique_id = format!(
            "axiom_lock_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let test_lock_file = temp_dir.join(format!("{unique_id}.lock"));

        // 预先创建文件
        {
            let _ = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&test_lock_file)
                .expect("create test lock file");
        }

        // 启动当前测试二进制自身作为独立的真实子进程持有该文件的排他锁
        let current_exe = std::env::current_exe().expect("current test exe");
        let mut child = std::process::Command::new(current_exe)
            .args([
                "--exact",
                "z3_solver::tests::helper_lock_holder",
                "--nocapture",
            ])
            .env("AXIOM_TEST_LOCK_HOLDER_PATH", &test_lock_file)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn current test binary helper subprocess");

        // 使用带 5 秒超时保护的有界通道等待子进程握手 "LOCKED"
        let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let stdout = child.stdout.take().expect("child stdout");
        let reader_thread = std::thread::spawn(move || {
            use std::io::BufRead;
            let mut reader = std::io::BufReader::new(stdout);
            let mut line = String::new();
            while let Ok(n) = reader.read_line(&mut line) {
                if n == 0 {
                    break;
                }
                if line.trim() == "LOCKED" {
                    let _ = tx.send(Ok(()));
                    return;
                }
                line.clear();
            }
            let _ = tx.send(Err("EOF without LOCKED".into()));
        });

        match rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                let _ = child.kill();
                panic!("helper child process failed to lock: {e}");
            }
            Err(_) => {
                let _ = child.kill();
                panic!("timed out waiting for helper child process to lock file");
            }
        }

        // 1. 此时子进程正持有排他锁，主进程尝试通过 os_file_lock::try_lock_exclusive 获取，必须失败（返回 false）
        let local_file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&test_lock_file)
            .expect("open lock file in main process");
        let locked_by_main = os_file_lock::try_lock_exclusive(&local_file);
        assert!(
            !locked_by_main,
            "exclusive lock must fail while held by another process"
        );

        // 2. 模拟子进程异常崩溃/被强杀：向子进程发送 kill 信号并在 5 秒 deadline 内有界等待回收
        let kill_res = child.kill();
        assert!(
            kill_res.is_ok(),
            "killing lock holder child process should succeed"
        );
        let wait_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut child_exited = false;
        while std::time::Instant::now() < wait_deadline {
            if let Ok(Some(_)) = child.try_wait() {
                child_exited = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            child_exited,
            "child should exit within 5s deadline after kill"
        );
        let _ = child.wait();
        let _ = reader_thread.join();

        // 3. 子进程终止后，操作系统内核应自动释放该文件句柄持有的排他锁；主进程重试必须成功
        let mut acquired = false;
        for _ in 0..50 {
            if os_file_lock::try_lock_exclusive(&local_file) {
                acquired = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            acquired,
            "OS kernel must release file lock when holding process dies/is killed"
        );

        // 清理解锁并删除文件
        os_file_lock::unlock(&local_file);
        drop(local_file);
        let _ = std::fs::remove_file(&test_lock_file);
    }

    #[test]
    fn test_unwrap_chocolatey_shim_resolves_real_binary() {
        let unique = format!(
            "axiom_choco_shim_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        let shim_dir = root.join("chocolatey").join("bin");
        let real_dir = root
            .join("chocolatey")
            .join("lib")
            .join("z3")
            .join("tools")
            .join("z3-5.5.0-x64-win")
            .join("bin");
        std::fs::create_dir_all(&shim_dir).expect("create shim dir");
        std::fs::create_dir_all(&real_dir).expect("create real z3 dir");

        let shim_path = shim_dir.join("z3.exe");
        let real_path = real_dir.join("z3.exe");
        std::fs::write(&shim_path, vec![0u8; 64]).expect("write mock shim");
        std::fs::write(&real_path, vec![1u8; 2048]).expect("write mock real z3");

        assert_eq!(
            unwrap_chocolatey_shim(&shim_path),
            clean_canonicalize(&real_path)
        );

        let normal_dir = root.join("custom").join("bin");
        std::fs::create_dir_all(&normal_dir).expect("create normal dir");
        let normal_path = normal_dir.join("z3.exe");
        std::fs::write(&normal_path, vec![2u8; 128]).expect("write normal z3");
        assert_eq!(
            unwrap_chocolatey_shim(&normal_path),
            clean_canonicalize(&normal_path)
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_persistent_worker_stderr_error_fails_closed_even_with_unsat() {
        let temp_dir = std::env::temp_dir();
        let unique = format!(
            "axiom_mock_stderr_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        #[cfg(windows)]
        let script_path = temp_dir.join(format!("{unique}.cmd"));
        #[cfg(not(windows))]
        let script_path = temp_dir.join(format!("{unique}.sh"));

        #[cfg(windows)]
        std::fs::write(
            &script_path,
            "@powershell -NoProfile -Command \"while ($null -ne ($l = [Console]::In.ReadLine())) { if ($l -like '*__AXIOM_SAT_END__*') { [Console]::Error.WriteLine('error: solver internal failure'); [Console]::Error.Flush(); Start-Sleep -Milliseconds 50; [Console]::Out.WriteLine('unsat'); [Console]::Out.WriteLine('__AXIOM_SAT_END__'); [Console]::Out.Flush() } }\"\r\n",
        )
        .unwrap();
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(
                &script_path,
                "#!/bin/sh\nwhile IFS= read -r line; do\n  case \"$line\" in\n    *__AXIOM_SAT_END__*)\n      echo 'error: solver internal failure' >&2\n      sleep 0.05\n      echo 'unsat'\n      echo '__AXIOM_SAT_END__'\n      ;;\n  esac\ndone\n",
            )
            .unwrap();
            let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&script_path, perms).unwrap();
        }

        let mut worker =
            Z3PersistentWorker::spawn(&script_path, 5000).expect("spawn mock stderr worker");
        let res = worker.run_query("(check-sat)");
        drop(worker);
        let _ = std::fs::remove_file(&script_path);

        assert!(
            res.is_err(),
            "stderr containing error must fail closed even when stdout says unsat, got: {res:?}"
        );
        let err = res.unwrap_err();
        assert!(
            err.contains("z3 stderr error"),
            "expected stderr error message, got: {err}"
        );
    }

    #[test]
    fn test_persistent_worker_skips_warning_lines_before_unsat() {
        let temp_dir = std::env::temp_dir();
        let unique = format!(
            "axiom_mock_warn_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        #[cfg(windows)]
        let script_path = temp_dir.join(format!("{unique}.cmd"));
        #[cfg(not(windows))]
        let script_path = temp_dir.join(format!("{unique}.sh"));

        #[cfg(windows)]
        std::fs::write(
            &script_path,
            "@powershell -NoProfile -Command \"while ($null -ne ($l = [Console]::In.ReadLine())) { if ($l -like '*__AXIOM_SAT_END__*') { [Console]::Out.WriteLine('(warning \"deprecated option\")'); [Console]::Out.WriteLine(''); [Console]::Out.WriteLine('unsat'); [Console]::Out.WriteLine('__AXIOM_SAT_END__'); [Console]::Out.Flush() } }\"\r\n",
        )
        .unwrap();
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(
                &script_path,
                "#!/bin/sh\nwhile IFS= read -r line; do\n  case \"$line\" in\n    *__AXIOM_SAT_END__*)\n      printf '(warning \"deprecated option\")\\n\\nunsat\\n__AXIOM_SAT_END__\\n'\n      ;;\n  esac\ndone\n",
            )
            .unwrap();
            let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&script_path, perms).unwrap();
        }

        let mut worker =
            Z3PersistentWorker::spawn(&script_path, 5000).expect("spawn mock warning worker");
        let res = worker.run_query("(check-sat)");
        drop(worker);
        let _ = std::fs::remove_file(&script_path);

        assert_eq!(res, Ok(Z3Result::Unsat));
    }

    #[test]
    fn helper_lock_holder() {
        if let Ok(lock_path) = std::env::var("AXIOM_TEST_LOCK_HOLDER_PATH") {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&lock_path)
                .expect("helper open lock file");
            let locked = os_file_lock::try_lock_exclusive(&file);
            assert!(locked, "helper must acquire exclusive lock");
            use std::io::Write;
            println!("LOCKED");
            let _ = std::io::stdout().flush();
            // 保持持锁，休眠等待主进程强杀
            std::thread::sleep(std::time::Duration::from_secs(60));
            std::process::exit(0);
        }
    }
}
