use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_TEMP_DIR: AtomicUsize = AtomicUsize::new(0);

fn axiom_bin() -> &'static str {
    env!("CARGO_BIN_EXE_axiom")
}

struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new(label: &str) -> Self {
        let id = NEXT_TEMP_DIR.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "axiom-fmt-crlf-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn write(&self, name: &str, content: &str) -> PathBuf {
        let path = self.path.join(name);
        fs::write(&path, content).expect("write temp file");
        path
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn fmt_check_accepts_crlf_already_formatted_file() {
    let dir = TestDir::new("check");
    let lf = "\
type Counter = {
    value: Int,
} invariant {
    value >= 0,
}

fn inc(c: Counter) -> Counter
    requires {
        c.value < 100,
    }
    ensures {
        result.value == c.value + 1,
    }
{
    { ...c, value: c.value + 1 }
}
";
    let crlf = lf.replace('\n', "\r\n");
    assert!(crlf.contains("\r\n"));

    let file = dir.write("counter.ax", &crlf);
    let out = Command::new(axiom_bin())
        .args(["fmt", file.to_str().expect("utf8 path"), "--check"])
        .output()
        .expect("axiom fmt --check should run");

    assert!(
        out.status.success(),
        "expected CRLF already-formatted file to pass `axiom fmt --check`, got {:?}\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
}
