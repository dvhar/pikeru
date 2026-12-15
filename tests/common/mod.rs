//! Shared test infrastructure for the xdg-desktop-portal-pikeru backend.
//! All test artifacts live under /tmp/pikeru_tests and are cleaned up automatically.
//! Tests use unique D-Bus service names (t0001, t0002, ...) to avoid collision
//! with the system-installed portal.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tempfile::TempDir;
use rusqlite::Connection;

// ---------------------------------------------------------------------------
// Temp directory management
// ---------------------------------------------------------------------------

pub fn test_base_dir() -> PathBuf {
    let base = PathBuf::from("/tmp/pikeru_tests");
    std::fs::create_dir_all(&base).unwrap();
    base
}

pub fn test_run_dir() -> PathBuf {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = test_base_dir().join(format!("run_{}", ts));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn test_workspace() -> TempDir {
    let run = test_run_dir();
    let ws = run.join("workspace");
    std::fs::create_dir_all(&ws).unwrap();
    TempDir::new_in(ws.parent().unwrap()).unwrap()
}

// ---------------------------------------------------------------------------
// Mock file picker script — pure mock, never launches real pikeru
// ---------------------------------------------------------------------------

pub fn create_mock_wrapper(workspace: &TempDir, outputs: &[&str]) -> PathBuf {
    let wrapper = workspace.path().join("mock-pikeru-wrapper.sh");
    let mut script = String::from("#!/bin/bash\n# mock — does NOT invoke real pikeru\n");
    for output in outputs {
        script.push_str(&format!("echo \"{}\"\n", output));
    }
    std::fs::write(&wrapper, script).unwrap();
    let mut perms = std::fs::metadata(&wrapper).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&wrapper, perms).unwrap();
    wrapper
}

#[allow(dead_code)]
pub fn create_mock_indexer(workspace: &TempDir, description: &str) -> PathBuf {
    let script = workspace.path().join("mock-indexer.sh");
    std::fs::write(&script, format!("#!/bin/bash\necho \"{}\"\nexit 0\n", description)).unwrap();
    let mut perms = std::fs::metadata(&script).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).unwrap();
    script
}

#[allow(dead_code)]
/// Creates a mock wrapper that sleeps for approximately `delay_ms` milliseconds
/// per invocation (using Python for sub-second precision), then echoes the
/// argument. Useful for timing-based tests where you want indexing to be slow
/// enough that other operations (like clear_queue) can interrupt between
/// directory processing.
#[allow(dead_code)]
pub fn create_slow_mock_wrapper(workspace: &TempDir, delay_ms: u64, outputs: &[&str]) -> PathBuf {
    let script = workspace.path().join("slow-mock-wrapper.sh");
    let mut lines: Vec<String> = vec!["#!/bin/bash".to_string()];
    if delay_ms > 0 {
        let sleep_secs = (delay_ms as f64) / 1000.0;
        lines.push(format!("python3 -c 'import time; time.sleep({})'", sleep_secs));
    }
    for output in outputs {
        lines.push(format!("echo \"{}\"", output));
    }
    std::fs::write(&script, lines.join("\n")).unwrap();
    let mut perms = std::fs::metadata(&script).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).unwrap();
    script
}

pub fn create_test_dir(workspace: &TempDir, filenames: &[&str]) -> PathBuf {
    let dir = workspace.path().join("testdir");
    std::fs::create_dir_all(&dir).unwrap();
    for name in filenames {
        let path = dir.join(name);
        std::fs::write(&path, format!("content of {}", name)).unwrap();
        let epoch = UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        filetime::set_file_mtime(&path, filetime::FileTime::from_system_time(epoch)).unwrap();
    }
    dir
}

// ---------------------------------------------------------------------------
// Direct DB access helpers
// ---------------------------------------------------------------------------

pub fn open_test_db(db_path: &str) -> Connection {
    if let Some(parent) = std::path::Path::new(db_path).parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let conn = Connection::open(db_path).unwrap();
    conn.execute(
        "CREATE TABLE IF NOT EXISTS descriptions (
            fname      TEXT,
            dir        TEXT,
            description TEXT,
            mtime      REAL
        )",
        [],
    ).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    conn
}

#[allow(dead_code)]
pub fn query_descriptions(conn: &Connection) -> Vec<(String, String)> {
    let mut stmt = conn.prepare(
        "SELECT fname, description FROM descriptions ORDER BY fname"
    ).unwrap();
    let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
    rows.filter_map(|r| r.ok()).collect()
}

pub fn count_descriptions(conn: &Connection) -> usize {
    let mut stmt = conn.prepare("SELECT COUNT(*) FROM descriptions").unwrap();
    stmt.query_row([], |row| row.get::<_, usize>(0)).unwrap()
}

