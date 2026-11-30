#![cfg(feature = "test-hooks")]
//! S1ب v3 — الثوابت التي فرضتها المراجعة (م‑1، م‑2، §7‑97، §7‑98، §7‑99).
//! كل حكم هنا من قياس فعلي، وكل «رفض» يُثبت أن التركيبة ليست جوفاء.

use sel_agent::executor::tool_trust as tt;
use std::path::{Path, PathBuf};

/// حالة الثقة عالمية (ذاكرة + متغيّر بيئة) ⇒ الاختبارات التي تمسّها تتسلسل.
static TT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn tt_guard() -> std::sync::MutexGuard<'static, ()> {
    TT_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn fresh(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("sel_v3_{}_{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn write_tool(root: &Path, rel: &str, body: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, body).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut m = std::fs::metadata(&p).unwrap().permissions();
    m.set_mode(0o755);
    std::fs::set_permissions(&p, m).unwrap();
}

/// §7‑98: كاش داخل المساحة ⇒ **رفض (Err)** لا انهيار.
#[test]
fn cache_inside_workspace_is_rejected_not_panicked() {
    let ws = fresh("cache_inside");
    std::fs::create_dir_all(ws.join("venv/bin")).unwrap();
    let r = tt::assert_cache_outside_workspace(&ws.join("venv"), &ws);
    println!("REJECT cache-inside -> {:?}", r);
    assert!(r.is_err(), "كاش داخل المساحة يجب أن يُرفض");
    let ok = tt::assert_cache_outside_workspace(Path::new("/var/cache/sel"), &ws);
    println!("ALLOW  cache-outside -> {:?}", ok);
    assert!(ok.is_ok(), "كاش خارج المساحة يجب أن يُقبل (ضبط موجب)");
}

/// م‑1: لا ثقة بمحتوى المساحة. أداة موجودة في المساحة ومختلفة عن المصدر ⇒ لا تُوثَّق.
#[test]
fn trust_requires_engine_source_match() {
    let _g = tt_guard();
    let ws = fresh("m1_ws");
    let src = fresh("m1_src");
    write_tool(&ws, "venv/bin/python3", "#!/bin/sh\necho FAKE\n");
    write_tool(&src, "bin/python3", "#!/bin/sh\necho REAL\n");

    tt::reset_for_tests();
    let r = tt::trust_only_if_matches_source(&ws, &src);
    println!("MISMATCH trust -> {:?}", r);
    assert!(r.is_err(), "أداة لا تطابق مصدر المحرك يجب أن تُرفض");
    assert!(
        tt::verify(&ws.join("venv/bin/python3")).is_err(),
        "ولا يجوز أن تصير موثوقة بالطريق الخلفي"
    );

    // ضبط موجب: مطابقة تامة ⇒ تُوثَّق ويُمرّ الفحص
    write_tool(&ws, "venv/bin/python3", "#!/bin/sh\necho REAL\n");
    let ok = tt::trust_only_if_matches_source(&ws, &src);
    println!("MATCH    trust -> {:?}", ok);
    assert!(ok.is_ok(), "أداة مطابقة للمصدر يجب أن تُوثَّق");
    assert!(tt::verify(&ws.join("venv/bin/python3")).is_ok());
}

/// م‑1 (تكملة): `refresh_trusted` لا يُضيف مسارًا جديدًا — فقط يحدّث المعروف.
#[test]
fn refresh_does_not_add_new_paths() {
    let _g = tt_guard();
    let ws = fresh("refresh");
    write_tool(&ws, "venv/bin/python3", "#!/bin/sh\necho A\n");
    tt::reset_for_tests();
    let before = tt::trusted_count();
    let n = tt::refresh_trusted(&ws);
    println!(
        "REFRESH added={n} trusted_before={before} trusted_after={}",
        tt::trusted_count()
    );
    assert_eq!(n, 0, "التحديث لا يجوز أن يوثّق مسارًا غير معروف");
    assert_eq!(tt::trusted_count(), before);
}

/// §7‑97 + §24: نظافة العلم. البوابة **ليست جوفاء**: كل قاعدة لها ضبط موجب وسالب.
fn offender_in_src(file: &str, line: &str) -> Option<&'static str> {
    // البوابة تخصّ `src/` وحده: `tests/` مسموح لها بالاستدعاء (§7‑97).
    let in_src = file.contains("/src/") || file.starts_with("src/") || file.starts_with("./src/");
    if !in_src || line.trim_start().starts_with("//") || line.trim_start().starts_with("///") {
        return None;
    }
    let declares = file.ends_with("tool_trust.rs") && line.contains("fn trust_for_tests");
    if line.contains("trust_for_tests(") && !declares {
        return Some("trust_for_tests called from src");
    }
    if line.contains("feature = \"test-hooks\"")
        && !file.ends_with("tool_trust.rs")
        && !file.ends_with("v3_invariants.rs")
    {
        return Some("test-hooks cfg outside its declaration site");
    }
    None
}

