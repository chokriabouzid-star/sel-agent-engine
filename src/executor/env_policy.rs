//! W1‑S2 · أ‑01أ — **سياسة بيئة التشغيل عند كل `spawn`** (المصدر الوحيد).
//!
//! المصمَّم: `W1-S2_DESIGN_env_clear_v2.md` (`8bebbea8…`). قاعدتان لا تُخترقان هنا:
//!
//! 1. **قائمة بيضاء لا قائمة سوداء:** الطفل لا يرث إلا ما صرّح المحرك باسمه في [`ALLOWED`]
//!    (وصنف البنية في [`INFRA_EXTRA`])؛ وكل ما ليس فيها **يُحذف** بـ`env_clear()`.
//! 2. **ش‑2 — من بيئة المحرك فقط:** القيم تُقرأ من بيئة المحرك (هذه العملية) وتُعاد صراحةً على الطفل؛
//!    وإن غاب المفتاح في بيئة المحرك **لم يُضبط أصلًا** (لا قيمة افتراضية، ولا اشتقاق).
//!
//! ولا يوجد في `src/` أي `Command::new` خارج هذا الملف: يفرضه الاختبار البنيوي
//! `tests/s2_env_policy.rs` (نمط `no_direct_spawn`)، ويُحصيه `ci/env_spawn_census.sh`.
//!
//! **خطر متبقٍ مقبول معلن (قرار المالك ق‑25):** `PATH` **موروث** كما هو؛ تصفيته تُحسب من المحرك
//! وتُعلن نصًّا في S3، ومعيار `ش‑3` عند المصدِّق يصبح معيار قبول S3 لا S2.

use std::ffi::{OsStr, OsString};

/// صنف العملية: يحدّد مفاتيح البنية المسموح بها.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    /// عملية ينفّذها الوكيل/المستخدم (مسارا `run` و`service`) — القائمة الدنيا فقط.
    Agent,
    /// بنية المحرك: `git` للـsnapshot، تهيئة venv/npm، ومسارات القياس.
    Infra,
}

/// المتغيّرات التي **تُقرأ من بيئة المحرك وتُعاد صراحةً** على كل عملية (مفتاحًا مفتاحًا).
/// ما ليس هنا **لا يُورَّث**. [`SECRET_DENY`] ليست للتنفيذ بل للتوثيق والتشخيص.
pub const ALLOWED: &[&str] = &[
    // حلّ الأسماء والحالة الأساسية
    "PATH", // ق‑25: موروث بقرار مالك معلن — يُصفّى في S3
    "HOME",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    // سلاسل الأدوات (Rust/Go) — بلاها لا تعمل `cargo`/`go` في بيئة معزولة
    "CARGO_HOME",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "GOROOT",
    "GOPATH",
    "GOCACHE",
    "GOFLAGS",
];

/// مفاتيح **بنية** تُضاف لصنف [`Class::Infra`] فقط (لا سرّ فيها).
pub const INFRA_EXTRA: &[&str] = &[
    "GIT_CONFIG_GLOBAL",
    "PIP_INDEX_URL",
    "PIP_CACHE_DIR",
    "npm_config_cache",
    "npm_config_registry",
];

/// بادئات مفاتيح بنية (توقيع حزم snapshot).
pub const INFRA_PREFIXES: &[&str] = &["GIT_AUTHOR_", "GIT_COMMITTER_"];

/// قائمة المنع **الصريحة** — للتوثيق والتشخيص، **لا للتنفيذ**:
/// التنفيذ قائمة بيضاء، فما هنا محذوف بحكم أنه ليس في [`ALLOWED`].
#[allow(dead_code)] // قائمة توثيقية للتشخيص — التنفيذ قائمة بيضاء، لا يستخدمها
pub const SECRET_DENY: &[&str] = &[
    "SEL_API_KEY",
    "SEL_TRUST_STORE",
    "OPENROUTER_API_KEY",
    "GEMINI_API_KEY",
    "GROQ_API_KEY",
    "CEREBRAS_API_KEY",
    "AWS_SECRET_ACCESS_KEY",
    "GITHUB_TOKEN",
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "PYTHONPATH",
    "PYTHONSTARTUP",
    "PYTHONHOME",
    "NODE_OPTIONS",
    "BASH_ENV",
    "ENV",
    "IFS",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_CONFIG_PARAMETERS",
    "RUSTC_WRAPPER",
    "SSLKEYLOGFILE",
    "PROMPT_COMMAND",
];

/// البيئة الابنة المحسوبة لصنف: أزواج (مفتاح، قيمة) مأخوذة **من بيئة المحرك**.
pub fn inherited(class: Class) -> Vec<(OsString, OsString)> {
    let mut keys: Vec<&str> = ALLOWED.to_vec();
    if class == Class::Infra {
        keys.extend_from_slice(INFRA_EXTRA);
    }
    let mut out: Vec<(OsString, OsString)> = Vec::new();
    for k in keys {
        if let Some(v) = std::env::var_os(k) {
            out.push((OsString::from(k), v));
        }
    }
    if class == Class::Infra {
        for (k, v) in std::env::vars_os() {
            let name = k.to_string_lossy();
            if INFRA_PREFIXES.iter().any(|p| name.starts_with(p)) {
                out.push((k, v));
            }
        }
    }
    out
}

/// حذف كل شيء ثم إعادة ضبط المسموح صراحةً (نسخة `std::process`).
pub fn apply_std(cmd: &mut std::process::Command, class: Class) {
    cmd.env_clear();
    for (k, v) in inherited(class) {
        cmd.env(k, v);
    }
}

/// حذف كل شيء ثم إعادة ضبط المسموح صراحةً (نسخة `tokio::process`).
pub fn apply_tokio(cmd: &mut tokio::process::Command, class: Class) {
    cmd.env_clear();
    for (k, v) in inherited(class) {
        cmd.env(k, v);
    }
}

/// إنشاء عملية `std` مطبَّقة السياسة — **الطريق الوحيد** المسموح في `src/`.
pub fn std_cmd<P: AsRef<OsStr>>(class: Class, program: P) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    apply_std(&mut cmd, class);
    cmd
}

/// إنشاء عملية `tokio` مطبَّقة السياسة — **الطريق الوحيد** المسموح في `src/`.
pub fn tokio_cmd<P: AsRef<OsStr>>(class: Class, program: P) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(program);
    apply_tokio(&mut cmd, class);
    cmd
}

/// هل المفتاح مسموح للصنف؟ (واجهة توثيقية/اختبارية؛ التنفيذ لا يستخدمها.)
#[allow(dead_code)] // يُستدعى من الاختبارات والتدقيق، لا من مسار التنفيذ
pub fn is_allowed(class: Class, key: &str) -> bool {
    ALLOWED.contains(&key)
        || (class == Class::Infra
            && (INFRA_EXTRA.contains(&key) || INFRA_PREFIXES.iter().any(|p| key.starts_with(p))))
}
