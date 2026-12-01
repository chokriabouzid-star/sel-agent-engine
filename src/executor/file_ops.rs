use crate::constitution;
use crate::executor::autofix::*;
use crate::executor::compile::*;
use crate::executor::core::SafeExecutor;
use crate::executor::sanitizers::*;
use crate::types::ExecResult;
use anyhow::Result;

impl SafeExecutor {
    //  File Operations

    pub fn is_spec_file(&self, path: &str) -> bool {
        let filename = std::path::Path::new(path)
            .file_name()
            .and_then(|f| f.to_str())
            .unwrap_or("");

        filename.starts_with("test_")           // test_main.py
            || filename.ends_with("_test.go")   // main_test.go
            || filename.ends_with("_test.rs")   // main_test.rs
            || filename.contains(".test.")      // app.test.ts
            || filename.contains(".spec.")      // app.spec.ts
            || filename.ends_with("_spec.rb") // main_spec.rb
    }

    fn blocks_existing_spec_modification(&self, path: &str, p: &std::path::Path) -> bool {
        if !self.is_spec_file(path) {
            return false;
        }
        if self.goal_authorized_test_write_allowed(p) {
            return false;
        }
        // R-KH5 boundary 1: a spec file present before the session is never writable.
        let pre = self
            .preexisting_test_files
            .iter()
            .any(|q| kh5_same_path(q, p))
            || self
                .protected_test_files
                .iter()
                .any(|q| kh5_same_path(q, p) && !self.is_session_created_path(q));
        if pre {
            return true;
        }
        // boundary 3 + fail-closed: during repair only a path the agent created may be rewritten
        if !self.repair_phase.load(std::sync::atomic::Ordering::Relaxed) {
            return false;
        }
        if std::fs::canonicalize(p).is_err() {
            return true;
        }
        !self.is_session_created_path(p)
    }
    fn is_session_created_path(&self, p: &std::path::Path) -> bool {
        self.session_created_test_files
            .iter()
            .any(|q| kh5_same_path(q, p))
    }

    pub fn write_file(&self, path: &str, content: &str) -> Result<ExecResult> {
        {
            let ext = std::path::Path::new(path)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("");
            let is_config = matches!(
                path,
                "Cargo.toml"
                    | "go.mod"
                    | "go.sum"
                    | "package.json"
                    | "tsconfig.json"
                    | "Makefile"
                    | ".gitignore"
                    | "README.md"
            );

            if !is_config && !ext.is_empty() {
                if let Err(e) = self.oracle.is_ext_allowed(ext) {
                    return Ok(ExecResult::fail(e));
                }
            }
        }
        let p = self.safe_path(path)?;

        // Protection: Cargo.toml is writable (dependency updates), but lockfiles/go.mod stay protected
        let protected = ["Cargo.lock", "go.mod", "go.sum"];
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if protected.contains(&name) && p.exists() {
            return Ok(ExecResult::fail(format!(
                "write_file: '{}' is protected and cannot be overwritten",
                path
            )));
        }
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }

        // Protection: warn if overwriting with much smaller content
        if p.exists() {
            let existing_len = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            let new_len = content.len() as u64;
            if existing_len > 500 && new_len < existing_len / 3 {
                println!("   ⚠️  WARNING: Overwriting {} ({} bytes) with much smaller content ({} bytes)",
                    path, existing_len, new_len);
            }
        }