/// م‑1 كقاعدة بنيوية لا كاسم ملف: توثيق كامل ممنوع (أ) داخل فرع فشل `verify`،
/// (ب) بلا وسم `SANCTIONED(creation)` في السطرين السابقين.
fn trust_call_violation(prev: &[&str], file: &str, line: &str) -> Option<&'static str> {
    if !line.contains("trust_workspace_toolchain(") || line.trim_start().starts_with("//") {
        return None;
    }
    if file.ends_with("tool_trust.rs") {
        return None; // تصريح الدالة
    }
    if prev.iter().any(|p| p.contains(".is_err()")) {
        return Some("م‑1: full trust inside a verify-failure branch");
    }
    if !prev.iter().any(|p| p.contains("SANCTIONED(creation)")) {
        return Some("full trust without SANCTIONED(creation) marker");
    }
    None
}

#[test]
fn test_hooks_hygiene() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let cargo = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    assert!(cargo.contains("default = []"), "العلم يجب ألا يكون افتراضيًا");
    assert!(
        cargo.contains("test-hooks = []"),
        "العلم يجب أن يُصرَّح بلا تبعيات"
    );

    // ضبط موجب/سالب للقاعدة الأولى
    let pos = offender_in_src("src/executor/x.rs", "    tool_trust::trust_for_tests(&w);");
    let neg = offender_in_src(
        "src/executor/tool_trust.rs",
        "pub fn trust_for_tests(ws: &Path) {",
    );
    let neg_tests = offender_in_src("tests/s1b_probe.rs", "    tt::trust_for_tests(&w);");
    println!("CONTROL hook pos={pos:?} neg={neg:?} neg_tests={neg_tests:?}");
    assert!(pos.is_some(), "البوابة جوفاء: لم تكشف خرقًا اصطناعيًا");
    assert!(neg.is_none(), "ضبط سالب: تصريح الدالة نفسه ليس خرقًا");
    assert!(neg_tests.is_none(), "الاختبارات مسموح لها بالاستدعاء");

    // ضبط موجب/سالب لقاعدة م‑1
    let bad = trust_call_violation(
        &["if verify(&p).is_err() {"],
        "src/x.rs",
        "    trust_workspace_toolchain(w);",
    );
    let ok_marked = trust_call_violation(
        &["// SANCTIONED(creation): engine created the venv", ""],
        "src/x.rs",
        "    trust_workspace_toolchain(w);",
    );
    let unmarked = trust_call_violation(
        &["let _ = run(pip);"],
        "src/x.rs",
        "    trust_workspace_toolchain(w);",
    );
    println!("CONTROL m1 pos={bad:?} neg={ok_marked:?} unmarked={unmarked:?}");
    assert!(bad.is_some(), "البوابة جوفاء: لم تكشف نمط م‑1");
    assert!(ok_marked.is_none(), "الوسم المشروع يجب أن يُمرَّر");
    assert!(unmarked.is_some(), "توثيق كامل بلا وسم يجب أن يُرفض");

    let mut offenders: Vec<String> = vec![];
    let mut full_trust_sites = 0usize;
    for entry in walk(root.join("src")) {
        let f = entry.to_string_lossy().to_string();
        let text = std::fs::read_to_string(&entry).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            if let Some(why) = offender_in_src(&f, line) {
                offenders.push(format!("{}:{} {why}", entry.display(), i + 1));
            }
            let lo = i.saturating_sub(2);
            if let Some(why) = trust_call_violation(&lines[lo..i], &f, line) {
                offenders.push(format!("{}:{} {why}", entry.display(), i + 1));
            }
            if line.contains("trust_workspace_toolchain(") && !f.ends_with("tool_trust.rs") {
                full_trust_sites += 1;
            }
        }
    }
    println!("HYGIENE full_trust_sites={full_trust_sites} offenders={offenders:?}");
    // عدد مواقع الثقة الأولى: يُقرأ من مكان واحد (قاعدة 13)
    assert_eq!(
        full_trust_sites, 3,
        "مواقع الثقة الأولى تغيّرت بلا تحديث العدد المعلن"
    );
    assert!(offenders.is_empty(), "خرق نظافة العلم: {offenders:?}");
}

