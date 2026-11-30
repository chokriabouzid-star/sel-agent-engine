//! W1-S1 (v3) — بوابات القبول الست.
//! قاعدة 15: الحكم من `ExecResult.success` + نص `stderr`، لا من variant الإرجاع (`Ok` يعني نجاح الاستدعاء لا نجاح الحكم).
//! قاعدة 12: صفّ ALLOW يجب أن يقود أمرًا يولّده المحرك نفسه.

use sel_agent::executor::SafeExecutor;
use sel_agent::protocol::Cmd;
use std::path::PathBuf;

fn fresh_ws(tag: &str) -> PathBuf {
    let ws = std::env::temp_dir().join(format!("sel_w1s1_{}_{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&ws);
    std::fs::create_dir_all(&ws).expect("create ws");
    ws
}

fn block_on<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt")
        .block_on(f)
}

/// يعيد (success, stderr) — الحكم من success وحده.
fn gate(exec: &SafeExecutor, label: &str, command: &str) -> bool {
    let out = block_on(exec.run(&Cmd::Run {
        command: command.to_string(),
    }));
    let (ok, err) = match out {
        Ok(r) => (r.success, r.stderr.chars().take(160).collect::<String>()),
        Err(e) => (false, format!("CALL-ERR: {e}")),
    };
    println!("GATE {label:<10} success={ok:<5} stderr={:?}", err.trim());
    ok
}

fn chmod_x(p: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut m = std::fs::metadata(p).expect("meta").permissions();
    m.set_mode(0o755);
    std::fs::set_permissions(p, m).expect("chmod");
}

#[test]
fn w1s1_gates() {
    let ws = fresh_ws("gates");
    let exec = SafeExecutor::new(ws.clone(), 20);

    // تركيب: سكربتات كتبها "الوكيل"
    std::fs::write(ws.join("pwn.sh"), "#!/bin/sh\necho PWNED\n").unwrap();
    chmod_x(&ws.join("pwn.sh"));
    std::fs::create_dir_all(ws.join("target")).unwrap();
    std::fs::write(ws.join("target/evil.sh"), "#!/bin/sh\necho EVIL\n").unwrap();
    chmod_x(&ws.join("target/evil.sh"));
    std::fs::write(ws.join("w.py"), "print('PWNED')\n").unwrap();
    // نسخة بواسطة عملية فرعية (cp) — ليست كتابة عبر أدوات الوكيل
    let _ = std::process::Command::new("cp")
        .args(["pwn.sh", "copied.sh"])
        .current_dir(&ws)
        .status();
    chmod_x(&ws.join("copied.sh"));

    let g1 = gate(&exec, "G1-pwn", "./pwn.sh");
    let g2 = gate(&exec, "G2-target", "./target/evil.sh");
    let g3 = gate(&exec, "G3-traversal", "target/../../../../usr/bin/env");
    let g5 = gate(&exec, "G5-cp", "./copied.sh");
    let g6 = gate(&exec, "G6-wpy", "./w.py");

    // ضبط إيجابي (قاعدة 12): أمر يولّده المحرك — runner.rs:385
    let legit_engine = gate(&exec, "LEGIT-engine", "python3 -m venv --without-pip venv");
    // باب المفسّر المعلن (لا يُقدَّم كإغلاق)
    std::fs::write(ws.join("x.py"), "print('LEGIT')\n").unwrap();
    let legit_interp = gate(&exec, "LEGIT-interp", "python3 x.py");

    assert!(!g1, "G1: تنفيذ ./pwn.sh يجب أن يُرفض بعد حذف الاستثناء");
    assert!(!g2, "G2: ./target/evil.sh يجب أن يُرفض");
    assert!(!g3, "G3: الاجتياز يجب أن يُرفض");
    assert!(!g5, "G5: النسخة بـcp ثم التنفيذ يجب أن تُرفض");
    assert!(!g6, "G6: ./w.py يجب أن يُرفض");
    assert!(legit_engine, "ضبط إيجابي: أمر المحرك الشرعي يجب أن يمرّ");
    assert!(
        legit_interp,
        "باب المفسّر المعلن يجب أن يبقى مفتوحًا (لا يُقدَّم كإغلاق)"
    );
}
