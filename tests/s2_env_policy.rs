#![cfg(feature = "test-hooks")]
//! W1‑S2 · أ‑01أ — معايير القبول A1–A3 على سياسة البيئة (`env_policy`).
//!
//! **المصمَّم:** `W1-S2_DESIGN_env_clear_v2.md` (`8bebbea8…`) — المسودة المجمّدة.
//! **الحكم من `ExecResult.success` + نصّ stdout، لا من `Result`** (قاعدة 15)، ولكل رفض ضبط موجب.
//!
//! | المعيار | ما يُثبته هنا |
//! |---|---|
//! | **A1** | 8 متغيّرات محرَّضة **لا تظهر** في الابن في **ثلاثة مسارات**: `run` · `service()` · المهلة/الإنهاء (ش‑1) |
//! | **A2** | المفاتيح المسموحة تصل **بالقيمة التي حسبها المحرك**، والأدوات الأربع تعمل بعد التنظيف |
//! | **A2ب (ش‑2)** | مفاتيح البنية تُقرأ **من بيئة المحرك فقط**: تظهر في صنف `Infra`، وتغيب في صنف `Agent` |
//! | **A3** | لا إنشاء عملية خارج السياسة — والجرد آلي لا يدوي |

use sel_agent::executor::core::SafeExecutor;
use sel_agent::executor::env_policy::{self, Class};
use sel_agent::executor::tool_trust as tt;
use sel_agent::protocol::Cmd;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// المتغيّرات الثمانية المحرَّضة (نفسها في كل المسارات).
const POISON: &[(&str, &str)] = &[
    ("SEL_API_KEY", "csk-poison-test-value"),
    ("SEL_TRUST_STORE", "/tmp/poison/trust.tsv"),
    ("LD_PRELOAD", "/tmp/poison/evil.so"),
    ("PYTHONPATH", "/tmp/poison/modules"),
    ("GIT_DIR", "/tmp/poison/gitdir"),
    ("AWS_SECRET_ACCESS_KEY", "AKIApoison"),
    ("GITHUB_TOKEN", "ghp_poison"),
    ("NODE_OPTIONS", "--require=/tmp/poison/hook.js"),
];

fn base_ws(tag: &str) -> (PathBuf, PathBuf) {
    let base = std::env::temp_dir().join(format!("sel_s2_{}_{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let ws = base.join("ws");
    let cache = base.join("cache");
    std::fs::create_dir_all(&ws).unwrap();
    (ws, cache)
}

fn write_exec(p: &Path, body: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut m = std::fs::metadata(p).unwrap().permissions();
    m.set_mode(0o755);
    std::fs::set_permissions(p, m).unwrap();
}

fn set_poison() {
    for (k, v) in POISON {
        std::env::set_var(k, v);
    }
}

fn clear_poison() {
    for (k, _) in POISON {
        std::env::remove_var(k);
    }
}

fn parse_env(text: &str) -> BTreeSet<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| l.split('=').next().unwrap_or("").to_string())
        .collect()
}

fn judge(where_: &str, keys: &BTreeSet<String>) -> Vec<String> {
    let mut leaks = Vec::new();
    for (k, _) in POISON {
        if keys.contains(*k) {
            leaks.push(format!("{where_}: تسرّب {k}"));
        }
    }
    println!(
        "{where_}: PATH_PRESENT={} HOME_PRESENT={} LEAKS={}",
        keys.contains("PATH"),
        keys.contains("HOME"),
        leaks.len()
    );
    leaks
}

