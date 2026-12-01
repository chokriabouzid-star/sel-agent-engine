// scaffold_engine.rs  v6.3
// Phase 1:    LLM   100%
// Pipeline: ScaffoldEngine::prepare()  LLM::plan_logic_only()  Executor::run()

use crate::executor::env_policy::{self, Class};
use crate::goal_parser;
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub enum ProjectKind {
    TypeScript,
    Python,
    Rust,
    Go,
    Unknown,
}

#[derive(Debug)]
pub struct ScaffoldResult {
    pub kind: ProjectKind,
    pub ready: bool,
    pub logic_hint: String, //   LLM
    pub files_created: Vec<String>,
}

//  Pinned Stacks
const TS_JEST_DEPS: &str = "typescript@5.3.3 ts-jest@29.1.1 jest@29.7.0 @types/jest@29.5.11";

const PACKAGE_JSON_TS: &str = r#"{
  "name": "sel-project",
  "version": "1.0.0",
  "scripts": {
    "test": "jest",
    "build": "tsc"
  },
  "jest": {
    "preset": "ts-jest",
    "testEnvironment": "node",
    "testMatch": ["**/*.test.ts"]
  },
  "devDependencies": {
    "typescript": "5.3.3",
    "ts-jest": "29.1.1",
    "jest": "29.7.0",
    "@types/jest": "29.5.11"
  }
}"#;

// v8.4.2: axios pinned version for TypeScript HTTP client tasks
#[allow(dead_code)] // v8.4.2: pinned axios version for TypeScript HTTP client scaffold tasks
const AXIOS_VERSION: &str = "1.6.7";

const TSCONFIG_JSON: &str = r#"{
  "compilerOptions": {
    "target": "ES2020",
    "module": "commonjs",
    "lib": ["ES2020"],
    "strict": true,
    "esModuleInterop": true,
    "outDir": "./dist",
    "rootDir": "./",
    "types": ["jest", "node"]
  },
  "include": ["**/*.ts"],
  "exclude": ["node_modules", "dist"]
}"#;

//
pub async fn prepare(workspace: &Path, goal: &str, replay_mode: bool) -> ScaffoldResult {
    if replay_mode {
        return prepare_from_cache(workspace, goal).await;
    }

    let parsed = goal_parser::parse(workspace, goal);
    let kind = parsed.kind.clone();

    match &kind {
        ProjectKind::TypeScript => scaffold_typescript(workspace, &parsed.extra_deps).await,
        ProjectKind::Python => scaffold_python(workspace, &parsed.extra_deps).await,
        ProjectKind::Unknown => ScaffoldResult {
            kind,
            ready: false,
            logic_hint: String::new(),
            files_created: vec![],
        },
        _ => ScaffoldResult {
            kind,
            ready: false,
            logic_hint: String::new(),
            files_created: vec![],
        },
    }
}

pub fn get_cache_dir() -> std::path::PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("~/.cache"))
        .join("sel-agent/scaffold")
}

/// Single source of truth for distribution -> import-module mapping.
fn python_module_name_for_dep(dep: &str) -> String {
    crate::python_env::import_name(dep)
}

