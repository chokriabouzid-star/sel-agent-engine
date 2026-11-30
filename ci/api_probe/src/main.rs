fn main() {
    let ws = std::path::Path::new("/tmp");
    let n = sel_agent::executor::tool_trust::trust_for_tests(ws);
    println!("hook present, trusted={n}");
}
