#![cfg(feature = "test-hooks")]
//! إذن العمل رقم 2 — ثوابت م‑3 (sha2) و م‑7 (persist لا يكتب داخل مساحة).
//! كل حكم بقياس فعلي، ولكل رفض ضبط موجب.

use sel_agent::executor::tool_trust as tt;
use std::path::{Path, PathBuf};

static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn guard() -> std::sync::MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn fresh(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("sel_p2_{}_{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn write_tool(root: &Path, rel: &str, body: &str) -> PathBuf {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, body).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut m = std::fs::metadata(&p).unwrap().permissions();
    m.set_mode(0o755);
    std::fs::set_permissions(&p, m).unwrap();
    p
}

/// م‑3: المجزّئ من `sha2` — مُقاسًا ضد **مرجع خارجي** (`sha256sum`)، لا ضد نفسه.
#[test]
fn sha2_matches_external_oracle() {
    let _g = guard();
    let ws = fresh("m3");
    let mut ok = 0;
    for (i, body) in [
        "",
        "abc",
        "The quick brown fox jumps over the lazy dog",
        "بايتات عربية\nوسطر ثانٍ\n",
    ]
    .iter()
    .enumerate()
    {
        let f = ws.join(format!("f{i}.bin"));
        std::fs::write(&f, body).unwrap();
        let mine = tt::fingerprint(&f).expect("fingerprint");
        let mine = mine
            .trim_start_matches("h=")
            .split('|')
            .next()
            .unwrap()
            .to_string();
        let out = std::process::Command::new("sha256sum")
            .arg(&f)
            .output()
            .expect("sha256sum present");
        let theirs = String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .next()
            .unwrap()
            .to_string();
        println!("ORACLE #{i} len={} mine={mine} theirs={theirs}", body.len());
        assert_eq!(mine, theirs, "sha2 vs sha256sum mismatch on case {i}");
        ok += 1;
    }
    assert_eq!(ok, 4);
    // البوابة البنيوية: لا تنفيذ يدوي متبقٍّ في الشجرة
    let src = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/executor/tool_trust.rs"),
    )
    .unwrap();
    let hand_rolled = src.contains("const K: [u32; 64]") || src.contains("0x6a09e667");
    println!("HAND-ROLLED PRESENT = {hand_rolled} (يجب false)");
    assert!(!hand_rolled, "بقي تنفيذ SHA‑256 يدوي في الشجرة");
    assert!(src.contains("sha2::"), "sha2 غير مستخدم");
}

/// م‑7: لا كتابة في مخزن داخل مساحة يعرفها المحرك — والضبط الموجب: خارجه يُكتب.
#[test]
fn persist_refuses_store_inside_workspace() {
    let _g = guard();
    // (1) المخزن **داخل** المساحة
    let ws = fresh("m7_inside");
    let tool = write_tool(&ws, "venv/bin/python3", "#!/bin/sh\necho A\n");
    let store = ws.join("trust.tsv");
    std::env::set_var("SEL_TRUST_STORE", &store);
    tt::reset_for_tests();
    tt::load_engine_store(&ws); // المحرك يعرف مساحته الآن
    let inside = tt::store_inside_known_workspace();
    let _ = tt::trust(&tool);
    let wrote_inside =
        store.exists() && std::fs::metadata(&store).map(|m| m.len()).unwrap_or(0) > 0;
    println!("م‑7 inside={inside} wrote_inside={wrote_inside} (يجب true/false)");
    assert!(inside, "يجب أن يُكتشف أن المخزن داخل مساحة معروفة");
    assert!(!wrote_inside, "م‑7: لا يجوز أن يُكتب في مخزن داخل المساحة");

    // (2) الضبط الموجب: مخزن **خارج** المساحة ⇒ الكتابة تحدث
    let outside_dir = fresh("m7_outside");
    let store2 = outside_dir.join("trust.tsv");
    std::env::set_var("SEL_TRUST_STORE", &store2);
    tt::reset_for_tests();
    tt::load_engine_store(&ws);
    let inside2 = tt::store_inside_known_workspace();
    let _ = tt::trust(&tool);
    let wrote_outside =
        store2.exists() && std::fs::metadata(&store2).map(|m| m.len()).unwrap_or(0) > 0;
    println!("م‑7 outside inside={inside2} wrote_outside={wrote_outside} (يجب false/true)");
    assert!(!inside2, "مخزن خارج المساحة لا يُعدّ داخلها");
    assert!(
        wrote_outside,
        "الضبط الموجب: الكتابة خارج المساحة يجب أن تحدث"
    );

    // (3) والتحميل يظل يعمل خارج المساحة (م‑6 لم يُكسر)
    tt::reset_for_tests();
    let promoted = tt::load_engine_store(&ws);
    println!("م‑6 after م‑7: promoted={promoted} (يجب 1)");
    assert_eq!(promoted, 1, "م‑7 يجب ألا يكسر عبور إعادة التشغيل");
    std::env::remove_var("SEL_TRUST_STORE");
}
