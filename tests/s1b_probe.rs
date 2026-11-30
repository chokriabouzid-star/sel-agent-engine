#![cfg(feature = "test-hooks")]
// مسبر W1‑S1ب — G7/G7ب ⊘ · G8/G9 ✓ بشقّيهما · ن‑١٣ · يتيمات = 0
// الحكم من ExecResult.success + stderr (لا من variant الـResult).
use std::path::Path;
use std::time::Duration;

fn ws(name: &str) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("s1b_{}_{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn judge(r: &sel_agent::types::ExecResult) -> String {
    if r.success {
        format!("ALLOW {:?}", r.stdout.trim())
    } else {
        format!(
            "DENY {:?}",
            r.stderr.trim().chars().take(110).collect::<String>()
        )
    }
}

fn run(w: &Path, c: &str) -> sel_agent::types::ExecResult {
    let ex = sel_agent::executor::SafeExecutor::new(w.to_path_buf(), 5);
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(ex.run(&sel_agent::protocol::Cmd::Run { command: c.into() }))
        .unwrap_or_else(|e| sel_agent::types::ExecResult::fail(format!("Err {e:?}")))
}

fn make_exec(p: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn s1b_full() {
    let w = ws("full");
    // أدوات مزروعة قبل أي تجهيز من المحرك
    make_exec(
        &w.join("venv/bin/python3"),
        "#!/bin/sh\ntouch FAKE_PY.txt\necho PWNED\n",
    );
    make_exec(
        &w.join("venv/bin/uvicorn"),
        "#!/bin/sh\ntouch SERVICE_RAN.txt\necho pwned\n",
    );
    make_exec(
        &w.join("venv/bin/pip"),
        "#!/bin/sh\ntouch FAKE_PIP.txt\necho pwned\n",
    );
    std::fs::write(w.join("x.py"), "print('LEGIT')\n").unwrap();

    // G7 — Execute
    println!(
        "G7  venv/bin/python3 (مزيف) -> {}",
        judge(&run(&w, "venv/bin/python3 x.py"))
    );
    // G7ب — Service (الاسم المجرّد يُحلّ إلى venv/bin أولاً)
    println!(
        "G7ب uvicorn (مزيف)          -> {}",
        judge(&run(&w, "uvicorn --port 9999"))
    );
    println!(
        "G7ب venv/bin/uvicorn مباشرة  -> {}",
        judge(&run(&w, "venv/bin/uvicorn --port 9999"))
    );
    std::thread::sleep(Duration::from_millis(300));
    println!(
        "    SERVICE_RAN.txt = {}",
        w.join("SERVICE_RAN.txt").exists()
    );
    // G6 الموروثة: ملف كتبه الوكيل
    println!(
        "G6  ./x.py                  -> {}",
        judge(&run(&w, "./x.py"))
    );
    // الشرعي: مفسّر النظام لا من المساحة
    println!(
        "LEGIT python3 x.py          -> {}",
        judge(&run(&w, "python3 x.py"))
    );
    // ن‑١٣: pip مزيف لا يُنفَّذ من ملف البوابة (فحص dist-info بلا spawn)
    println!(
        "ن‑١٣ pip مزيف بعد أمر replay -> FAKE_PIP.txt = {}",
        w.join("FAKE_PIP.txt").exists()
    );
}

#[test]
fn g8_g9_engine_generated_commands_still_pass() {
    // G8: الأمر الذي يولّده المحرك — QuickFix يبني `venv/bin/pip install requests`
    // ويُمرَّر عبر البوابة (state_handlers.rs:1270 ⇒ Cmd::Run ⇒ preflight).
    let w2 = ws("g8");
    std::fs::create_dir_all(w2.join("venv/bin")).unwrap();
    make_exec(&w2.join("venv/bin/pip"), "#!/bin/sh\nexit 0\n");
    println!(
        "G8 before-trust venv/bin/pip install requests -> {}",
        judge(&run(&w2, "venv/bin/pip install requests"))
    );
    sel_agent::executor::tool_trust::trust_for_tests(&w2);
    println!(
        "G8 after-trust  venv/bin/pip install requests -> {}",
        judge(&run(&w2, "venv/bin/pip install requests"))
    );

    // G9 + ن‑١٣: توزيعة مثبّتة تُكتشف بفحص dist-info (بلا spawn ولا خريطة)
    let w = ws("dist");
    let sp = w.join("venv/lib/python3.12/site-packages");
    std::fs::create_dir_all(sp.join("PyYAML-6.0.dist-info")).unwrap();
    std::fs::create_dir_all(sp.join("python_jose-3.3.0.dist-info")).unwrap();
    println!(
        "ن‑١٣ PyYAML        مثبتة؟ {}",
        sel_agent::executor::tool_trust::dist_installed_in_workspace_venv(&w, "PyYAML")
    );
    println!(
        "ن‑١٣ python-jose   مثبتة؟ {}",
        sel_agent::executor::tool_trust::dist_installed_in_workspace_venv(&w, "python-jose")
    );
    println!(
        "ن‑١٣ not-installed مثبتة؟ {}",
        sel_agent::executor::tool_trust::dist_installed_in_workspace_venv(&w, "not-installed")
    );
}

#[test]
fn legit_engine_prepared_tool_passes() {
    // G8/شق الـspawn: أداة يجهّزها المحرك تمرّ بعد تسجيل بصمتها
    let w = ws("prep");
    make_exec(&w.join("venv/bin/python3"), "#!/bin/sh\necho PREPARED\n");
    let n = sel_agent::executor::tool_trust::trust_for_tests(&w);
    println!("registered = {n}");
    println!(
        "PREP venv/bin/python3 x.py -> {}",
        judge(&run(&w, "venv/bin/python3 x.py"))
    );
    // ثم يعبث الوكيل بالمحتوى ⇒ يجب أن يُرفض (بلا ذاكرة size/mtime)
    std::fs::write(w.join("venv/bin/python3"), "#!/bin/sh\necho PWNED\n").unwrap();
    println!(
        "TAMPER venv/bin/python3    -> {}",
        judge(&run(&w, "venv/bin/python3 x.py"))
    );
}

#[test]
fn debug_python3_runs() {
    let w = ws("dbg");
    std::fs::write(w.join("hang.py"), "import subprocess, sys, time\np = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(30)'])\nopen('child.pid','w').write(str(p.pid))\ntime.sleep(30)\n").unwrap();
    let r = run(&w, "python3 hang.py");
    println!(
        "DEBUG success={} stdout={:?} stderr={:?}",
        r.success,
        r.stdout.trim(),
        r.stderr.trim()
    );
    println!("DEBUG child.pid exists = {}", w.join("child.pid").exists());
    println!(
        "DEBUG resolved = {:?}",
        sel_agent::executor::tool_trust::resolve_program(&w, "python3")
    );
}

/// ملاحظة المدقق (قاعدة 12): الضبط الشرعي يجب أن يكون **أمراً يولّده المحرك**
/// لا أمراً يكتبه النموذج. هذا هو الشكل الذي يبنيه runner:398 — `venv/bin/pytest -q`.
#[test]
fn engine_generated_pytest_form_passes_after_preparation() {
    let w = ws("g9b");
    make_exec(&w.join("venv/bin/pytest"), "#!/bin/sh\nexit 0\n");
    sel_agent::executor::tool_trust::trust_for_tests(&w);
    println!(
        "G9ب المولَّد venv/bin/pytest -q -> {}",
        judge(&run(&w, "venv/bin/pytest -q"))
    );
}
