// SPDX-License-Identifier: RPL-1.5
//! X-01: every command the app registers is also built with a permission (build.rs) and granted to a window
//! (capabilities/). A command missing there works in the UI tests (mock) and fails in the real app.
#[test]
fn every_command_is_built_and_granted() {
    let lib = include_str!("../src/lib.rs");
    let build = include_str!("../build.rs");
    let caps: String = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/capabilities"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .map(|e| std::fs::read_to_string(e.path()).unwrap())
        .collect();
    let list = lib.split("generate_handler![").nth(1).and_then(|s| s.split(']').next()).expect("the handler list");
    let cmds: Vec<&str> = list.split(',').map(|c| c.trim().rsplit("::").next().unwrap_or("")).filter(|c| !c.is_empty()).collect();
    assert!(cmds.len() > 50, "the handler list was read: {}", cmds.len());
    let missing: Vec<&&str> =
        cmds.iter().filter(|c| !build.contains(&format!("\"{c}\"")) || !caps.contains(&format!("allow-{}", c.replace('_', "-")))).collect();
    assert!(missing.is_empty(), "registered but not built or not granted: {missing:?}");
}