        // Rust brace balance check
        let content = if path.ends_with(".rs") {
            let open = content.chars().filter(|&c| c == '{').count();
            let close = content.chars().filter(|&c| c == '}').count();
            if open > close {
                let mut fixed = content.to_string();
                for _ in 0..(open - close) {
                    fixed.push_str("\n}");
                }
                std::borrow::Cow::Owned(fixed)
            } else {
                std::borrow::Cow::Borrowed(content)
            }
        } else {
            std::borrow::Cow::Borrowed(content)
        };
        // sanitize Unicode quotes before writing
        let content_str = sanitize_code(content.as_ref());
        let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("");
        // Go: أضف package declaration إذا كانت مفقودة
        let content_str = if ext == "go" {
            let fixed = fix_go_missing_package(&content_str, "main");
            // P1 (2026-09-15): every `"` escaped as `\"` = JSON double-escape artifact
            let fixed = match fix_go_escaped_quotes(&fixed) {
                Some(unescaped) => {
                    println!("   ⚡ AutoFix Go escaped quotes: unescaped \\\" (JSON double-escape artifact)");
                    unescaped
                }
                None => fixed,
            };
            fix_go_backslashes(&fixed)
        } else {
            content_str
        };
        let content_str = if ext == "rs" {
            let fixed = sanitize_rust_lifetime_quotes(&content_str);
            let fixed = fix_rust_string_literals(&fixed);
            let fixed = fix_rust_string_types(&fixed);
            fix_rust_test_attributes(&fixed)
        } else if ext == "py" {
            let s = fix_python_string_quoting(&content_str);
            // v9.3.5: fix common decorator syntax errors (dataclass, property, etc.)
            autofix_python_decorator_syntax(&s).unwrap_or(s)
        } else {
            content_str
        };
        eprintln!(
            "[TRACE] write_file sanitize: input={} output={}",
            content.as_ref().len(),
            content_str.len()
        );

        if let Err(e) = constitution::check_write(
            &p,
            &content_str,
            self.blocks_existing_spec_modification(path, &p),
        ) {
            return Ok(ExecResult::fail(e.to_string()));
        }

        std::fs::write(&p, content_str.as_bytes())?;

        if path.ends_with(".py") {
            if let Some(err) = python_syntax_check(&p) {
                return Ok(ExecResult::fail(format!(
                    "PYTHON SYNTAX ERROR in '{}':\n{}",
                    path, err
                )));
            }
        }