async fn restore_python_venv_from_path(
    cached_venv: &Path,
    workspace: &Path,
    extra_deps: &[String],
    replay_mode: bool,
) -> Result<Vec<String>, String> {
    if !(cached_venv.exists() && cached_venv.join("bin/pytest").exists()) {
        let msg = if replay_mode {
            "REPLAY_ENV_MISMATCH: cached Python venv unavailable during replay".to_string()
        } else {
            "cached Python venv unavailable".to_string()
        };
        return Err(msg);
    }

    let target = workspace.join("venv");
    if !target.exists() {
        std::os::unix::fs::symlink(cached_venv, &target).map_err(|e| {
            format!("REPLAY_ENV_MISMATCH: cannot link cached Python venv into workspace: {e}")
        })?;
        println!("   ⚡ Scaffold cache hit: venv symlinked");
    }

    if !extra_deps.is_empty() {
        let mut missing_deps = vec![];
        for dep in extra_deps {
            let module_name = python_module_name_for_dep(dep);
            // م‑١: لا ثقة تلقائية بمحتوى المساحة. إن لم تُطابق الأداة الكاشَ المتحقق ⇒ خطأ صريح.
            if crate::executor::tool_trust::verify(&workspace.join("venv/bin/python3")).is_err() {
                crate::executor::tool_trust::trust_only_if_matches_source(workspace, cached_venv)
                    .map_err(|e| format!("REPLAY_ENV_MISMATCH: {e}"))?;
            }
            let out = env_policy::tokio_cmd(Class::Infra, "venv/bin/python3")
                .args(["-c", &format!("import {}", module_name)])
                .current_dir(workspace)
                .output()
                .await;

            if !out.map(|o| o.status.success()).unwrap_or(false) {
                missing_deps.push(dep.clone());
            }
        }

        if !missing_deps.is_empty() {
            if replay_mode {
                let msg = if missing_deps.len() == 1 {
                    format!(
                        "REPLAY_ENV_MISMATCH: python package '{}' missing from cached venv during replay",
                        missing_deps[0]
                    )
                } else {
                    format!(
                        "REPLAY_ENV_MISMATCH: python packages missing from cached venv during replay: {}",
                        missing_deps.join(", ")
                    )
                };
                return Err(msg);
            }

            println!(
                "    Cache hit: installing missing extra deps: {}",
                missing_deps.join(", ")
            );
            let mut pip_args = vec!["install", "-q"];
            let extra_refs: Vec<&str> = missing_deps.iter().map(|s| s.as_str()).collect();
            pip_args.extend(extra_refs);
            crate::executor::tool_trust::verify(&workspace.join("venv/bin/pip"))
                .map_err(|e| format!("scaffold: untrusted venv pip: {e}"))?;
            let _ = env_policy::tokio_cmd(Class::Infra, "venv/bin/pip")
                .args(&pip_args)
                .current_dir(workspace)
                .output()
                .await;
        }
    }

    Ok(vec!["venv".to_string()])
}

/// Resolve a verified profile for `spec` under `cache_root` and attach it.
/// A legacy `python/venv` without a manifest is never accepted.
async fn restore_verified_profile(
    cache_root: &Path,
    spec: &crate::python_env::PythonEnvSpec,
    workspace: &Path,
    extra_deps: &[String],
    replay_mode: bool,
) -> Result<Vec<String>, String> {
    // بند 92(ج): الحصانة الكاملة لمسارات python_env مشروطة بأن يكون الكاش
    // **خارج** مساحة الوكيل — لو دخلها صارت استدعاءاتها الخمسة ثغرات صامتة.
    // الفحص حيث توجد القيمتان معاً (الكاش والمساحة)، لا بالتخمين داخل الوحدة.
    crate::executor::tool_trust::assert_cache_outside_workspace(cache_root, workspace)?;
    let profile = crate::python_env::profile_dir(cache_root, spec);
    let venv = crate::python_env::verify_profile(&profile, spec)?;
    restore_python_venv_from_path(&venv, workspace, extra_deps, replay_mode).await
}

fn host_python_tag() -> Result<String, String> {
    crate::python_env::detect_python_tag(Path::new("python3"))
        .map_err(|e| format!("REPLAY_ENV_MISMATCH: {e}"))
}

/// Scaffold path (bench --suite all): base profile + goal-inferred extras.
pub async fn restore_python_venv_from_cache(
    workspace: &Path,
    extra_deps: &[String],
    replay_mode: bool,
) -> Result<Vec<String>, String> {
    let tag = host_python_tag()?;
    let refs: Vec<&str> = extra_deps.iter().map(String::as_str).collect();
    let spec = crate::python_env::scaffold_spec_with_extras(&tag, &refs);
    restore_verified_profile(&get_cache_dir(), &spec, workspace, extra_deps, replay_mode).await
}

