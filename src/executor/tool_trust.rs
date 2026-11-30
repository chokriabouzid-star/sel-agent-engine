//! W1‑S1ب — الثقة في أدوات مساحة العمل.
//!
//! المشكلة (G7/G7ب): المحرك ينفّذ `venv/bin/*` و`node_modules/.bin/*` من داخل
//! مساحة يكتبها الوكيل. فمن يكتب `venv/bin/python3` مزيفاً ينفّذ كوده، سواء
//! بأمر منه (Execute) أو تلقائياً (Service، وفحص الاستيراد في run_policy).
//!
//! المبدأ: **لا يُنفَّذ شيء من المساحة إلا إذا كانت بصمته معروفة ومطابقة،
//! والبصمة تُسجَّل فقط حين ينشئها المحرك أو حين يشغّل هو المثبِّت.**
//!
//! قرارات ملزمة (بطاقة S1ب):
//!  • تجزئة كاملة كل مرة — لا ذاكرة size/mtime (cp+touch يخدعانها).
//!  • الروابط الرمزية: تجزئة **الهدف** + التحقق من **وجهة الرابط** معاً.
//!  • المقارنة على المسار بعد canonicalize، لا على النص.
//!  • لا يُحدّث البصمة إلا مثبِّت يشغّله المحرك (لا «أي أمر ناجح»).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// بصمات موثوقة: مسار قانوني ⇒ تجزئة sha256 لهدف الملف + وجهة الرابط.
static TRUSTED: OnceLock<Mutex<HashMap<PathBuf, String>>> = OnceLock::new();

fn store() -> &'static Mutex<HashMap<PathBuf, String>> {
    TRUSTED.get_or_init(|| Mutex::new(HashMap::new()))
}

// ─────────────────────────── SHA‑256 (بلا تبعية خارجية) ───────────────────────────

/// م‑3 (ق‑21): التجزئة من حزمة `sha2` القياسية المدقّقة — لا تنفيذ يدوي في الشجرة.
/// التوقيع لم يتغيّر (بايتات ⇒ hex صغير)، فكل البصمات المسجّلة سابقًا تبقى صالحة.
pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(data);
    let out = h.finalize();
    let mut s = String::with_capacity(64);
    for b in out {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
    }
    s
}

// ─────────────────────────── البصمة والثقة ───────────────────────────

/// بصمة الملف: sha256 لمحتوى **الهدف** (بعد تتبّع الرابط) + وجهة الرابط إن وُجد.
pub fn fingerprint(path: &Path) -> Option<String> {
    let target = std::fs::canonicalize(path).ok()?;
    let bytes = std::fs::read(&target).ok()?;
    let mut fp = format!("h={}", sha256_hex(&bytes));
    if let Ok(link) = std::fs::read_link(path) {
        fp.push_str(&format!("|l={}", link.display()));
    }
    Some(fp)
}

/// يسجّل البصمة الحالية. **يُستدعى من المحرك فقط** بعد أن ينشئ الأداة أو يشغّل
/// المثبِّت بنفسه — لا بعد «أي أمر ناجح».
pub fn trust(path: &Path) -> Option<String> {
    let canon = std::fs::canonicalize(path).ok()?;
    let fp = fingerprint(path)?;
    store().lock().unwrap().insert(canon.clone(), fp.clone());
    persist(&canon, &fp);
    Some(fp)
}

/// هل الأداة موثوقة الآن؟ يقارن البصمة الحالية بالمسجّلة على المسار القانوني.
pub fn verify(path: &Path) -> Result<(), String> {
    let canon = std::fs::canonicalize(path)
        .map_err(|e| format!("tool not resolvable: {} ({e})", path.display()))?;
    let recorded = {
        let s = store().lock().unwrap();
        s.get(&canon).cloned()
    };
    // م‑٦: `verify` **لا يقرأ القرص**. التحميل عبر إعادة التشغيل يمرّ بمدخل واحد
    // يملكه المحرك ويُشترط أن يكون المخزن خارج المساحة (`load_engine_store`).
    let Some(recorded) = recorded else {
        return Err(format!(
            "workspace tool '{}' is not engine-prepared (no fingerprint recorded)",
            path.display()
        ));
    };
    let current = fingerprint(path)
        .ok_or_else(|| format!("workspace tool '{}' unreadable", path.display()))?;
    if current != recorded {
        return Err(format!(
            "workspace tool '{}' was modified after the engine prepared it (fingerprint mismatch)",
            path.display()
        ));
    }
    Ok(())
}

