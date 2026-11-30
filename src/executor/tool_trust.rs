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

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    let bitlen = (data.len() as u64) * 8;
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bitlen.to_be_bytes());

    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    h.iter().map(|x| format!("{:08x}", x)).collect()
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
