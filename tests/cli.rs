use std::process::Command;
#[test]
fn version_works_before_installation() {
    let out = Command::new(env!("CARGO_BIN_EXE_agent-cargo"))
        .env_remove("HOME")
        .arg("--version")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        concat!("agent-cargo ", env!("CARGO_PKG_VERSION"))
    );
}