/// يحلّ البرنامج كما يحلّه نظام التشغيل: مسار نسبي ⇒ داخل المساحة؛
/// اسم مجرّد ⇒ venv/node_modules ثم PATH. يعود `None` إن لم يوجد.
pub fn resolve_program(workspace: &Path, prog: &str) -> Option<PathBuf> {
    if prog.contains('/') {
        let p = if Path::new(prog).is_absolute() {
            PathBuf::from(prog)
        } else {
            workspace.join(prog)
        };
        return p.exists().then_some(p);
    }
    // الاسم المجرّد لا يُحلّ إلى venv/node_modules إلا إذا كانا في PATH فعلاً:
    // المحرك لا يضيفهما (لا env("PATH") في src/)، فإضافتهما هنا تكذب على الواقع
    // وترفض أوامر شرعية مثل `python3`.
    if let Ok(path) = std::env::var("PATH") {
        for dir in path.split(':') {
            let p = Path::new(dir).join(prog);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// هل يقع هذا المسار داخل مساحة العمل؟ المقارنة بعد canonicalize.
pub fn is_inside(workspace: &Path, path: &Path) -> bool {
    let Ok(ws) = std::fs::canonicalize(workspace) else {
        return false;
    };
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        workspace.join(path)
    };
    match std::fs::canonicalize(&candidate) {
        Ok(p) => p.starts_with(&ws),
        Err(_) => false,
    }
}

/// الأسماء التي يجوز أن تكون أدوات مساحة موثوقة.
fn is_tool_name(prog: &str) -> bool {
    let base = prog.rsplit('/').next().unwrap_or(prog);
    matches!(
        base,
        "python"
            | "python3"
            | "pip"
            | "pip3"
            | "pytest"
            | "uvicorn"
            | "gunicorn"
            | "jest"
            | "node"
            | "npm"
    )
}

/// يفحص برنامجاً قبل تنفيذه: يحلّه كما يحلّه النظام، ثم إن كان داخل
/// مساحة الوكيل فلا يُنفَّذ إلا ببصمة يطابقها المحرك.
pub fn check_before_exec(workspace: &Path, prog: &Path) -> Result<(), String> {
    let resolved =
        resolve_program(workspace, &prog.to_string_lossy()).unwrap_or_else(|| prog.to_path_buf());
    if !is_inside(workspace, &resolved) {
        return Ok(());
    }
    if !is_tool_name(&resolved.to_string_lossy()) {
        return Err(format!(
            "execution of workspace path '{}' is not permitted",
            resolved.display()
        ));
    }
    verify(&resolved)
}

/// يُسجّل بصمات أدوات المساحة المعروفة الموجودة فعلاً.
/// يُستدعى **فقط** من مسارات المحرك التي أنشأت أو ثبّتت للتو.
pub fn trust_workspace_toolchain(workspace: &Path) -> usize {
    let mut n = 0;
    for dir in ["venv/bin", "venv/Scripts", "node_modules/.bin"] {
        let d = workspace.join(dir);
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.is_file() && !p.is_symlink() {
                continue;
            }
            if is_tool_name(&p.to_string_lossy()) && trust(&p).is_some() {
                n += 1;
            }
        }
    }
    n
}

/// م‑١: الثقة **من مصدر المحرك حصراً**. لكل أداة في المساحة، تُقارن بايتاتها ببايتات
/// النظير نفسه تحت `source_root` (كاش متحقق، خارج المساحة). ما لا يطابق لا يُوثَّق.
/// هذا يسدّ ثقب «أداة مزروعة قبل الاستعادة تُعتمد عند فشل verify».
pub fn trust_only_if_matches_source(workspace: &Path, source_venv: &Path) -> Result<usize, String> {
    if source_venv.starts_with(workspace) {
        return Err(format!(
            "trust source '{}' is inside the workspace — refusing (engine source must be external)",
            source_venv.display()
        ));
    }
    let mut trusted = 0usize;
    let mut skipped = 0usize;
    // `source_venv` هو دليل الـvenv نفسه (يحوي bin/)، فالمقارنة على المسار النسبي داخل bin/.
    for (sub, src_sub) in [("venv/bin", "bin"), ("venv/Scripts", "Scripts")] {
        let d = workspace.join(sub);
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.is_file() && !p.is_symlink() {
                continue;
            }
            if !is_tool_name(&p.to_string_lossy()) {
                continue;
            }
            let Some(name) = p.file_name() else {
                skipped += 1;
                continue;
            };
            let src = source_venv.join(src_sub).join(name);
            match (fingerprint(&p), fingerprint(&src)) {
                (Some(a), Some(b)) if a == b => {
                    if trust(&p).is_some() {
                        trusted += 1;
                    }
                }
                _ => skipped += 1,
            }
        }
    }
    if trusted == 0 {
        return Err(format!(
            "no workspace tool matched the engine source '{}' ({skipped} skipped) — refusing to trust workspace content",
            source_venv.display()
        ));
    }
    Ok(trusted)
}