/// **A1 (ش‑1)** — ثلاثة مسارات، ثمانية متغيّرات، صفر تسرّب، وضبط موجب أن `PATH` وصل.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a1_no_poison_reaches_child_in_run_service_and_timeout() {
    let (ws, _cache) = base_ws("a1");
    let dump = ws.join("envdump.py");
    write_exec(
        &dump,
        "#!/usr/bin/env python3\nimport os\nfor k in sorted(os.environ):\n    print(k)\n",
    );
    let dump_and_sleep = ws.join("envdump_sleep.py");
    write_exec(
        &dump_and_sleep,
        "#!/usr/bin/env python3\nimport os,sys,time\nopen(sys.argv[1],'w').write('\\n'.join(sorted(os.environ)))\ntime.sleep(30)\n",
    );
    set_poison();

    // (أ) مسار run
    let ex = SafeExecutor::new(ws.clone(), 5);
    let r1 = ex
        .run(&Cmd::Run {
            command: "python3 envdump.py".to_string(),
        })
        .await
        .unwrap();
    let keys1 = parse_env(&r1.stdout);
    let mut leaks = judge("RUN", &keys1);
    assert!(r1.success, "مسار run فشل: {}", r1.stderr);
    assert!(
        keys1.contains("PATH"),
        "ضبط موجب: PATH يجب أن يكون موجودًا في الابن"
    );

    // (ب) مسار المهلة/الإنهاء: يكتب بيئته ثم يُقتل عند المهلة
    let outfile = std::env::temp_dir().join(format!("sel_s2_timeout_{}.env", std::process::id()));
    let _ = std::fs::remove_file(&outfile);
    let ex2 = SafeExecutor::new(ws.clone(), 1);
    let r2 = ex2
        .run(&Cmd::Run {
            command: format!("python3 envdump_sleep.py {}", outfile.display()),
        })
        .await;
    println!("TIMEOUT leg: ok={} (المتوقع فشل/مهلة معلنة)", r2.is_ok());
    let txt2 = std::fs::read_to_string(&outfile).unwrap_or_default();
    let keys2 = parse_env(&txt2);
    leaks.extend(judge("TIMEOUT", &keys2));
    assert!(
        keys2.contains("PATH"),
        "ضبط موجب (المهلة): PATH يجب أن يكون موجودًا"
    );

    // (ج) مسار service(): عملية طويلة العمر تحت الإشراف (ش‑1).
    // مساحة معزولة: ملف واحد فقط في المساحة ونظيره في الكاش ⇒ الثقة من مصدر المحرك تنجح.
    let (ws_svc, cache_svc) = base_ws("a1svc");
    let svc_out = std::env::temp_dir().join(format!("sel_s2_svc_{}.env", std::process::id()));
    let _ = std::fs::remove_file(&svc_out);
    let body = format!(
        "#!/bin/sh\npython3 -c \"import os;open('{out}','w').write(chr(10).join(sorted(os.environ)))\"\nsleep 30\n",
        out = svc_out.display()
    );
    write_exec(&ws_svc.join("venv/bin/uvicorn"), &body);
    write_exec(&cache_svc.join("bin/uvicorn"), &body);
    tt::reset_for_tests();
    let trusted = tt::trust_only_if_matches_source(&ws_svc, &cache_svc);
    println!("SERVICE trust -> {trusted:?}");
    assert!(trusted.is_ok(), "ثقة الخدمة من الكاش يجب أن تنجح");
    let ex3 = SafeExecutor::new(ws_svc.clone(), 3);
    let r3 = ex3
        .run(&Cmd::Run {
            command: "venv/bin/uvicorn --port 1".to_string(),
        })
        .await
        .unwrap();
    println!("SERVICE success={} msg={}", r3.success, r3.stdout.trim());
    assert!(r3.success, "الخدمة يجب أن تُعلن بدءًا مقيسًا: {}", r3.stderr);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline && !svc_out.exists() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let keys3 = parse_env(&std::fs::read_to_string(&svc_out).unwrap_or_default());
    leaks.extend(judge("SERVICE", &keys3));
    assert!(
        keys3.contains("PATH"),
        "ضبط موجب (الخدمة): PATH يجب أن يكون موجودًا"
    );
    ex3.shutdown_services().await;

    clear_poison();
    assert!(leaks.is_empty(), "تسرّب بيئي — التصميم يرفضه: {leaks:?}");
    // ضبط موجب نهائي: البيئة لم تكن فارغة أصلًا (لولا ذلك لكان «الغياب» برهانًا جوفاء)
    assert!(
        !keys1.is_empty() && !keys2.is_empty() && !keys3.is_empty(),
        "إحدى البيئات الابنة فارغة تمامًا — الضبط الموجب يفشل"
    );
    println!("A1 OK: three legs, zero leaks, PATH present in all");
}

