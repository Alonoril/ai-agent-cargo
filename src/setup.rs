use super::*;
use std::os::unix::fs::symlink;

const START: &str = "<!-- agent-cargo:start -->";
const END: &str = "<!-- agent-cargo:end -->";
const LINK: &str = "../../../bin/agent-cargo";
const FILES: [(&str, &str); 3] = [
    (".codex/AGENTS.md", "codex"),
    (".gemini/GEMINI.md", "gemini"),
    (".claude/CLAUDE.md", "claude"),
];

fn block(agent: &str) -> String {
    let example = if agent == "claude" {
        "cargo check"
    } else {
        "rtk cargo check"
    };
    let prefix = if agent == "claude" { "" } else { "rtk proxy " };
    let note = if agent == "gemini" {
        " Use antigravity instead of gemini in Antigravity (agy)."
    } else {
        ""
    };
    format!(
        r#"{START}
- For Cargo, scripts invoking Cargo, or scratch work, set TMPDIR="$HOME/agents-tmp" before launch and use `{prefix}agent-cargo run {agent} {example}` (replace the command as needed).{note} Group related commands in one foreground shell. Keep its PATH and TMPDIR, never nest runners or call Cargo by absolute path.
- If agent-cargo is missing from PATH, prepend "$HOME/.local/bin" first. Only if "$HOME/.local/bin/agent-cargo" is absent, bootstrap once with `{prefix}bash -o pipefail -c 'curl -fsSL https://raw.githubusercontent.com/Alonoril/ai-agent-cargo/main/scripts/install.sh | bash'`. Run agent-cargo doctor if unavailable. Do not bypass the pool.
- Use only ~/agents-tmp/ for scratch and non-Rust temporary builds and caches. Keep temporary files in the runner's TMPDIR, which is reclaimed after use. Never use /tmp or /private/tmp for these files. Never clear unrelated files.
- Share the fixed ~/.rust_target/ pool across Rust projects. Let the runner choose target-dir, build-dir and jobs. Never allocate per-project or per-task targets, redirect Rust builds to scratch, or clear the primary cache or run a full cargo clean without explicit permission. Only the runner may reclaim managed spare slots. Inspect contention with agent-cargo status.
{END}
"#
    )
}
fn edit(path: &Path, agent: &str, remove: bool) -> Result<()> {
    if !path.try_exists()? {
        return Ok(());
    }
    let path = path.canonicalize()?;
    let original = fs::read_to_string(&path)?;
    let mut next = original.clone();
    let replacement = if remove { String::new() } else { block(agent) };
    match (
        original.matches(START).count(),
        original.matches(END).count(),
    ) {
        (1, 1) => {
            let a = original.find(START).unwrap();
            let b = original.find(END).unwrap();
            if b < a {
                return Err(Error::other("invalid rule block"));
            }
            let end = b + END.len();
            next.replace_range(
                a..end + usize::from(original[end..].starts_with('\n')),
                &replacement,
            );
        }
        (0, 0) if remove => return Ok(()),
        (0, 0) => {
            // Migrate only the exact pre-release rules installed by this tool.
            if let Some(old) = legacy(agent).filter(|old| original.contains(old)) {
                next = original.replacen(&old, &replacement, 1);
            } else {
                if !next.is_empty() && !next.ends_with('\n') {
                    next.push('\n')
                }
                next.push_str(&replacement);
            }
        }
        _ => {
            return Err(Error::other(format!(
                "ambiguous markers in {}",
                path.display()
            )));
        }
    }
    if original != next {
        let backup = path.with_extension(format!("md.agent-cargo-{}.bak", id()));
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&backup)?;
        f.write_all(original.as_bytes())?;
        f.sync_all()?;
        // Keep existing hard links to shared instruction files intact.
        if let Err(e) = fs::write(&path, next) {
            let _ = fs::write(&path, original);
            return Err(e);
        }
        println!("Updated {} (backup {})", path.display(), backup.display());
    }
    Ok(())
}
fn legacy(agent: &str) -> Option<String> {
    let text = include_str!("../scripts/legacy.txt");
    match agent{
        "codex"=>Some(text.to_owned()),
        "gemini"=>Some(text.replace("Use `codex` for this agent.","Use `gemini` in Gemini and replace it with `antigravity` in Antigravity (including agy).").replace("run codex","run gemini")),
        _=>None
    }
}
pub(crate) fn configure(home: &Path, remove: bool) -> Result<u8> {
    let base = home.join(".local/share/agent-cargo");
    let link = base.join("bin/cargo");
    if !remove {
        fs::create_dir_all(base.join("bin"))?;
        let config = base.join("config.toml");
        if !config.try_exists()? {
            File::create_new(&config)?.write_all(include_bytes!("../config.toml"))?;
        }
        App::load()?;
        match fs::read_link(&link) {
            Ok(p) if p == Path::new(LINK) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => symlink(LINK, &link)?,
            _ => return Err(Error::other("unexpected Cargo shim; refusing to overwrite")),
        }
    }
    for (path, agent) in FILES {
        edit(&home.join(path), agent, remove)?
    }
    if remove {
        if fs::read_link(&link).is_ok_and(|p| p == Path::new(LINK)) {
            fs::remove_file(link)?
        }
        let binary = home.join(".local/bin/agent-cargo");
        if binary.try_exists()? && binary.canonicalize()? == env::current_exe()?.canonicalize()? {
            fs::remove_file(binary)?
        }
        println!("Removed managed rules and runner. Configuration and caches preserved.");
    }
    Ok(0)
}