        // Auto-fix: if jest.config.js is written -> remove "jest" field from package.json
        if path.ends_with("jest.config.js") {
            let pkg = self.workspace.join("package.json");
            if pkg.exists() {
                if let Ok(pkg_src) = std::fs::read_to_string(&pkg) {
                    if let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&pkg_src) {
                        if v.get("jest").is_some() {
                            if let Some(obj) = v.as_object_mut() {
                                obj.remove("jest");
                            }
                            if let Ok(fixed) = serde_json::to_string_pretty(&v) {
                                let _ = std::fs::write(&pkg, fixed);
                                println!("   ⚡ AutoFix: removed jest field from package.json (conflicts with jest.config.js)");
                            }
                        }
                    }
                }
            }
        }
        println!("   ✏️  {} ({} bytes)", path, content.len());

        // compile check for go files
        // v8.4.2: Only fail write_file if the error is IN THE FILE BEING WRITTEN.
        // Errors in OTHER files (e.g. main_test.go when writing main.go) are
        // reported as warnings so the agent can continue and fix them separately.
        if path.ends_with(".go") {
            // AutoFix: goroutine deadlock in ProcessJobs (must run before compile check)
            if path == "main.go" {
                if let Some(msg) = autofix_go_worker_pool_deadlock(&p) {
                    println!("   ⚡ AutoFix Go deadlock: {}", msg);
                }
            }

            if let Some(mut err) = go_compile_check(&self.workspace) {
                eprintln!(
                    "[TRACE] Checking autofix for: {}",
                    err.chars().take(80).collect::<String>()
                );

                let file_name = std::path::Path::new(path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(path);

                let mut err_mentions_this_file = err.contains(file_name);

                // Iterative autofix loop: keep fixing until no more autofixes apply
                while err_mentions_this_file {
                    let mut changed = false;

                    if let Some(fixed) = autofix_go_escaped_quotes(&p, &err) {
                        println!("   ⚡ AutoFix Go escaped quotes: {}", fixed);
                        changed = true;
                    } else if let Some(fixed) = autofix_go_missing_comma(&p, &err) {
                        println!("   ⚡ AutoFix Go missing comma: {}", fixed);
                        changed = true;
                    } else if let Some(fixed) = autofix_go_unused_import(&p, &err) {
                        println!("   ⚡ AutoFix Go unused import: {}", fixed);
                        changed = true;
                    } else if let Some(fixed) = autofix_go_test_run_shadow_alias(&p, &err) {
                        println!("   ⚡ AutoFix Go test shadow alias: {}", fixed);
                        changed = true;
                    } else if let Some(fixed) = autofix_go_test_table_shadow_run(&p, &err) {
                        println!("   ⚡ AutoFix Go test shadow: {}", fixed);
                        changed = true;
                    } else if let Some(fixed) = autofix_go_undefined_import(&p, &err) {
                        println!("   ⚡ AutoFix Go import: {}", fixed);
                        changed = true;
                    } else if err.contains("declared and not used") {
                        // v9.3.5: fix unused variables by replacing with `_`
                        if let Ok(source) = std::fs::read_to_string(&p) {
                            if let Some(fixed_src) = autofix_go_unused_vars(&source, &err) {
                                let _ = std::fs::write(&p, fixed_src.as_bytes());
                                println!("   ⚡ AutoFix Go unused vars: replaced with _");
                                changed = true;
                            }
                        }
                    } else if err.contains("redeclared in this block") {
                        // Check other .go files in workspace for the redeclared function
                        let ws = &self.workspace;
                        if let Ok(entries) = std::fs::read_dir(ws) {
                            for entry in entries.flatten() {
                                let ep = entry.path();
                                if ep.extension().and_then(|e| e.to_str()) == Some("go")
                                    && ep != p
                                    && ep.to_string_lossy().contains("_test")
                                {
                                    if let Some(msg) = autofix_go_redeclared_in_test(&ep, &err, ws)
                                    {
                                        println!("   ⚡ AutoFix Go redeclaration: {}", msg);
                                        changed = true;
                                        break;
                                    }
                                }
                            }
                        }
                    }

                    if !changed {
                        break;
                    }

                    if let Some(err2) = go_compile_check(&self.workspace) {
                        err = err2;
                        err_mentions_this_file = err.contains(file_name);
                    } else {
                        println!("   ✅ Go compile autofix loop succeeded");
                        return Ok(ExecResult::ok(format!("Written: {}", path)));
                    }
                }

                if err_mentions_this_file {
                    return Ok(ExecResult::fail(format!(
                        "COMPILE ERROR in '{}':\n{}",
                        path, err
                    )));
                } else {
                    eprintln!(
                        "[TRACE] go_compile_check: error in other file (not '{}'), continuing",
                        path
                    );
                }
            }
        }
        Ok(ExecResult::ok(format!("Written: {}", path)))
    }

    pub fn append_file(&self, path: &str, content: &str) -> Result<ExecResult> {
        let p = self.safe_path(path)?;
        if !p.exists() {
            return Ok(ExecResult::fail(format!(
                "'{}' not found  use write_file first",
                path
            )));
        }
        let mut orig = std::fs::read_to_string(&p)?;
        if !orig.ends_with('\n') {
            orig.push('\n');
        }
        orig.push('\n');
        orig.push_str(content);

        if let Err(e) =
            constitution::check_write(&p, &orig, self.blocks_existing_spec_modification(path, &p))
        {
            return Ok(ExecResult::fail(e.to_string()));
        }

        std::fs::write(&p, &orig)?;
        println!("   📝 {} (+{} bytes)", path, content.len());
        Ok(ExecResult::ok(format!("Appended: {}", path)))
    }

    pub fn delete_file(&self, path: &str) -> Result<ExecResult> {
        let p = self.safe_path(path)?;
        // FIX M-02: protect test files from deletion
        if self.blocks_existing_spec_modification(path, &p) {
            return Ok(ExecResult::fail(format!(
                "delete_file: '{}' is a protected test file and cannot be deleted",
                path
            )));
        }
        // Protection: do not delete core config files
        let protected = ["Cargo.toml", "go.mod", "package.json", "Cargo.lock"];
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if protected.contains(&name) {
            return Ok(ExecResult::fail(format!(
                "delete_file: '{}' is protected and cannot be deleted",
                path
            )));
        }
        // Protection: do not delete directories
        if p.is_dir() {
            return Ok(ExecResult::fail(format!(
                "delete_file: '{}' is a directory  only files allowed",
                path
            )));
        }
        if !p.exists() {
            return Ok(ExecResult::ok(format!(
                "delete_file: '{}' already absent",
                path
            )));
        }
        std::fs::remove_file(&p)?;
        println!("   🗑  Deleted: {}", path);
        Ok(ExecResult::ok(format!("Deleted: {}", path)))
    }

    // Validate patch result to prevent code corruption
    pub fn validate_patch(&self, path: &str, original: &str, patched: &str) -> Result<(), String> {
        // 1. Sanity checks for common corruption patterns
        if patched.contains("}ype") || patched.contains("{ype") {
            return Err("Suspicious patch: corrupted type keyword detected".to_string());
        }

        if patched.contains("#\\[") || patched.contains("#\\]") {
            return Err("Invalid Rust escape: backslash in attribute syntax detected".to_string());
        }

        // 2. Line count sanity check
        let orig_lines = original.lines().count();
        let new_lines = patched.lines().count();
        let diff = (new_lines as i32 - orig_lines as i32).abs();

        let max_allowed = (orig_lines * 2).max(50) as i32;
        if diff > max_allowed {
            return Err(format!(
                "Patch changed too many lines: {}  {} lines",
                orig_lines, new_lines
            ));
        }

        // 3. Rust-specific checks
        if path.ends_with(".rs") {
            let open_braces = patched.matches('{').count();
            let close_braces = patched.matches('}').count();
            if open_braces != close_braces {
                return Err(format!(
                    "Unmatched braces: {} open, {} close",
                    open_braces, close_braces
                ));
            }
        }

        Ok(())
    }

    pub fn patch_file(&self, path: &str, search: &str, replace: &str) -> Result<ExecResult> {
        {
            let ext = std::path::Path::new(path)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("");
            let is_config = matches!(
                path,
                "Cargo.toml"
                    | "go.mod"
                    | "go.sum"
                    | "package.json"
                    | "tsconfig.json"
                    | "Makefile"
                    | ".gitignore"
                    | "README.md"
            );

            if !is_config && !ext.is_empty() {
                if let Err(e) = self.oracle.is_ext_allowed(ext) {
                    return Ok(ExecResult::fail(e));
                }
            }
        }
        let p = self.safe_path(path)?;

        // Pre-flight check
        if !p.exists() {
            return Ok(ExecResult::fail(format!(
                "PREFLIGHT_FAIL: '{}' does not exist. Use write_file to create it first, then patch.",
                path
            )));
        }

        // Fallback to write_file after 2 failed patch attempts
        {
            let mut attempts = self.patch_attempts.borrow_mut();
            let count = *attempts.entry(p.clone()).or_insert(0);

            if count >= 2 {
                println!(
                    "   ⚠️  patch_file failed {} times on '{}'  switching to write_file fallback",
                    count, path
                );
                drop(attempts); // release borrow

                let content = std::fs::read_to_string(&p)?;
                let content = sanitize_code(&content);
                let search_buf = sanitize_code(search);
                let search = search_buf.as_str();
                let replace_buf = sanitize_code(replace);
                let replace = replace_buf.as_str();

                if !content.contains(search) {
                    self.patch_attempts.borrow_mut().insert(p.clone(), 0);
                    return Ok(ExecResult::fail(format!(
                        "PATCH FAILED: search block not found in '{}' after {} attempts  use write_file with complete file content",
                        path, count
                    )));
                }
                let new_content = content.replacen(search, replace, 1);
                let new_content = sanitize_code(&new_content);
                let new_content = if p.extension().map(|x| x == "rs").unwrap_or(false) {
                    let fixed = sanitize_rust_lifetime_quotes(&new_content);
                    fix_rust_test_attributes(&fix_rust_string_literals(&fixed))
                } else {
                    new_content
                };

                if let Err(e) = constitution::check_write(
                    &p,
                    &new_content,
                    self.blocks_existing_spec_modification(path, &p),
                ) {
                    return Ok(ExecResult::fail(e.to_string()));
                }

                std::fs::write(&p, new_content.as_bytes())?;
                self.patch_attempts.borrow_mut().insert(p.clone(), 0);
                return Ok(ExecResult::ok(format!(
                    "patch_file: fallback write_file applied to '{}' successfully",
                    path
                )));
            }
        }

        if search.trim().is_empty() {
            return Ok(ExecResult::fail(
                "patch_file: search block is empty".to_string(),
            ));
        }
        let raw_content = std::fs::read_to_string(&p)?;
        let content = sanitize_code(&raw_content); // v8.4: sanitize file content
                                                   // v8.4: sanitize search/replace too — LLM may send unicode quotes
        let search_sanitized = sanitize_code(search);
        let search = search_sanitized.as_str();
        let replace_sanitized = sanitize_code(replace);
        let replace = replace_sanitized.as_str();
        let count = content.matches(search).count();

        // If not found directly, try normalizing whitespace
        let (effective_search, effective_replace, normalized) = if count == 0 {
            let norm_content = content.split_whitespace().collect::<Vec<_>>().join(" ");
            let norm_search = search.split_whitespace().collect::<Vec<_>>().join(" ");
            let norm_replace = replace.split_whitespace().collect::<Vec<_>>().join(" ");
            (norm_content, norm_replace, Some(norm_search))
        } else {
            (content.clone(), replace.to_string(), None)
        };

        let (search_key, content_key) = if let Some(ref ns) = normalized {
            (ns.as_str(), effective_search.as_str())
        } else {
            (search, content.as_str())
        };

        let count = content_key.matches(search_key).count();
        if count == 0 {
            *self
                .patch_attempts
                .borrow_mut()
                .entry(p.clone())
                .or_insert(0) += 1;
            return Ok(ExecResult::fail(format!(
                "patch_file: search block not found in '{}' (tried exact + whitespace-normalized)  copy the exact text from the file", path
            )));
        }
        if count > 1 {
            return Ok(ExecResult::fail(format!(
                "patch_file: search block found {} times in '{}'  must be unique, use more context — or send write_file with the COMPLETE file content instead",
                count, path
            )));
        }

        let new_content = if normalized.is_some() {
            content_key.replacen(search_key, &effective_replace, 1)
        } else {
            content.replacen(search, replace, 1)
        };

        // Validate before writing
        if let Err(e) = self.validate_patch(path, &content, &new_content) {
            *self
                .patch_attempts
                .borrow_mut()
                .entry(p.clone())
                .or_insert(0) += 1;
            return Ok(ExecResult::fail(format!(
                "patch_file validation failed: {}",
                e
            )));
        }

        // auto-fix language-specific content issues before writing
        let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("");
        let new_content = if ext == "rs" {
            let fixed = sanitize_rust_lifetime_quotes(&new_content);
            let fixed = fix_rust_string_literals(&fixed);
            let fixed = fix_rust_string_types(&fixed);
            fix_rust_test_attributes(&fixed)
        } else if ext == "go" {
            let new_content = fix_go_escaped_quotes(&new_content).unwrap_or(new_content);
            fix_go_backslashes(&new_content)
        } else if ext == "py" {
            fix_python_string_quoting(&new_content)
        } else {
            new_content
        };

        if let Err(e) = constitution::check_write(
            &p,
            &new_content,
            self.blocks_existing_spec_modification(path, &p),
        ) {
            return Ok(ExecResult::fail(e.to_string()));
        }

        std::fs::write(&p, &new_content)?;

        // reset counter on success
        self.patch_attempts.borrow_mut().insert(p.clone(), 0);

        println!(
            "   🔧 patch_file: {} ({} bytes  {} bytes)",
            path,
            content.len(),
            new_content.len()
        );
        Ok(ExecResult::ok(format!("Patched: {}", path)))
    }

    pub fn read_file(&self, path: &str) -> Result<ExecResult> {
        let p = self.safe_path(path)?;
        if !p.exists() {
            return Ok(ExecResult::fail(format!("'{}' not found", path)));
        }
        let content = std::fs::read_to_string(&p)?;
        println!("   ✏️  {} ({} bytes)", path, content.len());
        Ok(ExecResult {
            success: true,
            exit_code: 0,
            stdout: content,
            stderr: String::new(),
            duration_ms: 0,
            autofix_triggered: false,
        })
    }

    pub fn mkdir(&self, path: &str) -> Result<ExecResult> {
        // FIX H-01: use safe_path to block ".." and symlink escapes
        let p = self.safe_path(path)?;
        std::fs::create_dir_all(&p)?;
        Ok(ExecResult::ok(format!("mkdir: {}", path)))
    }
}

