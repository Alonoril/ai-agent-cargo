use super::*;
use std::os::unix::fs::PermissionsExt;

fn executable(p: &Path) -> bool {
    p.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}
fn doctor(home: &Path) -> Result<u8> {
    let base = home.join(".local/share/agent-cargo");
    let paths = env::var_os("PATH").unwrap_or_default();
    let lookup = |name: &str| {
        env::split_paths(&paths)
            .map(|p| p.join(name))
            .find(|p| executable(p))
    };
    let bin = home.join(".local/bin/agent-cargo");
    let shim = base.join("bin/cargo");
    let checks = [
        (
            "runner on PATH (export PATH=\"$HOME/.local/bin:$PATH\")",
            lookup("agent-cargo").as_ref() == Some(&bin),
        ),
        (
            "Cargo shim",
            executable(&shim) && shim.canonicalize()? == bin.canonicalize()?,
        ),
        (
            "Rust via ~/.cargo/bin/cargo",
            ["cargo", "rustc"].iter().all(|name| {
                Command::new(home.join(".cargo/bin").join(name))
                    .arg("--version")
                    .output()
                    .is_ok_and(|o| o.status.success())
            }),
        ),
        ("rtk on PATH", lookup("rtk").is_some()),
        ("config.toml and pool", App::load().is_ok()),
    ];
    let mut ok = true;
    for (title, valid) in checks {
        println!("{}  {title}", if valid { "OK" } else { "MISSING" });
        ok &= valid;
    }
    Ok(u8::from(!ok))
}
pub(super) fn check_update(app: &App) {
    let stamp = app.state.join("checked-release");
    let Ok(Some(mut f)) = acquire(&stamp, true) else {
        return;
    };
    if f.metadata().is_ok_and(|m| m.len() > 0) && age(&stamp) < 86400 {
        return;
    }
    if f.write_all(b"1").is_err() {
        return;
    }
    let Ok(out) = Command::new("/usr/bin/curl")
        .args([
            "-q",
            "-fsS",
            "--max-time",
            "3",
            "-o",
            "/dev/null",
            "-w",
            "%{redirect_url}",
            "https://github.com/Alonoril/ai-agent-cargo/releases/latest",
        ])
        .output()
    else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let url = String::from_utf8_lossy(&out.stdout);
    let Some((_, tag)) = url.rsplit_once("/tag/v") else {
        return;
    };
    let parse = |version: &str| -> Option<[u64; 3]> {
        version
            .split('.')
            .map(str::parse)
            .collect::<std::result::Result<Vec<_>, _>>()
            .ok()?
            .try_into()
            .ok()
    };
    if parse(tag) > parse(env!("CARGO_PKG_VERSION")) {
        eprintln!("agent-cargo {tag} available. Run agent-cargo update.")
    }
}
pub(super) fn dispatch() -> Result<u8> {
    let mut args = env::args_os();
    let exe = args.next().unwrap_or_default();
    if Path::new(&exe).file_name() != Some("cargo".as_ref()) {
        match args.next().and_then(|s| s.into_string().ok()).as_deref() {
            Some("--version" | "-V") => {
                println!("agent-cargo {}", env!("CARGO_PKG_VERSION"));
                return Ok(0);
            }
            Some("--help" | "-h") => {
                println!(
                    "agent-cargo run <codex|gemini|antigravity|claude> COMMAND ...\nagent-cargo status [--sizes] | prioritize <PID> | prioritize --clear | doctor | setup | update | uninstall | --version"
                );
                return Ok(0);
            }
            Some("update") => {
                return Command::new("/bin/bash")
                    .arg("-c")
                    .arg(include_str!("../scripts/install.sh"))
                    .status()
                    .map(code);
            }
            Some(op @ ("doctor" | "setup" | "uninstall")) => {
                let home = home_dir()?;
                if op == "doctor" {
                    return doctor(&home);
                }
                return setup::configure(&home, op == "uninstall");
            }
            _ => {}
        }
    }
    App::load()?.start()
}
