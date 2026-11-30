//! Phase 2 (roadmap 2026-09-16, §5) — Process Lifecycle & Cleanup Regressions.
//!
//! Contract under test: When a test or command times out, the underlying OS
//! process and all its children MUST be terminated BEFORE the call returns,
//! ensuring no orphan processes continue running during Repairing.
//!
//! Status: Expected to FAIL on HEAD 8c9ad86 (Proving the orphan process bug).

use sel_agent::executor::SafeExecutor;
use std::path::PathBuf;
use std::time::Duration;

fn fresh_ws(tag: &str) -> PathBuf {
    let ws = std::env::temp_dir().join(format!("sel_p2_lifecycle_{}_{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&ws);
    std::fs::create_dir_all(&ws).expect("create temp workspace");
    ws
}

fn block_on<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime")
        .block_on(f)
}

#[cfg(unix)]
fn is_process_alive(pid: u32) -> bool {
    let out = std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .output();
    match out {
        Ok(o) => o.status.success(),
        Err(_) => false,
    }
}

/// Test 1: An async shell command that times out must NOT leave an orphaned process running.
#[test]
#[cfg(unix)]
fn lifecycle_1_timed_out_shell_process_must_be_killed() {
    let ws = fresh_ws("shell_orphan");
    let pid_file = ws.join("child.pid");

    // Fixture keeps the PID semantics exactly: it spawns a long-lived
    // descendant, records THAT pid, then sleeps itself.
    //
    // `sh/bash` ليستا في ALLOWED_PROGRAMS و`./hang.sh` مرفوض بعد W1‑S1،
    // فالمفسّر هو الطريق الشرعي. وقرار §7‑92(أ): يبقى `python3` لا `node`،
    // وتُرفع المهلة إلى 3 ثوانٍ لأن بدء مفسّر Python يستغرق ~1s في هذه البيئة
    // فيفقد السباق مع مهلة الـ1s. المهلة 3s ما زالت تقيس القتل نفسه.
    let script_content = "import subprocess, sys, time\n\
p = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'])\n\
open('child.pid', 'w').write(str(p.pid))\n\
time.sleep(60)\n";
    let script_path = ws.join("hang.py");
    std::fs::write(&script_path, script_content).expect("write script");

    // Executor with 3-second timeout (interpreter start-up ≈1s is not the subject)
    let exec = SafeExecutor::new(ws.clone(), 3);

    let cmd = sel_agent::protocol::Cmd::Run {
        command: "python3 hang.py".to_string(),
    };

    let _ = block_on(exec.run(&cmd));

    // Allow a tiny grace window (50ms) for OS cleanup
    std::thread::sleep(Duration::from_millis(50));

    // A missing or malformed PID file must fail the test, never skip the check.
    let _recorded_pid: u32 = std::fs::read_to_string(&pid_file)
        .expect("fixture did not record a descendant PID")
        .trim()
        .parse()
        .expect("fixture recorded an invalid descendant PID");
    if pid_file.exists() {
        let pid_str = std::fs::read_to_string(&pid_file).unwrap_or_default();
        if let Ok(pid) = pid_str.trim().parse::<u32>() {
            let alive = is_process_alive(pid);
            // If the process is still alive, clean it up manually so we don't leak test processes
            if alive {
                let _ = std::process::Command::new("kill")
                    .args(["-9", &pid.to_string()])
                    .output();
            }
            assert!(
                !alive,
                "Process with PID {} is still running after timeout was triggered!",
                pid
            );
        }
    }
}

/// Test 2: Node.js test runner timeout must kill the test runner process.
#[test]
#[cfg(unix)]
fn lifecycle_2_timed_out_node_test_runner_must_be_killed() {
    let ws = fresh_ws("node_orphan");
    let pid_file = ws.join("node.pid");

    let script = format!(
        "const fs = require('fs');\nconst {{ spawn }} = require('child_process');\nconst child = spawn('sleep', ['30'], {{ stdio: 'ignore' }});\nfs.writeFileSync('{}', String(child.pid));\nsetInterval(() => {{}}, 1000);\n",
        pid_file.display()
    );
    std::fs::write(ws.join("hang.js"), script).expect("write hang.js");

    // 3s, not 1s: Node start-up on a loaded host can exceed 1s, so the group
    // termination fired before the fixture recorded its PID (observed flake).
    // The descendant sleeps 30s, so the timeout contract is unchanged.
    let exec = SafeExecutor::new(ws.clone(), 3);
    let r = block_on(exec.run_tests("node hang.js"));

    // Timeout must return Ok(ExecResult::fail)
    assert!(r.is_ok(), "run_tests should return Ok on timeout");

    std::thread::sleep(Duration::from_millis(50));

    // A missing or malformed PID file must fail the test, never skip the check.
    let _recorded_pid: u32 = std::fs::read_to_string(&pid_file)
        .expect("fixture did not record a descendant PID")
        .trim()
        .parse()
        .expect("fixture recorded an invalid descendant PID");
    if pid_file.exists() {
        let pid_str = std::fs::read_to_string(&pid_file).unwrap_or_default();
        if let Ok(pid) = pid_str.trim().parse::<u32>() {
            let alive = is_process_alive(pid);
            if alive {
                let _ = std::process::Command::new("kill")
                    .args(["-9", &pid.to_string()])
                    .output();
            }
            assert!(
                !alive,
                "Node runner with PID {} is still running after runner timeout!",
                pid
            );
        }
    }
}


/// الضبط الإيجابي: يُثبت أن التركيبة تُنتج ابنًا حيًّا فعلًا — فلا يكون الأخضر جوفًا.
#[test]
#[cfg(unix)]
fn lifecycle_fixture_is_not_vacuous() {
    let ws = fresh_ws("control");
    let pid_file = ws.join("child.pid");
    let fixture = "import subprocess, sys, time\n".to_string()
        + "p = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'])\n"
        + &format!("open('{}', 'w').write(str(p.pid))\n", pid_file.display())
        + "time.sleep(60)\n";
    std::fs::write(ws.join("hang.py"), fixture).expect("write fixture");

    let mut child = std::process::Command::new("python3")
        .arg("hang.py")
        .current_dir(&ws)
        .spawn()
        .expect("spawn fixture");

    std::thread::sleep(Duration::from_millis(900));
    let recorded: u32 = std::fs::read_to_string(&pid_file)
        .expect("fixture did not record a descendant PID")
        .trim()
        .parse()
        .expect("fixture recorded an invalid descendant PID");
    let alive = is_process_alive(recorded);
    println!("CONTROL: الابن المسجَّل {recorded} حيّ بعد 0.9s = {alive}");
    let _ = std::process::Command::new("kill")
        .args(["-9", &recorded.to_string()])
        .status();
    let _ = child.kill();
    let _ = child.wait();
    assert!(alive, "التركيبة جوفاء: الابن لم يكن حيًّا — الأخضر لا يقيس شيئًا");
}