/// م‑١ (تكملة): تحديث بصمات **مسارات موثوقة سابقًا فقط** — لا يُضاف مسار جديد.
/// يُستدعى بعد خطوة يشغّلها المحرك (تثبيت pip) فلا يصير كل ما يُسقطه مثبِّت موثوقًا تلقائيًا.
pub fn refresh_trusted(workspace: &Path) -> usize {
    let mut n = 0;
    for dir in ["venv/bin", "venv/Scripts", "node_modules/.bin"] {
        let d = workspace.join(dir);
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.is_file() && !p.is_symlink() {
                continue;
            }
            let Ok(canon) = std::fs::canonicalize(&p) else {
                continue;
            };
            let known = { store().lock().unwrap().contains_key(&canon) };
            if known && trust(&p).is_some() {
                n += 1
            }
        }
    }
    n
}

/// م‑٦: مخزن الثقة يعبر إعادة التشغيل، لكنه **ملف يملكه المحرك خارج المساحة**
/// (`SEL_TRUST_STORE`). لا يُقبل مدخل منه إلا إذا طابقت بصمته الحالة الراهنة للملف.
fn store_file() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("SEL_TRUST_STORE")?);
    // م‑٦: مسار مطلق فقط — المسار النسبي يعتمد على CWD فيصير غير حتمي.
    if !p.is_absolute() {
        return None;
    }
    Some(p)
}

/// هل يقع مخزن الثقة **داخل** مساحة الوكيل؟ إن كان كذلك فهو قابل للتزوير بواسطة الوكيل.
/// م‑7: المساحات التي شاهدها المحرك (يُسجّلها `load_engine_store` عند إنشاء المنفّذ).
fn known_workspaces() -> &'static Mutex<Vec<PathBuf>> {
    static WS: OnceLock<Mutex<Vec<PathBuf>>> = OnceLock::new();
    WS.get_or_init(|| Mutex::new(Vec::new()))
}

fn remember_workspace(workspace: &Path) {
    let canon = std::fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let mut g = known_workspaces().lock().unwrap();
    if !g.iter().any(|w| w == &canon) {
        g.push(canon);
    }
}

/// هل يقع مخزن الثقة داخل **أي** مساحة شاهدها المحرك؟ (fail‑closed عند الجهل: لا مساحات ⇒ false)
pub fn store_inside_known_workspace() -> bool {
    let Some(f) = store_file() else { return false };
    let dir = f
        .parent()
        .map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));
    let Some(dir) = dir else { return false };
    let g = known_workspaces().lock().unwrap();
    g.iter().any(|ws| dir.starts_with(ws))
}

pub fn store_inside_workspace(workspace: &Path) -> bool {
    let Some(f) = store_file() else { return false };
    let ws = std::fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let dir = f
        .parent()
        .map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));
    matches!(dir, Some(d) if d.starts_with(&ws))
}

/// م‑٦: تحميل الثقة المحفوظة **عبر إعادة التشغيل** — مدخل واحد يملكه المحرك.
/// يُرفض كليًّا إذا كان المخزن داخل المساحة، ولا يُرقّى أي مدخل لا يطابق بصمته الحيّة.
pub fn load_engine_store(workspace: &Path) -> usize {
    remember_workspace(workspace); // م‑7: المحرك يعرف مساحته ⇒ الكتابة في مخزن داخلها ممنوعة
    let Some(f) = store_file() else { return 0 };
    if store_inside_workspace(workspace) {
        eprintln!(
            "   ⚠  trust store '{}' lives inside the agent workspace — persisted trust ignored",
            f.display()
        );
        return 0;
    }
    let Ok(text) = std::fs::read_to_string(&f) else {
        return 0;
    };
    let mut promoted = 0;
    for (path, want) in text.lines().filter_map(|l| l.split_once('\t')) {
        let p = Path::new(path);
        if !is_inside(workspace, p) || !is_tool_name(path) {
            continue;
        }
        if fingerprint(p).as_deref() == Some(want) {
            store()
                .lock()
                .unwrap()
                .insert(p.to_path_buf(), want.to_string());
            promoted += 1;
        }
    }
    promoted
}

