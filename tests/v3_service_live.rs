#![cfg(feature = "test-hooks")]
//! م‑2 — تشغيل حيّ: الخدمة تبقى حيّة بعد مسبار 800ms، وتُنهى عند نهاية المهمة.
//! الحكم على `ExecResult.success` + قياس فعلي للمنفذ (قاعدة 15)، لا على Ok/Err.

use sel_agent::executor::core::SafeExecutor;
use sel_agent::executor::tool_trust as tt;
use sel_agent::protocol::Cmd;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let p = l.local_addr().unwrap().port();
    drop(l);
    p
}

fn port_open(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(
        &format!("127.0.0.1:{port}").parse().unwrap(),
        Duration::from_millis(200),
    )
    .is_ok()
}

fn wait_until<F: Fn() -> bool>(f: F, ms: u64) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_millis(ms);
    while std::time::Instant::now() < deadline {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

fn write_exec(p: &Path, body: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut m = std::fs::metadata(p).unwrap().permissions();
    m.set_mode(0o755);
    std::fs::set_permissions(p, m).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn service_is_supervised_not_killed_after_grace() {
    let base = std::env::temp_dir().join(format!("sel_v3_svc_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let ws: PathBuf = base.join("ws");
    let cache: PathBuf = base.join("cache");
    std::fs::create_dir_all(&ws).unwrap();

    let port = free_port();
    // خدمة حقيقية: خادم HTTP يبقى حيًّا حتى يُقتل
    let body = format!(
        "#!/bin/sh\nexec python3 -c \"import http.server,socketserver;socketserver.TCPServer.allow_reuse_address=True;socketserver.TCPServer(('127.0.0.1',{port}),http.server.SimpleHTTPRequestHandler).serve_forever()\"\n"
    );
    write_exec(&ws.join("venv/bin/uvicorn"), &body);
    write_exec(&cache.join("bin/uvicorn"), &body);

    // المسار المشروع: ثقة من مصدر المحرك (كاش متحقق) لا من محتوى المساحة
    tt::reset_for_tests();
    let trusted = tt::trust_only_if_matches_source(&ws, &cache);
    println!("TRUST from-source -> {trusted:?}");
    assert!(trusted.is_ok(), "الثقة من الكاش المتحقق يجب أن تنجح");

    let ex = SafeExecutor::new(ws.clone(), 3);
    let t0 = std::time::Instant::now();
    let res = ex
        .run(&Cmd::Run {
            command: format!("venv/bin/uvicorn --port {port}"),
        })
        .await
        .unwrap();
    println!(
        "SERVICE success={} ms={} supervised={} msg={}",
        res.success,
        t0.elapsed().as_millis(),
        ex.supervised_services(),
        res.stdout.trim()
    );
    assert!(res.success, "الخدمة يجب أن تُعلن بدءًا مقيسًا: {}", res.stderr);
    assert_eq!(
        ex.supervised_services(),
        1,
        "يجب أن تُحتفظ الخدمة تحت الإشراف"
    );

    // الدليل الحيّ: المنفذ يستجيب **بعد** انقضاء المسبار
    assert!(
        wait_until(|| port_open(port), 3000),
        "الخدمة ليست حيّة بعد المسبار — أي أنها قُتلت (سلوك ما قبل م‑2)"
    );
    assert!(port_open(port), "الخدمة يجب أن تبقى حيّة بعد 800ms");

    // نهاية المهمة ⇒ إشراف يُنهيها
    ex.shutdown_services().await;
    assert_eq!(ex.supervised_services(), 0, "لا خدمة تحت الإشراف بعد الإغلاق");
    assert!(
        wait_until(|| !port_open(port), 3000),
        "الخدمة لم تُنهَ عند نهاية المهمة — تسريب عمليات"
    );
    println!("SHUTDOWN port_open={} (يجب false)", port_open(port));
    let _ = std::fs::remove_dir_all(&base);
}

/// ضبط سالب: خدمة تخرج فورًا ⇒ فشل معلن، لا «success» كاذب.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fast_exiting_service_is_reported_as_failure() {
    let base = std::env::temp_dir().join(format!("sel_v3_svcfail_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let ws = base.join("ws");
    let cache = base.join("cache");
    std::fs::create_dir_all(&ws).unwrap();
    let body = "#!/bin/sh\nexit 3\n";
    write_exec(&ws.join("venv/bin/uvicorn"), body);
    write_exec(&cache.join("bin/uvicorn"), body);
    tt::reset_for_tests();
    tt::trust_only_if_matches_source(&ws, &cache).unwrap();

    let ex = SafeExecutor::new(ws, 3);
    let res = ex
        .run(&Cmd::Run {
            command: "venv/bin/uvicorn --port 1".to_string(),
        })
        .await
        .unwrap();
    println!(
        "FAST-EXIT success={} msg={}",
        res.success,
        res.stdout.trim()
    );
    assert!(!res.success, "خدمة تخرج فورًا لا تُعلن نجاحًا");
    assert_eq!(ex.supervised_services(), 0);
    let _ = std::fs::remove_dir_all(&base);
}
