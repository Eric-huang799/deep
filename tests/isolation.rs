//! Windows-only integration test. Both processes are this test executable.
//! No guest program, existing target file, shell, or network service is used.
#![cfg(windows)]

#[path = "../src/sandbox.rs"]
mod sandbox;

use std::{
    env,
    fs::{self, OpenOptions},
    io::{self, BufRead, Read, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const TARGET: &str = "temporary-canary";
const ROLE: &str = "DEEP_TEST_SANDBOX_ROLE";
const TEST: &str = "windows_worker_isolation";

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        // Both entries were created exclusively by this test.
        let _ = fs::remove_file(self.0.join(TARGET));
        let _ = fs::remove_dir(&self.0);
    }
}

struct Worker(Child);
impl Drop for Worker {
    fn drop(&mut self) {
        // Covers assertion/handshake failure before job assignment.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// The only attempted descendant is an inert listing of this test binary.
fn descendant() -> Command {
    let mut cmd = Command::new(env::current_exe().unwrap());
    cmd.arg("--list")
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    cmd
}

fn signal(message: &str) {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "\n{message}").unwrap();
    stdout.flush().unwrap();
}

fn worker_probe() {
    // No writes or truncation. First prove this very process can obtain
    // write access to the exact same temporary file before its token changes.
    let open = || OpenOptions::new().write(true).open(TARGET);
    drop(open().expect("positive control: write-open before restricting token"));
    assert_eq!(fs::read(TARGET).unwrap(), b"unchanged");
    // Only the job changes between these two launch attempts.
    let listing = descendant()
        .output()
        .expect("positive control: spawn before private job");
    assert!(listing.status.success());
    assert!(String::from_utf8_lossy(&listing.stdout).contains(TEST));
    signal("controls-passed");
    let mut byte = [0u8];
    io::stdin().read_exact(&mut byte).unwrap();
    assert_eq!(byte, [1]);
    let denied = descendant()
        .output()
        .expect_err("job must reject a second process");
    assert!(denied.raw_os_error().is_some(), "{denied}");
    sandbox::restrict_self().unwrap();
    let report = sandbox::report().unwrap();
    assert!(report.contains("\"process_limit\":1"));
    assert!(report.contains("\"kill_on_close\":true"));
    assert!(report.contains("\"no_write_up\":true"));
    assert!(report.contains("\"restricted_thread\":true"));
    let denied = open().expect_err("restricted worker obtained write access");
    assert_eq!(denied.kind(), io::ErrorKind::PermissionDenied);
    let denied = fs::File::open(TARGET).expect_err("restricted worker obtained read access");
    assert_eq!(denied.kind(), io::ErrorKind::PermissionDenied);
    let mut data = Vec::<u8>::new();
    data.try_reserve_exact(1 << 20)
        .expect("1 MiB allocation should fit");
    assert!(
        data.try_reserve_exact(257 << 20).is_err(),
        "allocation exceeded job limit"
    );
    signal("restrictions-confirmed");
    // The parent observes an actual process exit after dropping its guard.
    // Keep the pipe open and do not read EOF as an implicit shutdown signal.
    thread::sleep(Duration::from_secs(20));
    panic!("guard close did not terminate the worker");
}

#[test]
fn windows_worker_isolation() {
    if env::var_os(ROLE).as_deref() == Some(std::ffi::OsStr::new("worker")) {
        return worker_probe();
    }
    let parent = env::var_os("DEEP_TEST_TMP")
        .map(PathBuf::from)
        .unwrap_or_else(env::temp_dir);
    fs::create_dir_all(&parent).unwrap();
    let root = parent
        .canonicalize()
        .unwrap()
        .join(format!("deep-job-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let fixture = Fixture(root);
    let canary = fixture.0.join(TARGET);
    fs::File::create_new(&canary)
        .unwrap()
        .write_all(b"unchanged")
        .unwrap();
    let mut worker = Worker(
        Command::new(env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture", "--test-threads=1"])
            .env_clear()
            .env(ROLE, "worker")
            .current_dir(&fixture.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );

    let stdout = worker.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let reader = thread::spawn(move || {
        for line in io::BufReader::new(stdout).lines().map_while(Result::ok) {
            if matches!(line.as_str(), "controls-passed" | "restrictions-confirmed") {
                if tx.send(line).is_err() {
                    break;
                }
            }
        }
    });
    let wait = || {
        rx.recv_timeout(Duration::from_secs(10))
            .expect("worker handshake failed")
    };
    assert_eq!(wait(), "controls-passed");
    let job: sandbox::Guard = sandbox::attach(&worker.0).unwrap();
    worker.0.stdin.as_mut().unwrap().write_all(&[1]).unwrap();
    assert_eq!(wait(), "restrictions-confirmed");
    assert!(worker.0.try_wait().unwrap().is_none());
    drop(job);
    let start = Instant::now();
    while worker.0.try_wait().unwrap().is_none() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "worker survived job close"
        );
        thread::sleep(Duration::from_millis(10));
    }
    reader.join().unwrap();
    assert_eq!(fs::read(canary).unwrap(), b"unchanged");
}