fn persist(canon: &Path, fp: &str) {
    let Some(f) = store_file() else { return };
    // م‑7: لا كتابة في مخزن يقع داخل مساحة يعرفها المحرك. المحتوى يُتجاهل عند التحميل أصلًا،
    // لكن كتابته تسريب معلومة (قائمة الأدوات الموثوقة وبصماتها) يقرأه الوكيل. فالرفض هنا.
    if store_inside_known_workspace() {
        eprintln!(
            "   ⚠  trust store '{}' lies inside a workspace — refusing to write (م‑7)",
            f.display()
        );
        return;
    }
    if let Some(parent) = f.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let line = format!("{}\t{}\n", canon.display(), fp);
    use std::io::Write;
    if let Ok(mut fh) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&f)
    {
        let _ = fh.write_all(line.as_bytes());
    }
}

/// م‑٥ / §7‑97: واجهة الاختبارات. الإنتاج لا يستدعيها، ووجودها مشروط بعلم `test-hooks`
/// (أو بناء الاختبارات نفسه)؛ وبوابة CI تمنع استدعاءها خارج الاختبارات.
#[cfg(any(test, feature = "test-hooks"))]
#[allow(dead_code)]
pub fn trust_for_tests(workspace: &Path) -> usize {
    trust_workspace_toolchain(workspace)
}

/// حجم الثقة الحالية (للتشخيص والمسابر).
#[allow(dead_code)]
pub fn trusted_count() -> usize {
    store().lock().unwrap().len()
}

/// يُفرّغ الثقة — للاختبارات وحدها.
#[allow(dead_code)]
pub fn reset_for_tests() {
    store().lock().unwrap().clear();
}

// ─────────────────────────── ن‑١٣: سؤال pip لا سؤال المفسّر ───────────────────────────

/// تطبيع اسم التوزيعة على نسق PEP‑503: حروف صغيرة، و`-_.` ⇒ `-`.
pub fn normalize_dist_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut prev_sep = false;
    for ch in name.chars() {
        if ch == '-' || ch == '_' || ch == '.' {
            if !prev_sep {
                out.push('-');
                prev_sep = true;
            }
        } else {
            out.push(ch.to_ascii_lowercase());
            prev_sep = false;
        }
    }
    out
}

/// هل التوزيعة مثبّتة في venv المساحة؟ فحص ملفّي بحت — **بلا spawn**.
/// يسأل سؤال pip نفسه («Requirement already satisfied») لا سؤال المفسّر
/// («هل يُستورد الاسم؟»)، فلا يحتاج خريطة توزيعة→استيراد ولا `top_level.txt`.
pub fn dist_installed_in_workspace_venv(workspace: &Path, package: &str) -> bool {
    let want = normalize_dist_name(package);
    let venv = workspace.join("venv");
    let mut roots: Vec<PathBuf> = Vec::new();
    // كلا المسارين (POSIX وWindows)
    if let Ok(rd) = std::fs::read_dir(venv.join("lib")) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with("python") {
                roots.push(e.path().join("site-packages"));
            }
        }
    }
    roots.push(venv.join("Lib").join("site-packages"));
    for root in roots {
        let Ok(rd) = std::fs::read_dir(&root) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if let Some(dist) = name.strip_suffix(".dist-info") {
                let dist = dist.split('-').next().unwrap_or(dist);
                if normalize_dist_name(dist) == want {
                    return true;
                }
            }
        }
    }
    false
}

/// بند 92(ج): الكاش يجب أن يكون **خارج** مساحة الوكيل. يُستدعى حيث توجد
/// القيمتان معاً (مسار الكاش ومسار المساحة) — لا داخل الوحدة التي لا تعرفهما.
pub fn assert_cache_outside_workspace(cache_root: &Path, workspace: &Path) -> Result<(), String> {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let (cache, ws) = (canon(cache_root), canon(workspace));
    if cache.starts_with(&ws) {
        return Err(format!(
            "cache_root '{}' lies inside the agent workspace '{}' — Python profiles must live outside it",
            cache.display(),
            ws.display()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"The quick brown fox jumps over the lazy dog"),
            "d7a8fbb307d7809469ca9abcb0082e4f8d5651e46d3cdb762d02d0bf37c9e592"
        );
    }

    #[test]
    fn pep503_normalization() {
        assert_eq!(normalize_dist_name("PyYAML"), "pyyaml");
        assert_eq!(normalize_dist_name("python_jose"), "python-jose");
        assert_eq!(normalize_dist_name("scikit.learn"), "scikit-learn");
        assert_eq!(normalize_dist_name("Flask"), "flask");
    }
}