/// Benchmark-case path (bench-swe / bench-sel): pinned pytest + case extras only.
pub async fn restore_python_case_venv_from_cache(
    workspace: &Path,
    extra_deps: &[String],
    replay_mode: bool,
) -> Result<Vec<String>, String> {
    let tag = host_python_tag()?;
    let refs: Vec<&str> = extra_deps.iter().map(String::as_str).collect();
    let spec = crate::python_env::case_spec(&tag, &refs);
    restore_verified_profile(&get_cache_dir(), &spec, workspace, extra_deps, replay_mode).await
}

async fn prepare_from_cache(workspace: &Path, goal: &str) -> ScaffoldResult {
    let cache_dir = get_cache_dir();
    let parsed = goal_parser::parse(workspace, goal);

    match &parsed.kind {
        ProjectKind::TypeScript => {
            let pkg_path = workspace.join("package.json");
            let pkg_content = if pkg_path.exists() {
                normalize_existing_package_json(&pkg_path)
            } else {
                PACKAGE_JSON_TS.to_string()
            };
            std::fs::write(&pkg_path, &pkg_content).ok();

            let ts_path = workspace.join("tsconfig.json");
            if !ts_path.exists() {
                std::fs::write(&ts_path, TSCONFIG_JSON).ok();
            }

            // FIX H-08: only remove jest.config.js if package.json already has jest config
            // removing it unconditionally breaks workspaces that rely on jest.config.js
            let jest_cfg = workspace.join("jest.config.js");
            let jest_cfg_ts = workspace.join("jest.config.ts");
            let pkg_has_jest_config = std::fs::read_to_string(workspace.join("package.json"))
                .ok()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
                .map(|v| v.get("jest").is_some())
                .unwrap_or(false);
            if pkg_has_jest_config {
                std::fs::remove_file(&jest_cfg).ok();
                std::fs::remove_file(&jest_cfg_ts).ok();
            }

            let cached_nm = cache_dir.join("node/node_modules");
            if cached_nm.exists() {
                let target = workspace.join("node_modules");
                if !target.exists() {
                    let _ = std::os::unix::fs::symlink(&cached_nm, &target);
                    println!("   ⚡ Scaffold cache hit: node_modules symlinked");
                }
                let mut created = vec!["package.json".to_string(), "node_modules".to_string()];
                if ts_path.exists() {
                    created.push("tsconfig.json".to_string());
                }
                if !parsed.extra_deps.is_empty() {
                    // v7.5.7: Offline Replay Check - only install if missing
                    let mut missing_deps = vec![];
                    for dep in &parsed.extra_deps {
                        let pkg_name = if dep.starts_with('@') {
                            dep.clone()
                        } else {
                            dep.split('@').next().unwrap_or(dep).to_string()
                        };
                        if !workspace.join("node_modules").join(&pkg_name).exists() {
                            missing_deps.push(dep.clone());
                        }
                    }

                    if !missing_deps.is_empty() {
                        println!(
                            "    Cache hit: installing missing extra deps: {}",
                            missing_deps.join(", ")
                        );
                        let mut args = vec!["install", "--no-save"];
                        let extra_refs: Vec<&str> =
                            missing_deps.iter().map(|s| s.as_str()).collect();
                        args.extend(extra_refs);
                        let _ = env_policy::tokio_cmd(Class::Infra, "npm")
                            .args(&args)
                            .current_dir(workspace)
                            .output()
                            .await;
                    }
                }
                return ScaffoldResult {
                    kind: ProjectKind::TypeScript,
                    ready: true,
                    logic_hint: build_ts_logic_hint(workspace),
                    files_created: created,
                };
            }
            let res = scaffold_typescript(workspace, &parsed.extra_deps).await;
            if workspace.join("node_modules").exists() && res.ready {
                if let Some(parent) = cached_nm.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = env_policy::tokio_cmd(Class::Infra, "rm")
                    .args(["-rf", cached_nm.to_str().unwrap_or_default()])
                    .output()
                    .await;
                let _ = env_policy::tokio_cmd(Class::Infra, "cp")
                    .args(["-R", "node_modules", cached_nm.to_str().unwrap_or_default()])
                    .current_dir(workspace)
                    .output()
                    .await;
            }
            res
        }
        ProjectKind::Python => {
            match restore_python_venv_from_cache(workspace, &parsed.extra_deps, true).await {
                Ok(created) => ScaffoldResult {
                    kind: ProjectKind::Python,
                    ready: true,
                    logic_hint: build_py_logic_hint(workspace),
                    files_created: created,
                },
                Err(msg) => ScaffoldResult {
                    kind: ProjectKind::Python,
                    ready: false,
                    logic_hint: msg,
                    files_created: vec![],
                },
            }
        }
        _ => {
            // For other types, or if Unknown, fallback to normal prepare
            let kind = parsed.kind.clone();
            match &kind {
                ProjectKind::TypeScript => scaffold_typescript(workspace, &parsed.extra_deps).await,
                ProjectKind::Python => scaffold_python(workspace, &parsed.extra_deps).await,
                _ => ScaffoldResult {
                    kind,
                    ready: false,
                    logic_hint: String::new(),
                    files_created: vec![],
                },
            }
        }
    }
}

