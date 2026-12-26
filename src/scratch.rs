use super::*;
const AGENTS: [&str; 4] = ["codex", "gemini", "antigravity", "claude"];
const MARK: &str = ".agent-cargo-lease-v1";
fn remove_idle(p: &Path, minimum: u64) -> Result<()> {
    if !p.symlink_metadata()?.is_dir() {
        return Ok(());
    }
    let mark = p.join(MARK);
    let Some(_lock) = acquire(&mark, false)? else {
        return Ok(());
    };
    if age(&mark) >= minimum
        && fs::read_to_string(&mark)? == format!("managed:{}:{}", p.display(), p.metadata()?.ino())
    {
        fs::remove_dir_all(p)?;
    }
    Ok(())
}
impl App {
    pub(super) fn sweep(&self) -> Result<()> {
        if !self.cfg.cleanup.enabled {
            return Ok(());
        }
        for name in AGENTS {
            let dir = self.home.join("agents-tmp").join(name);
            if !dir.try_exists()? {
                continue;
            }
            directory(&dir)?;
            for item in fs::read_dir(dir)? {
                let p = item?.path();
                if p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("ac-"))
                    && p.join(MARK).is_file()
                    && let Err(e) = remove_idle(&p, 86400)
                {
                    eprintln!("preserving {}: {e}", p.display())
                }
            }
        }
        Ok(())
    }
    pub(super) fn run(&self, agent: &str, args: &[std::ffi::OsString]) -> Result<u8> {
        if !AGENTS.contains(&agent) {
            return Err(Error::other("unknown agent"));
        }
        crate::admin::check_update(self);
        self.sweep()?;
        self.recycle_idle()?;
        let dir = self.home.join("agents-tmp").join(agent);
        directory(&dir)?;
        let p = dir.join(format!("ac-{}", id()));
        fs::create_dir(&p)?;
        let mark = p.join(MARK);
        let mut lock = File::create_new(&mark)?;
        lock.lock()?;
        write!(lock, "managed:{}:{}", p.display(), p.metadata()?.ino())?;
        inherit(&lock)?;
        let mut paths = vec![self.base.join("bin")];
        paths.extend(env::split_paths(&env::var_os("PATH").unwrap_or_default()));
        let result = Command::new(&args[0])
            .args(&args[1..])
            .env("PATH", env::join_paths(paths).map_err(Error::other)?)
            .env("AGENT_CARGO_NAME", agent)
            .env("TMPDIR", &p)
            .env("TMP", &p)
            .env("TEMP", &p)
            .env("CARGO_TARGET_DIR", &self.root)
            .env_remove("CARGO_BUILD_BUILD_DIR")
            .status();
        drop(lock);
        remove_idle(&p, 0)?;
        result.map(code)
    }
}