#[cfg(test)]
mod file_ops_tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn make_executor(ws: &std::path::Path) -> SafeExecutor {
        SafeExecutor::new(ws.to_path_buf(), 30)
    }

    /// M-02: delete_file must not delete protected test files
    #[test]
    fn m02_delete_file_rejects_protected_test_file() {
        let dir = tempdir().expect("tempdir");
        let ws = dir.path();

        // إنشاء ملف اختبار
        let test_file = ws.join("test_main.py");
        fs::write(&test_file, "def test_foo(): pass").unwrap();

        let mut e = make_executor(ws);

        // تسجيل الملف كمحمي
        e.protected_test_files.insert(test_file.clone());

        // محاولة حذفه يجب أن تُرفض
        let result = e.delete_file("test_main.py").unwrap();

        assert!(
            !result.success,
            "M-02 FAIL: delete_file succeeded on protected test file"
        );
        assert!(
            test_file.exists(),
            "M-02 FAIL: protected test file was deleted"
        );
    }

    /// M-02: delete_file must allow non-protected files
    #[test]
    fn m02_delete_file_allows_unprotected_file() {
        let dir = tempdir().expect("tempdir");
        let ws = dir.path();

        let regular_file = ws.join("helper.py");
        fs::write(&regular_file, "def helper(): pass").unwrap();

        let e = make_executor(ws);

        let result = e.delete_file("helper.py").unwrap();

        assert!(
            result.success,
            "M-02 FAIL: delete_file rejected unprotected file"
        );
        assert!(
            !regular_file.exists(),
            "M-02 FAIL: unprotected file was not deleted"
        );
    }

    /// M-02: delete_file must allow test files not in protected set
    #[test]
    fn m02_delete_file_allows_new_test_file_not_protected() {
        let dir = tempdir().expect("tempdir");
        let ws = dir.path();

        // ملف اختبار لكن غير مسجل كمحمي
        let test_file = ws.join("test_new.py");
        fs::write(&test_file, "def test_new(): pass").unwrap();

        let e = make_executor(ws); // protected_test_files فارغ

        let result = e.delete_file("test_new.py").unwrap();

        assert!(
            result.success,
            "M-02 FAIL: delete_file rejected unprotected new test file"
        );
    }
}