// detect_kind moved to goal_parser.rs  v6.5

//  Scaffold TypeScript
async fn scaffold_typescript(workspace: &Path, extra_deps: &[String]) -> ScaffoldResult {
    println!("   🏗  Scaffold: TypeScript environment");
    let mut created = vec![];

    // 1) package.json
    let pkg_path = workspace.join("package.json");
    let pkg_content = if pkg_path.exists() {
        //
        normalize_existing_package_json(&pkg_path)
    } else {
        PACKAGE_JSON_TS.to_string()
    };
    std::fs::write(&pkg_path, &pkg_content).ok();
    println!("   ✅ package.json ready (pinned TS stack)");
    created.push("package.json".to_string());

    // 2) tsconfig.json
    let ts_path = workspace.join("tsconfig.json");
    if !ts_path.exists() {
        std::fs::write(&ts_path, TSCONFIG_JSON).ok();
        println!("   ✅ tsconfig.json ready");
        created.push("tsconfig.json".to_string());
    } else {
        println!("   ⏭  tsconfig.json exists  skip");
    }

    // FIX H-08: only remove jest.config.js if package.json has jest config
    let jest_cfg = workspace.join("jest.config.js");
    let jest_cfg_ts = workspace.join("jest.config.ts");
    let pkg_has_jest = std::fs::read_to_string(workspace.join("package.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .map(|v| v.get("jest").is_some())
        .unwrap_or(false);
    if pkg_has_jest {
        for cfg in [&jest_cfg, &jest_cfg_ts] {
            if cfg.exists() {
                std::fs::remove_file(cfg).ok();
                println!(
                    "     Removed {:?}  config in package.json only",
                    cfg.file_name().unwrap_or_default()
                );
            }
        }
    } else {
        eprintln!("[TRACE] H-08: jest.config.js preserved (package.json has no jest config)");
    }

    // 4) npm install  pinned stack
    let node_modules = workspace.join("node_modules");
    if !node_modules.exists() {
        println!("   📦 Installing pinned TS stack...");
        let mut npm_args: Vec<&str> = vec!["install", "--save-dev"];
        let ts_deps: Vec<&str> = TS_JEST_DEPS.split_whitespace().collect();
        npm_args.extend_from_slice(&ts_deps);

        // v7.5.8: Pre-install common benchmark deps so the cache is fully offline-capable
        let common_bench_deps = ["express", "@types/express", "supertest", "@types/supertest"];
        npm_args.extend_from_slice(&common_bench_deps);

        let extra_refs: Vec<&str> = extra_deps.iter().map(|s| s.as_str()).collect();
        npm_args.extend_from_slice(&extra_refs);
        if !extra_deps.is_empty() {
            println!("   📦 Extra deps: {}", extra_deps.join(", "));
        }
        let mut last_err = String::new();
        let mut installed = false;

        for attempt in 1..=3 {
            if attempt > 1 {
                println!("   🔁 npm install retry {}/3...", attempt);
                tokio::time::sleep(tokio::time::Duration::from_secs(attempt as u64)).await;
            }

            let out = env_policy::tokio_cmd(Class::Infra, "npm")
                .args(&npm_args)
                .current_dir(workspace)
                .output()
                .await;

            match out {
                Ok(o) if o.status.success() => {
                    println!("   ✅ Dependencies installed (pinned)");
                    created.push("node_modules".to_string());
                    installed = true;
                    break;
                }
                Ok(o) => {
                    let err = String::from_utf8_lossy(&o.stderr);
                    let out_s = String::from_utf8_lossy(&o.stdout);
                    last_err = format!(
                        "npm install failed with status {} | stderr: {} | stdout: {}",
                        o.status,
                        err.chars().take(300).collect::<String>(),
                        out_s.chars().take(200).collect::<String>()
                    );
                    eprintln!(
                        "    TypeScript Scaffold WARN: npm install attempt {}/3 failed with status {}",
                        attempt,
                        o.status
                    );
                    eprintln!("    Details: {}", err.chars().take(200).collect::<String>());
                }
                Err(e) => {
                    last_err = format!("npm install error: {}", e);
                    eprintln!(
                        "    TypeScript Scaffold WARN: npm install attempt {}/3 errored: {}",
                        attempt, e
                    );
                }
            }
        }

        if !installed {
            eprintln!("    TypeScript Scaffold FATAL: npm install failed after retries");
            return ScaffoldResult {
                kind: ProjectKind::TypeScript,
                ready: false,
                logic_hint: last_err,
                files_created: created,
            };
        }
    } else {
        println!("   ⏭  node_modules exists  skip install");
    }

    ScaffoldResult {
        kind: ProjectKind::TypeScript,
        ready: true,
        logic_hint: build_ts_logic_hint(workspace),
        files_created: created,
    }
}

//  Scaffold Python
async fn scaffold_python(workspace: &Path, extra_deps: &[String]) -> ScaffoldResult {
    println!("   🏗  Scaffold: Python environment");
    let mut created = vec![];

    // 1) venv
    let venv = workspace.join("venv");
    if !venv.exists() {
        println!("   📦 Creating venv...");
        let out = env_policy::tokio_cmd(Class::Infra, "python3")
            .args(["-m", "venv", "venv"])
            .current_dir(workspace)
            .output()
            .await;

        if out.map(|o| o.status.success()).unwrap_or(false) {
            println!("   ✅ venv created");
            created.push("venv".to_string());

            // 2) pytest — المحرك أنشأ الـvenv للتوّ ⇒ البصمة تُؤخذ الآن.
            // SANCTIONED(creation): الثقة الأولى بعد إنشاء المحرك للـvenv.
            crate::executor::tool_trust::trust_workspace_toolchain(workspace);
            if crate::executor::tool_trust::verify(&workspace.join("venv/bin/pip")).is_err() {
                println!("   ⚠  scaffold: venv pip untrusted — install step skipped");
            }
            let pip_out =
                if crate::executor::tool_trust::verify(&workspace.join("venv/bin/pip")).is_ok() {
                    env_policy::tokio_cmd(Class::Infra, "venv/bin/pip")
                        .args([
                            "install",
                            "pytest==8.1.1",
                            "pytest-cov==5.0.0",
                            "flask",
                            "fastapi",
                            "uvicorn[standard]",
                            "httpx",
                            "requests",
                            "-q",
                        ])
                        .current_dir(workspace)
                        .output()
                        .await
                } else {
                    env_policy::tokio_cmd(Class::Infra, "true").output().await
                };
            crate::executor::tool_trust::refresh_trusted(workspace);

            match pip_out {
                Ok(o) if o.status.success() => {
                    println!("   ✅ pytest & common benchmark deps installed (pinned)");
                }
                Ok(o) => {
                    let err = String::from_utf8_lossy(&o.stderr);
                    eprintln!(
                        "    Python Scaffold FATAL: pip install failed with status {}",
                        o.status
                    );
                    eprintln!("    Details: {}", err.chars().take(200).collect::<String>());
                    return ScaffoldResult {
                        kind: ProjectKind::Python,
                        ready: false,
                        logic_hint: format!("pip install failed: {}", err),
                        files_created: created,
                    };
                }
                Err(e) => {
                    eprintln!("    Python Scaffold FATAL: pip install failed: {}", e);
                    return ScaffoldResult {
                        kind: ProjectKind::Python,
                        ready: false,
                        logic_hint: format!("pip install error: {}", e),
                        files_created: created,
                    };
                }
            }

            //  extra_deps  GoalParser
            if !extra_deps.is_empty() {
                println!("   📦 Installing extra deps: {}", extra_deps.join(", "));
                let mut pip_args = vec!["install", "-q"];
                let extra_refs: Vec<&str> = extra_deps.iter().map(|s| s.as_str()).collect();
                pip_args.extend_from_slice(&extra_refs);
                let pip_out2 =
                    if crate::executor::tool_trust::verify(&workspace.join("venv/bin/pip")).is_ok()
                    {
                        env_policy::tokio_cmd(Class::Infra, "venv/bin/pip")
                            .args(&pip_args)
                            .current_dir(workspace)
                            .output()
                            .await
                    } else {
                        println!("   ⚠  scaffold: venv pip untrusted — extra deps skipped");
                        env_policy::tokio_cmd(Class::Infra, "true").output().await
                    };
                crate::executor::tool_trust::refresh_trusted(workspace);
                match pip_out2 {
                    Ok(o) if o.status.success() => println!("   ✅ Extra deps installed"),
                    Ok(o) => println!(
                        "     Extra deps warning: {}",
                        String::from_utf8_lossy(&o.stderr)
                            .chars()
                            .take(200)
                            .collect::<String>()
                    ),
                    Err(e) => println!("   ❌ Extra deps failed: {}", e),
                }
            }
        }
    } else {
        println!("   ⏭  venv exists  skip");
    }

    ScaffoldResult {
        kind: ProjectKind::Python,
        ready: true,
        logic_hint: build_py_logic_hint(workspace),
        files_created: created,
    }
}

//   package.json
fn normalize_existing_package_json(path: &Path) -> String {
    let src = std::fs::read_to_string(path).unwrap_or_default();
    if let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&src) {
        // FIX H-08: add jest config only if not already present
        if v.get("jest").is_none() {
            v["jest"] = serde_json::json!({
                "preset": "ts-jest",
                "testEnvironment": "node",
                "testMatch": ["**/*.test.ts"]
            });
        }

        // FIX H-08: scripts — only set if missing
        if v["scripts"]["test"].is_null() || v["scripts"]["test"] == "" {
            v["scripts"]["test"] = serde_json::json!("jest");
        }
        if v["scripts"]["build"].is_null() || v["scripts"]["build"] == "" {
            v["scripts"]["build"] = serde_json::json!("tsc");
        }

        // FIX H-08: MERGE devDependencies — do NOT replace existing ones
        let pinned = serde_json::json!({
            "typescript": "5.3.3",
            "ts-jest": "29.1.1",
            "jest": "29.7.0",
            "@types/jest": "29.5.11"
        });
        if let Some(pinned_map) = pinned.as_object() {
            let dev_deps = v["devDependencies"]
                .as_object_mut()
                .map(|m| m.clone())
                .unwrap_or_default();
            let mut merged = serde_json::Map::new();
            // existing deps first (preserved)
            for (k, val) in &dev_deps {
                merged.insert(k.clone(), val.clone());
            }
            // pinned deps fill gaps only
            for (k, val) in pinned_map {
                merged.entry(k.clone()).or_insert_with(|| val.clone());
            }
            v["devDependencies"] = serde_json::Value::Object(merged);
        }

        // FIX H-08: preserve "type":"module" — do NOT remove it
        // ts-jest supports ESM; removing "type" breaks user's module setup

        return serde_json::to_string_pretty(&v).unwrap_or(PACKAGE_JSON_TS.to_string());
    }
    PACKAGE_JSON_TS.to_string()
}

//  Logic Hints  LLM
fn build_ts_logic_hint(workspace: &Path) -> String {
    let files: Vec<String> = std::fs::read_dir(workspace)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| n.ends_with(".ts") && !n.ends_with(".test.ts"))
                .collect()
        })
        .unwrap_or_default();

    let existing = if files.is_empty() {
        String::new()
    } else {
        format!("\nExisting TS files: {}", files.join(", "))
    };

    format!(
        "\n[SCAFFOLD READY  TypeScript]\n\
        Environment is fully configured. Do NOT create or modify:\n\
        - package.json (ready with pinned deps + jest config)\n\
        - tsconfig.json (ready)\n\
        - jest.config.js (not needed  config is in package.json)\n\
        - node_modules (installed)\n\
        Your job: write ONLY .ts files (TypeScript). NEVER write .js files.\n\
        Jest testMatch is: **/*.test.ts  .js files will NOT be found by Jest.\n\
        RULE: Every source file must end in .ts, every test file must end in .test.ts\n\
        Test command: npm test{}\n",
        existing
    )
}

