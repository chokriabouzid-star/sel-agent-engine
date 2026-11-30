// بوابة CI البنيوية (S1ب): كل ملف ينفّذ أداة من مساحة الوكيل يجب أن يمرّ
// بدالة التحقق الواحدة. المنفّذ الثاني عشر سيُكتب يوماً ولا يعرف التاريخ،
// فهذه البوابة تفشل عنده لا في مراجعة بشرية.
//
// التعداد المرجعي: spawn_census.py (١١ موقعاً) — وهذا الاختبار لا يعدّ بل يفرض.
use std::fs;

/// ملفات مسموح لها بإنشاء عمليات دون استيراد tool_trust، مع سبب مكتوب.
const EXEMPT: &[(&str, &str)] = &[
    (
        "src/python_env.rs",
        "ينفّذ venv الكاش خارج مساحة الوكيل (assert !cache_root.starts_with)",
    ),
    (
        "src/environment.rs",
        "كشف سلاسل الأدوات (system binaries only)",
    ),
    ("src/agent.rs", "git فقط"),
];

fn rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                rs_files(&p, out);
            } else if p.extension().map(|x| x == "rs").unwrap_or(false) {
                out.push(p);
            }
        }
    }
}

#[test]
fn no_workspace_tool_spawn_outside_the_verifier() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rs_files(&root.join("src"), &mut files);
    assert!(files.len() > 20, "census found too few source files");

    let mut offenders = Vec::new();
    for f in &files {
        let rel = f.strip_prefix(root).unwrap().to_string_lossy().to_string();
        // اختبارات الوحدة داخل الملفات مستثناة: لا تُشغَّل في الإنتاج.
        let body = fs::read_to_string(f).unwrap_or_default();
        let prod = match body.find("#[cfg(test)]") {
            Some(i) => &body[..i],
            None => &body[..],
        };
        let uses_verifier = prod.contains("tool_trust::");
        let exempt = EXEMPT.iter().any(|(p, _)| *p == rel);
        if uses_verifier || exempt {
            continue;
        }
        for (n, line) in prod.lines().enumerate() {
            if !line.contains("Command::new(") {
                continue;
            }
            let touches_workspace = line.contains("venv")
                || line.contains("node_modules")
                || line.contains("pip_str")
                || line.contains("pip_bin")
                || line.contains("test_cmd")
                || line.contains(".join(");
            if touches_workspace {
                offenders.push(format!("{rel}:{}: {}", n + 1, line.trim()));
            }
        }
    }

    assert!(
        offenders.is_empty(),
        "workspace-tool spawn outside tool_trust in:\n{}",
        offenders.join("\n")
    );
}