#[allow(dead_code)]
pub fn clear_descriptions(conn: &Connection) {
    conn.execute("DELETE FROM descriptions", []).unwrap();
}

// ---------------------------------------------------------------------------
// Portal guard — runs the debug portal on an isolated D-Bus name/path
// ---------------------------------------------------------------------------

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Returns a unique, collision-free D-Bus service name and object path.
pub fn make_unique_name() -> (String, String) {
    // Use a high-precision timestamp + counter to guarantee uniqueness across
    // test runs (D-Bus holds released names for ~30s).
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
    (
        format!("org.freedesktop.impl.portal.desktop.pikeru.t{:04}{}", ts / 1_000_000, id),
        format!("/org/freedesktop/portal/desktop/test/p{:04}", id),
    )
}

pub struct PortalGuard {
    child: Option<std::process::Child>,
    pub service_name: String,
    pub object_path: String,
    /// Path of the file the portal's stderr is redirected to, so tests can assert
    /// on what it logged. Removed when the guard is dropped.
    pub log_path: PathBuf,
}

impl PortalGuard {


    pub fn new(db_path: &str, config_path: &str) -> Self {
        let (svc, obj) = make_unique_name();
        let portal_bin = env!("CARGO_BIN_EXE_portal");
        let log_path = std::env::temp_dir().join(format!("pikeru_portal_{}.log", svc.replace('.', "_")));
        let log = std::fs::File::create(&log_path).expect("Failed to create portal log file");
        let err = log.try_clone().unwrap();
        let mut child = std::process::Command::new(portal_bin)
            .args(["-c", config_path, "-d", db_path])
            .args(["-s", &svc]).args(["-p", &obj])
            .stderr(std::process::Stdio::from(err))
            .stdout(std::process::Stdio::from(log))
            .spawn().expect("Failed to spawn portal binary");

        // Verify portal is still running before waiting
        if let Ok(Some(code)) = child.try_wait() {
            drop(child);
            panic!("Portal exited immediately with code: {}", code);
        }

        // Wait for the portal to register on D-Bus (poll via python helper)
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/dbus_call.py")
            .to_string_lossy().into_owned();
        let mut waited = 0;
        loop {
            let output = Command::new("python3")
                .args([&script, "_ping", &svc])
                .output();
            if let Ok(out) = output {
                if out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "OK" {
    
                    return Self {
                        child: Some(child),
                        service_name: svc,
                        object_path: obj,
                        log_path,
                    };
                }
            }
            std::thread::sleep(Duration::from_millis(100));
            waited += 100;

            if waited > 5000 {
                panic!("Portal failed to register on D-Bus after 5s. svc={}", svc);
            }
        }
    }

    /// The portal's stderr, read while it is still running.
    pub fn log(&self) -> String {
        std::fs::read_to_string(&self.log_path).unwrap_or_default()
    }

    #[allow(dead_code)]
    pub fn dispose(self) {}
}

impl Drop for PortalGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_file(&self.log_path);
    }
}

// ---------------------------------------------------------------------------
// Test client — uses dbus-python via the python helper script
// ---------------------------------------------------------------------------

pub struct OpenResult { pub status: u32, pub uris: Vec<String> }

pub struct PortalClient {
    service_name: String,
    object_path: String,
}

impl PortalClient {
    pub fn new(service_name: &str, object_path: &str) -> Self {
        Self { service_name: service_name.to_string(), object_path: object_path.to_string() }
    }

    pub fn open_file(&self, multiple: bool, directory: bool) -> Result<OpenResult, String> {
        let multi_str = if multiple { "true" } else { "false" };
        let dir_str = if directory { "true" } else { "false" };

        // Wait for portal to be ready (handles race with D-Bus name registration)
        self._wait_for_portal()?;

        let script_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/dbus_call.py").to_string_lossy().into_owned();
        let output = Command::new("python3")
            .args([&script_path, "open_file", &self.service_name, &self.object_path, multi_str, dir_str])
            .output()
            .map_err(|e| format!("python3 failed: {}", e))?;

        if !output.status.success() {
            return Err(format!("dbus call failed: {}", String::from_utf8_lossy(&output.stderr)));
        }

        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !stdout.starts_with("STATUS:") {
            return Err(format!("unexpected output: {}", stdout));
        }

        let rest = &stdout[7..]; // skip "STATUS:"
        let parts: Vec<&str> = rest.splitn(2, ' ').collect();
        let status: u32 = parts[0].parse::<u32>().map_err(|e| e.to_string())?;

        let uris = if status == 0 && parts.len() > 1 {
            parts[1][5..].to_string() // skip "URIS:"
                .split('|')
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect()
        } else {
            Vec::new()
        };

        Ok(OpenResult { status, uris })
    }