fn build_py_logic_hint(workspace: &Path) -> String {
    format!(
        "\n[SCAFFOLD READY  Python]\n\
        Environment is fully configured. Do NOT create venv or install pytest.\n\
        venv is at: {}/venv\n\
        pytest is installed and ready.\n\
        Your job: write ONLY the logic .py files and test files.\n\
        Test command: venv/bin/pytest -v --tb=short\n",
        workspace.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use tempfile::tempdir;

    fn block_on<F: std::future::Future>(fut: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime")
            .block_on(fut)
    }

    fn write_fake_cached_python_venv(
        cache_root: &Path,
        importable_modules: &[&str],
    ) -> std::path::PathBuf {
        let cached_venv = cache_root.join("python/venv");
        let bin_dir = cached_venv.join("bin");
        std::fs::create_dir_all(&bin_dir).expect("test setup/use should succeed");

        let pytest = bin_dir.join("pytest");
        std::fs::write(&pytest, "#!/bin/sh\nexit 0\n").expect("test setup/use should succeed");

        let python = bin_dir.join("python3");
        let mut script = String::from("#!/bin/sh\ncase \"$2\" in\n");
        for module in importable_modules {
            script.push_str(&format!("  \"import {}\") exit 0 ;;\n", module));
        }
        script.push_str("  *) exit 1 ;;\nesac\n");
        std::fs::write(&python, script).expect("test setup/use should succeed");

        for path in [&pytest, &python] {
            let mut perms = std::fs::metadata(path)
                .expect("test setup/use should succeed")
                .permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(path, perms).expect("test setup/use should succeed");
        }

        cached_venv
    }

    #[test]
    fn restore_python_venv_from_cache_succeeds_when_all_deps_cached() {
        let workspace = tempdir().expect("test setup/use should succeed");
        let cache_root = tempdir().expect("test setup/use should succeed");
        let cached_venv = write_fake_cached_python_venv(cache_root.path(), &["requests"]);

        let created = block_on(restore_python_venv_from_path(
            &cached_venv,
            workspace.path(),
            &[String::from("requests")],
            true,
        ))
        .expect("expected cached replay env to restore successfully");

        assert_eq!(created, vec!["venv".to_string()]);
        assert!(workspace.path().join("venv/bin/pytest").exists());
    }

    #[test]
    fn restore_python_venv_from_cache_fails_loudly_when_dep_missing_in_replay() {
        let workspace = tempdir().expect("test setup/use should succeed");
        let cache_root = tempdir().expect("test setup/use should succeed");
        let cached_venv = write_fake_cached_python_venv(cache_root.path(), &[]);

        let err = block_on(restore_python_venv_from_path(
            &cached_venv,
            workspace.path(),
            &[String::from("requests")],
            true,
        ))
        .expect_err("expected replay env mismatch when dep is missing from cached venv");

        assert!(err.contains("REPLAY_ENV_MISMATCH"));
        assert!(err.contains("requests"));
    }

    #[test]
    fn restore_python_venv_from_cache_returns_err_when_no_cache_exists() {
        let workspace = tempdir().expect("test setup/use should succeed");
        let cache_root = tempdir().expect("test setup/use should succeed");
        let missing_cached_venv = cache_root.path().join("python/venv");

        let err = block_on(restore_python_venv_from_path(
            &missing_cached_venv,
            workspace.path(),
            &[],
            true,
        ))
        .expect_err("expected replay env mismatch when no cached venv exists");

        assert!(err.contains("REPLAY_ENV_MISMATCH"));
        assert!(err.contains("cached Python venv unavailable"));
    }

    fn write_fake_profile(cache_root: &Path, spec: &crate::python_env::PythonEnvSpec) {
        use crate::python_env::{profile_dir, EnvManifest, ENV_SCHEMA};
        let dir = profile_dir(cache_root, spec);
        std::fs::create_dir_all(dir.join("venv/bin")).expect("profile");
        std::fs::write(dir.join("venv/bin/pytest"), b"fixture").expect("pytest");
        let m = EnvManifest {
            schema: ENV_SCHEMA,
            fingerprint: spec.fingerprint(),
            platform: crate::python_env::PythonEnvSpec::platform(),
            python_tag: spec.python_tag.clone(),
            packages: spec.packages.clone(),
            resolved: vec![],
        };
        std::fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec(&m).expect("json"),
        )
        .expect("manifest");
    }

    #[test]
    fn verified_resolver_attaches_matching_profile() {
        let ws = tempdir().expect("ws");
        let cache = tempdir().expect("cache");
        let spec = crate::python_env::case_spec("py312", &[]);
        write_fake_profile(cache.path(), &spec);
        block_on(restore_verified_profile(
            cache.path(),
            &spec,
            ws.path(),
            &[],
            true,
        ))
        .expect("verified profile attaches");
        assert!(ws.path().join("venv/bin/pytest").exists());
    }

    #[test]
    fn verified_resolver_rejects_legacy_python_venv_layout() {
        let ws = tempdir().expect("ws");
        let cache = tempdir().expect("cache");
        // Legacy layout the old code accepted: python/venv/bin/pytest, no manifest.
        write_fake_cached_python_venv(cache.path(), &[]);
        let spec = crate::python_env::case_spec("py312", &[]);
        let err = block_on(restore_verified_profile(
            cache.path(),
            &spec,
            ws.path(),
            &[],
            true,
        ))
        .expect_err("legacy layout must be rejected");
        assert!(err.contains("REPLAY_ENV_MISMATCH"));
        assert!(
            err.contains("provision-python-environments"),
            "not actionable: {err}"
        );
        assert!(!ws.path().join("venv").exists());
    }

    #[test]
    fn bug_case_restore_maps_pytest_asyncio_import_name() {
        let ws = tempdir().expect("ws");
        let cache = tempdir().expect("cache");
        // The cached venv CAN import pytest_asyncio (module name).
        let cached = write_fake_cached_python_venv(cache.path(), &["pytest_asyncio"]);
        // The case declares the DISTRIBUTION name.
        let res = block_on(restore_python_venv_from_path(
            &cached,
            ws.path(),
            &[String::from("pytest-asyncio")],
            true,
        ));
        assert!(
            res.is_ok(),
            "distribution 'pytest-asyncio' must be checked as module 'pytest_asyncio': {res:?}"
        );
    }
}