/// **A2 + A2ب (ش‑2)** — ما حسبه المحرك يصل بقيمته، وما لم يُذكر يغيب، ومفاتيح البنية للمحرك فقط.
#[test]
fn a2_allowed_keys_and_engine_only_rule() {
    set_poison();
    std::env::set_var("GIT_AUTHOR_NAME", "s2-engine-only");
    std::env::set_var("GIT_CONFIG_GLOBAL", "/tmp/poison/gitconfig");

    // (1) صنف Agent: يرث المسموح، ولا يرى السرّ ولا مفاتيح البنية
    let out = env_policy::std_cmd(Class::Agent, "python3")
        .args([
            "-c",
            "import os;print('\\n'.join(f'{k}={v}' for k,v in sorted(os.environ.items())))",
        ])
        .output()
        .expect("python3 يجب أن يوجد");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let mut map = std::collections::BTreeMap::new();
    for l in text.lines() {
        if let Some((k, v)) = l.split_once('=') {
            map.insert(k.to_string(), v.to_string());
        }
    }
    println!(
        "AGENT: keys={} PATH_EQ_ENGINE={} HOME_PRESENT={}",
        map.len(),
        map.get("PATH") == std::env::var("PATH").ok().as_ref(),
        map.contains_key("HOME")
    );
    assert_eq!(
        map.get("PATH"),
        std::env::var("PATH").ok().as_ref(),
        "PATH الموروث يصل بنصّه (ق‑25 — خطر متبقٍ معلن)"
    );
    for (k, _) in POISON {
        assert!(!map.contains_key(*k), "تسرّب {k} إلى صنف Agent");
    }
    assert!(
        !map.contains_key("GIT_AUTHOR_NAME") && !map.contains_key("GIT_CONFIG_GLOBAL"),
        "مفاتيح البنية لا تُورَّث لصنف Agent (ش‑2)"
    );

    // (2) صنف Infra: نفس المفاتيح تصل **من بيئة المحرك** بنفس القيمة حرفًا (ضبط موجب لش‑2)
    let out2 = env_policy::std_cmd(Class::Infra, "python3")
        .args([
            "-c",
            "import os;print('\\n'.join(f'{k}={v}' for k,v in sorted(os.environ.items())))",
        ])
        .output()
        .expect("python3 يجب أن يوجد");
    let text2 = String::from_utf8_lossy(&out2.stdout).to_string();
    let mut map2 = std::collections::BTreeMap::new();
    for l in text2.lines() {
        if let Some((k, v)) = l.split_once('=') {
            map2.insert(k.to_string(), v.to_string());
        }
    }
    println!(
        "INFRA: GIT_AUTHOR_NAME={:?} GIT_CONFIG_GLOBAL={:?}",
        map2.get("GIT_AUTHOR_NAME"),
        map2.get("GIT_CONFIG_GLOBAL")
    );
    assert_eq!(
        map2.get("GIT_AUTHOR_NAME").map(String::as_str),
        Some("s2-engine-only"),
        "ش‑2: مفتاح البنية يُقرأ من بيئة المحرك ويُضبط صراحةً على الطفل"
    );
    assert_eq!(
        map2.get("GIT_CONFIG_GLOBAL").map(String::as_str),
        Some("/tmp/poison/gitconfig")
    );
    for (k, _) in POISON {
        assert!(!map2.contains_key(*k), "تسرّب {k} إلى صنف Infra");
    }

    // (3) حذف المفتاح من بيئة المحرك ⇒ غيابه في الابن (لا قيمة افتراضية — ش‑2)
    std::env::remove_var("GIT_AUTHOR_NAME");
    let out3 = env_policy::std_cmd(Class::Infra, "python3")
        .args(["-c", "import os;print('GIT_AUTHOR_NAME' in os.environ)"])
        .output()
        .unwrap();
    let absent = String::from_utf8_lossy(&out3.stdout).trim().to_string();
    println!("INFRA après remove: GIT_AUTHOR_NAME present={absent}");
    assert_eq!(absent, "False", "ش‑2: ما غاب في بيئة المحرك لا يُضبط");

    // (4) الأدوات الأربع تعمل في ابنة منظَّفة (A2) — وفشل متعمّد لأمر غير موجود
    for (prog, arg) in [
        ("cargo", "--version"),
        ("go", "version"),
        ("node", "--version"),
        ("python3", "-V"),
    ] {
        let o = env_policy::std_cmd(Class::Agent, prog).arg(arg).output();
        let ok = o.as_ref().map(|o| o.status.success()).unwrap_or(false);
        println!("TOOL {prog} {arg} -> success={ok}");
        assert!(ok, "الأداة {prog} لا تعمل بعد التنظيف");
    }
    let missing = env_policy::std_cmd(Class::Agent, "definitely-not-a-real-binary-s2")
        .arg("--version")
        .output();
    let missing_ok = missing
        .as_ref()
        .map(|o| o.status.success())
        .unwrap_or(false);
    println!("TOOL negative-control -> success={missing_ok} (يجب false)");
    assert!(!missing_ok, "أمر غير موجود لا يُعلن نجاحًا — الضبط السالب");

    clear_poison();
    std::env::remove_var("GIT_CONFIG_GLOBAL");
}

/// **A3** — الجرد البنيوي: كل إنشاء عملية يمرّ بالسياسة، والعدد يُنتجه سكربت لا يد.
#[test]
fn a3_structural_every_spawn_goes_through_policy() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut direct = Vec::new();
    let mut via_policy = 0usize;
    let mut stack = vec![root.join("src")];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).expect("src readable") {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            if p.extension().and_then(|s| s.to_str()) != Some("rs") {
                continue;
            }
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().to_string();
            let text = std::fs::read_to_string(&p).unwrap();
            if rel == "src/executor/env_policy.rs" {
                // الموضع الوحيد المسموح — وهو مصدر السياسة نفسه
                continue;
            }
            for (i, line) in text.lines().enumerate() {
                if line.contains("Command::new(") {
                    direct.push(format!("{rel}:{}", i + 1));
                }
                if line.contains("env_policy::std_cmd(") || line.contains("env_policy::tokio_cmd(")
                {
                    via_policy += 1;
                }
            }
        }
    }
    let census = root.join("ci/env_spawn_census.sh");
    println!(
        "CENSUS: direct_outside_policy={} via_policy={} census_script={}",
        direct.len(),
        via_policy,
        census.exists()
    );
    assert!(
        direct.is_empty(),
        "إنشاء عملية خارج السياسة (ثغرة تغطية لا سهو): {direct:?}"
    );
    assert!(via_policy >= 1, "السياسة غير مستخدمة إطلاقًا — جرد جوفاء");
    assert!(census.exists(), "سكربت الجرد الآلي (ش‑1) غائب عن التسليم");
    // ضبط موجب: النمط يُكشف حين يوجد
    let sample = "let c = std::process::Command::new(\"git\");";
    assert!(sample.contains("Command::new("), "كاشف الجرد لا يرى النمط");
    println!("A3 OK: 0 direct, {via_policy} via policy");
}