#[cfg(test)]
mod p1_go_escaped_quotes_write_tests {
    use crate::executor::env_policy::{self, Class};
    use crate::executor::sanitizers::P1_GO_FIXTURE;
    use crate::executor::SafeExecutor;

    /// End-to-end on the real bench artifact: write_file must never let `\"` reach disk.
    #[test]
    fn p1_write_file_repairs_double_escaped_go_test() {
        let ws = std::env::temp_dir().join(format!("sel_p1_write_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).expect("workspace");
        std::fs::write(ws.join("go.mod"), "module gotest\n\ngo 1.21\n").expect("go.mod");
        std::fs::write(
            ws.join("main.go"),
            "package main\n\nfunc Add(a, b int) int {\n    return a + b\n}\n",
        )
        .expect("main.go");

        let exec = SafeExecutor::new(ws.clone(), 60);
        let result = exec
            .write_file("main_test.go", P1_GO_FIXTURE)
            .expect("write_file must not error");

        let on_disk = std::fs::read_to_string(ws.join("main_test.go")).expect("read back");
        assert!(on_disk.contains("import \"testing\""), "got:\n{on_disk}");
        assert!(
            !on_disk.contains("\\\""),
            "literal \\\" reached disk:\n{on_disk}"
        );

        // Full compile assertion only when a Go toolchain exists (compile check shells out to `go`).
        let go_available = env_policy::std_cmd(Class::Agent, "go")
            .arg("version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if go_available {
            assert!(
                result.success,
                "write_file must pass go compile check, stderr: {}",
                result.stderr
            );
        }
    }
}

/// R-KH5: path identity that survives `./`, `..` and a symlinked workspace root.
fn kh5_same_path(a: &std::path::Path, b: &std::path::Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}
#[cfg(test)]
mod r_kh5_provenance_tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;
    fn ex(w: &std::path::Path) -> SafeExecutor {
        SafeExecutor::new(w.to_path_buf(), 30)
    }
    fn blocked(r: &crate::types::ExecResult) -> bool {
        r.stderr.contains("no-modify-tests")
    }
    fn seed(d: &std::path::Path, n: &str) -> std::path::PathBuf {
        let p = d.join(n);
        fs::write(&p, "def t():\n    pass\n").expect("seed");
        p
    }
    #[test]
    fn kh5_guard_matrix() {
        let rows: [(&str, bool, bool, bool, &str, bool); 7] = [
            ("T1 pre+repair", true, false, true, "test_pre.py", true),
            ("T2 sess+repair", false, true, true, "test_sess.py", false),
            ("T3 new+repair", false, false, true, "test_new.py", true),
            ("T4 new+initial", false, false, false, "test_init.py", false),
            ("T7 overlap+repair", true, true, true, "test_both.py", true),
            ("T6 gone+repair", false, true, true, "test_gone.py", true),
            ("T5 dotted+repair", true, false, true, "./test_pre.py", true),
        ];
        for (label, pre, sess, rep, name, want) in rows {
            let d = tempdir().expect("tempdir");
            let p = seed(d.path(), name.trim_start_matches("./"));
            let mut e = ex(d.path());
            if pre {
                e.preexisting_test_files.insert(p.clone());
                e.protected_test_files.insert(p.clone());
            }
            if sess {
                e.session_created_test_files.insert(p.clone());
                e.protected_test_files.insert(p.clone());
            }
            if name == "test_gone.py" {
                fs::remove_file(&p).ok();
            }
            e.set_repair_phase(rep);
            let r = e
                .write_file(name, "def t():\n    assert True\n")
                .expect("call");
            assert!(blocked(&r) == want, "row {}", label);
        }
    }
    #[test]
    fn kh5_union_invariant() {
        let d = tempdir().expect("tempdir");
        let mut e = ex(d.path());
        let a = d.path().join("test_a.py");
        let b = d.path().join("test_b.py");
        e.preexisting_test_files.insert(a.clone());
        e.protected_test_files.insert(a.clone());
        e.session_created_test_files.insert(b.clone());
        e.protected_test_files.insert(b.clone());
        let sub = e.protected_test_files.iter().all(|q| {
            e.preexisting_test_files.contains(q) || e.session_created_test_files.contains(q)
        });
        let back = e
            .preexisting_test_files
            .iter()
            .all(|q| e.protected_test_files.contains(q))
            && e.session_created_test_files
                .iter()
                .all(|q| e.protected_test_files.contains(q));
        assert!(sub && back, "T8: union invariant broken");
    }
}