fn walk(dir: PathBuf) -> Vec<PathBuf> {
    let mut out = vec![];
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(p));
        } else if p.extension().map(|x| x == "rs").unwrap_or(false) {
            out.push(p);
        }
    }
    out
}

/// م‑6: الثقة تعبر إعادة التشغيل من مخزن يملكه المحرك **خارج** المساحة،
/// ولا تُرقّى إن تغيّر الملف.
#[test]
fn trust_survives_restart_from_engine_store() {
    let _g = tt_guard();
    let ws = fresh("m6_ws");
    let store = fresh("m6_store"); // خارج المساحة
    write_tool(&ws, "venv/bin/python3", "#!/bin/sh\necho V1\n");

    std::env::set_var("SEL_TRUST_STORE", store.join("trust.tsv"));
    tt::reset_for_tests();
    assert!(
        tt::trust(&ws.join("venv/bin/python3")).is_some(),
        "التسجيل الأول يجب أن ينجح"
    );

    // «إعادة تشغيل»: الذاكرة تُفرَّغ، القرص يبقى
    tt::reset_for_tests();
    assert!(
        tt::verify(&ws.join("venv/bin/python3")).is_err(),
        "بدون تحميل: لا ثقة (fail-closed)"
    );
    let promoted = tt::load_engine_store(&ws);
    println!("RESTART promoted={promoted}");
    assert_eq!(promoted, 1, "مدخل واحد يجب أن يُرقّى من المخزن");
    assert!(
        tt::verify(&ws.join("venv/bin/python3")).is_ok(),
        "بعد التحميل: الثقة قائمة"
    );

    // تعديل الملف ⇒ لا ثقة، ولا يُرقّى عند إعادة التحميل
    std::fs::write(ws.join("venv/bin/python3"), "#!/bin/sh\necho EVIL\n").unwrap();
    tt::reset_for_tests();
    let promoted2 = tt::load_engine_store(&ws);
    println!("RESTART-after-tamper promoted={promoted2}");
    assert_eq!(promoted2, 0, "مدخل لا يطابق بصمته الحيّة لا يُرقّى");
    assert!(tt::verify(&ws.join("venv/bin/python3")).is_err());
    std::env::remove_var("SEL_TRUST_STORE");
}

/// م‑6/م‑1: مخزن **داخل** المساحة قابل للتزوير ⇒ يُتجاهل كليًّا.
#[test]
fn store_inside_workspace_is_ignored() {
    let _g = tt_guard();
    let ws = fresh("m6_inside");
    write_tool(&ws, "venv/bin/python3", "#!/bin/sh\necho FAKE\n");
    // الوكيل يزوّر سجلًا يطابق بصمة أداته
    let forged = ws.join(".sel_trust.tsv");
    let fp = tt::fingerprint(&ws.join("venv/bin/python3")).unwrap();
    std::fs::write(
        &forged,
        format!("{}\t{}\n", ws.join("venv/bin/python3").display(), fp),
    )
    .unwrap();
    std::env::set_var("SEL_TRUST_STORE", &forged);

    tt::reset_for_tests();
    let inside = tt::store_inside_workspace(&ws);
    let promoted = tt::load_engine_store(&ws);
    println!("FORGED inside={inside} promoted={promoted}");
    assert!(inside, "المخزن داخل المساحة يجب أن يُكتشف");
    assert_eq!(promoted, 0, "لا يُرقّى أي مدخل من مخزن يملكه الوكيل");
    assert!(
        tt::verify(&ws.join("venv/bin/python3")).is_err(),
        "الأداة تبقى غير موثوقة"
    );
    std::env::remove_var("SEL_TRUST_STORE");
}
