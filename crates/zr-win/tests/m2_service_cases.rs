//! M2 service-layer integration tests: real `CreateProcessW` command execution
//! and temp-script cleanup. Tests use hidden consoles (`show_console=false`)
//! and unique temp directories; they do not touch the user's Recycle Bin,
//! clipboard, registry or open windows.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use zr_win::shell::{cleanup_stale_temp_scripts, run_command};

fn unique_temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("zr-win-m2-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn wait_until(timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if pred() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn run_command_executes_single_line_in_requested_working_dir() {
    let dir = unique_temp_dir("single");
    let args = vec!["/c".to_string(), "cd>cwd.txt".to_string()];
    run_command("cmd.exe", &args, &dir, false, None).expect("spawn cmd");
    let output = dir.join("cwd.txt");
    assert!(
        wait_until(Duration::from_secs(10), || output.is_file()
            && std::fs::metadata(&output)
                .map(|m| m.len() > 0)
                .unwrap_or(false)),
        "command did not create cwd.txt"
    );
    let actual = std::fs::read_to_string(&output).expect("read cwd output");
    let actual = actual.trim().to_lowercase();
    let expected = dir.display().to_string().to_lowercase();
    assert_eq!(actual, expected);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn run_command_executes_multiline_temp_script_and_cleanup_waiter_removes_it() {
    let dir = unique_temp_dir("multi");
    let script_dir = dir.join("ZeroLaunch");
    std::fs::create_dir_all(&script_dir).expect("create ZeroLaunch temp dir");
    let script = script_dir.join("cmd-4242-9001.cmd");
    let content = "@echo off\r\necho line-a>multi.txt\r\necho line-b>>multi.txt\r\n";
    std::fs::write(&script, content).expect("write temp script");

    let args = vec!["/c".to_string(), format!("\"\"{}\"\"", script.display())];
    run_command("cmd.exe", &args, &dir, false, Some(&script)).expect("spawn multiline cmd");

    let output = dir.join("multi.txt");
    assert!(
        wait_until(Duration::from_secs(10), || output.is_file()
            && std::fs::metadata(&output)
                .map(|m| m.len() > 0)
                .unwrap_or(false)),
        "multiline script did not produce multi.txt"
    );
    let actual = std::fs::read_to_string(&output).expect("read multiline output");
    let lines: Vec<&str> = actual.lines().map(str::trim).collect();
    assert_eq!(lines, vec!["line-a", "line-b"]);

    assert!(
        wait_until(Duration::from_secs(10), || !script.exists()),
        "temp script was not removed after child exit: {}",
        script.display()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cleanup_stale_temp_scripts_removes_only_cmd_scripts() {
    let root = unique_temp_dir("stale");
    let dir = root.join("ZeroLaunch");
    std::fs::create_dir_all(&dir).expect("create ZeroLaunch dir");
    std::fs::write(dir.join("cmd-1-1.cmd"), b"@echo off\r\n").expect("write 1");
    std::fs::write(dir.join("cmd-2-3.CMD"), b"@echo off\r\n").expect("write 2");
    std::fs::write(dir.join("notes.txt"), b"keep").expect("write notes");
    std::fs::write(dir.join("other.cmd"), b"keep").expect("write other");

    assert_eq!(cleanup_stale_temp_scripts(&root), 2);
    assert!(!dir.join("cmd-1-1.cmd").exists());
    assert!(!dir.join("cmd-2-3.CMD").exists());
    assert!(dir.join("notes.txt").is_file());
    assert!(dir.join("other.cmd").is_file());
    // Missing directory is a clean no-op.
    assert_eq!(cleanup_stale_temp_scripts(&root.join("missing")), 0);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn user_file_with_temp_script_shape_is_not_deleted_when_not_explicit() {
    let dir = unique_temp_dir("user-shape");
    let script_dir = dir.join("ZeroLaunch");
    std::fs::create_dir_all(&script_dir).expect("create ZeroLaunch temp dir");
    // Same pid-seq shape as the old arg heuristic; it belongs to the user and
    // is passed as a normal command argument, with no explicit temp script.
    let script = script_dir.join("cmd-4242-9002.cmd");
    let content = "@echo off\r\necho ran>ran.txt\r\n";
    std::fs::write(&script, content).expect("write user script");
    let args = vec!["/c".to_string(), format!("\"\"{}\"\"", script.display())];
    run_command("cmd.exe", &args, &dir, false, None).expect("spawn user script");

    let output = dir.join("ran.txt");
    assert!(
        wait_until(Duration::from_secs(10), || output.is_file()),
        "user script did not run"
    );
    // Give the old heuristic's post-exit cleanup path time to run (the child
    // is a short cmd.exe and has exited by now).
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        script.is_file(),
        "user file was deleted even though temp_script was None: {}",
        script.display()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn run_command_rejects_missing_working_directory() {
    let dir = unique_temp_dir("missing-cwd");
    let missing = dir.join("does-not-exist");
    let args = vec!["/c".to_string(), "echo hi".to_string()];
    let err = run_command("cmd.exe", &args, &missing, false, None).expect_err("must fail");
    assert!(err.contains("CreateProcessW failed"), "unexpected: {err}");
    let _ = std::fs::remove_dir_all(&dir);
}