    pub fn configure_indexer(&self, respect_gitignore: bool, search_ignore: &str) -> Result<(), String> {
        self._wait_for_portal()?;
        let gi_str = if respect_gitignore { "true" } else { "false" };
        self._dbus_method("configure", &[&self.service_name, &self.object_path, gi_str, search_ignore])
    }

    pub fn update_index(&self, dirs: &[&str]) -> Result<(), String> {
        self._wait_for_portal()?;
        let mut args: Vec<String> = vec![self.service_name.clone(), self.object_path.clone()];
        for d in dirs { args.push(d.to_string()); }
        self._dbus_method("update", &args.iter().map(|s| s.as_str()).collect::<Vec<&str>>())
    }

    pub fn clear_index_queue(&self) -> Result<(), String> {
        self._wait_for_portal()?;
        self._dbus_method("clear_queue", &[&self.service_name, &self.object_path])
    }

    /// Like clear_index_queue(), but fails instead of blocking forever. Use for
    /// calls that could deadlock, so a regression fails the test in bounded time.
    pub fn clear_index_queue_timed(&self, timeout: Duration) -> Result<(), String> {
        self._wait_for_portal()?;
        self._dbus_method_timed("clear_queue", &[&self.service_name, &self.object_path], timeout)
    }

    /// Configure with a hard deadline, so a lock-ordering deadlock surfaces as a
    /// test failure rather than a hang.
    pub fn configure_indexer_timed(
        &self,
        respect_gitignore: bool,
        search_ignore: &str,
        timeout: Duration,
    ) -> Result<(), String> {
        self._wait_for_portal()?;
        let gi_str = if respect_gitignore { "true" } else { "false" };
        self._dbus_method_timed(
            "configure",
            &[&self.service_name, &self.object_path, gi_str, search_ignore],
            timeout,
        )
    }

    fn _wait_for_portal(&self) -> Result<(), String> {
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/dbus_call.py").to_string_lossy().into_owned();
        for wait_ms in [20, 50, 100, 100, 100, 100, 200, 200, 300] {
            let output = Command::new("python3")
                .args([&script, "_ping", &self.service_name])
                .output()
                .map_err(|e| format!("ping failed: {}", e))?;
            if output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "OK" {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(wait_ms));
        }
        Err(format!("Portal not ready after ~2s: service={}", self.service_name))
    }

    /// _dbus_method with a wall-clock deadline, so a lock-ordering deadlock
    /// fails the test instead of hanging it.
    ///
    /// The deadline is enforced in Rust rather than with `timeout(1)`: a call may
    /// legitimately take seconds while the indexer is busy, and distinguishing a
    /// real timeout from a slow-but-healthy portal needs the child's own output.
    fn _dbus_method_timed(&self, method: &str, args: &[&str], deadline: Duration) -> Result<(), String> {
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/dbus_call.py").to_string_lossy().into_owned();
        let mut cmd_args: Vec<String> = vec![script, method.to_string()];
        for a in args { cmd_args.push(a.to_string()); }

        let mut child = Command::new("python3")
            .args(&cmd_args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("python3 failed: {}", e))?;

        let start = std::time::Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if start.elapsed() > deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(format!(
                            "{} did not return within {:?} — portal is hung",
                            method, deadline
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => return Err(format!("{} wait failed: {}", method, e)),
            }
        };

        // Reap the pipes so the child can't block on a full buffer.
        let stdout = child.stdout.map(|mut s| { let mut v = String::new();
            use std::io::Read; let _ = s.read_to_string(&mut v); v }).unwrap_or_default();
        let stderr = child.stderr.map(|mut s| { let mut v = String::new();
            use std::io::Read; let _ = s.read_to_string(&mut v); v }).unwrap_or_default();

        let stdout = stdout.trim();
        if !status.success() {
            return Err(format!("{} exited {:?}: {}", method, status.code(), stderr.trim()));
        }
        if stdout == "OK" { Ok(()) } else {
            Err(format!("{} returned: {} {}", method, stdout, stderr.trim()))
        }
    }

    fn _dbus_method(&self, method: &str, args: &[&str]) -> Result<(), String> {
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/dbus_call.py").to_string_lossy().into_owned();
        let mut cmd_args: Vec<String> = vec![script, method.to_string()];
        for a in args { cmd_args.push(a.to_string()); }

        let output = Command::new("python3")
            .args(&cmd_args)
            .output()
            .map_err(|e| format!("python3 failed: {}", e))?;

        if !output.status.success() {
            return Err(format!("{} failed: {}", method, String::from_utf8_lossy(&output.stderr)));
        }

        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if stdout == "OK" { Ok(()) } else {
            Err(format!("{} returned: {}", method, stdout))
        }
    }
}
