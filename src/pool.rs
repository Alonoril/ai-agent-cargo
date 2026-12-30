use super::*;
use crate::queue::Queue;
use std::{
    ffi::OsString,
    hash::{DefaultHasher, Hash, Hasher},
    os::unix::ffi::OsStrExt,
    thread::sleep,
};
const MARK: &str = ".agent-cargo-owned-v1";
fn free(root: &Path) -> Result<u64> {
    let path = std::ffi::CString::new(root.as_os_str().as_bytes())?;
    let mut stat = std::mem::MaybeUninit::uninit();
    // statvfs initializes the buffer on success.
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(Error::last_os_error());
    }
    let st = unsafe { stat.assume_init() };
    Ok(((st.f_bavail as u128 * st.f_frsize as u128) >> 30) as u64)
}
fn busy(path: &Path) -> Result<bool> {
    for profile in ["debug", "release"] {
        for name in [".cargo-lock", ".cargo-artifact-lock", ".cargo-build-lock"] {
            let p = path.join(profile).join(name);
            if !p.try_exists()? {
                continue;
            }
            let Some(f) = acquire(&p, false)? else {
                return Ok(true);
            };
            f.unlock()?;
            // Cargo versions may use POSIX record locks instead of flock.
            let mut lk: libc::flock = unsafe { std::mem::zeroed() };
            lk.l_type = libc::F_WRLCK as _;
            lk.l_whence = libc::SEEK_SET as _;
            if unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETLK, &mut lk) } < 0 {
                return Err(Error::last_os_error());
            }
            if lk.l_type != libc::F_UNLCK as _ {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
fn key(args: &[OsString]) -> Result<(String, String)> {
    let mut path = env::current_dir()?;
    for (i, s) in args.iter().take_while(|a| *a != "--").enumerate() {
        if s == "--manifest-path"
            && let Some(next) = args.get(i + 1)
        {
            path = path.join(next)
        }
        if let Some(next) = s.to_string_lossy().strip_prefix("--manifest-path=") {
            path = path.join(next)
        }
    }
    if path.is_file() {
        path.pop();
    }
    let mut project = path.as_path();
    for d in path.ancestors() {
        if let Ok(t) = fs::read_to_string(d.join("Cargo.toml"))
            && t.lines().any(|s| s.trim() == "[workspace]")
        {
            project = d;
            break;
        }
    }
    let mut hash = DefaultHasher::new();
    project.hash(&mut hash);
    Ok((
        format!("pref-{:016x}", hash.finish()),
        project
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
    ))
}
impl App {
    fn slot(&self, i: usize) -> PathBuf {
        if i == 0 {
            self.root.clone()
        } else {
            self.root.join(format!("slot-{i}"))
        }
    }
    fn lock(&self, i: usize) -> PathBuf {
        self.state.join(format!("lock-{i}"))
    }
    fn last(&self, i: usize) -> PathBuf {
        self.state.join(format!("last-{i}"))
    }
    fn spare(&self, i: usize, create: bool) -> Result<bool> {
        assert!(i > 0);
        let p = self.slot(i);
        let marker = p.join(MARK);
        if !p.try_exists()? {
            if !create {
                return Ok(false);
            }
            fs::create_dir(&p)?;
            File::create_new(&marker)?
                .write_all(format!("{}:{}", p.display(), p.metadata()?.ino()).as_bytes())?;
        }
        let m = p.symlink_metadata()?;
        if !m.is_dir()
            || m.dev() != self.root.metadata()?.dev()
            || !marker.symlink_metadata()?.is_file()
            || fs::read_to_string(&marker)? != format!("{}:{}", p.display(), m.ino())
        {
            return Err(Error::other(format!("unmanaged spare {}", p.display())));
        }
        Ok(true)
    }
    fn maintain(&self, gib: u64) -> Result<()> {
        if !self.cfg.cleanup.enabled {
            return Ok(());
        }
        for i in 1..self.cfg.pool.slots {
            let Some(_lease) = acquire(&self.lock(i), true)? else {
                continue;
            };
            if !self.spare(i, false)? {
                continue;
            }
            let p = self.slot(i);
            let old = age(&self.last(i)) / 86400 >= self.cfg.cleanup.spare_max_idle_days;
            if (old || gib < self.cfg.disk.disable_spare_below_gib) && !busy(&p)? {
                eprintln!("agent-cargo: recycling {}", p.display());
                fs::remove_dir_all(p)?;
            }
        }
        Ok(())
    }
    pub(super) fn recycle_idle(&self) -> Result<()> {
        self.maintain(free(&self.root)?)
    }
    fn capacity(&self, gib: u64) -> Result<usize> {
        if gib < self.cfg.disk.pause_build_below_gib {
            return Err(Error::other(format!("only {gib} GiB free, build paused")));
        }
        Ok(if gib < self.cfg.disk.disable_spare_below_gib {
            1
        } else {
            self.cfg.pool.slots
        })
    }
    fn reserve(&mut self, preferred: usize, who: &str) -> Result<(usize, File)> {
        if self.cfg.pool.scheduling == Scheduling::Immediate {
            return self.claim_immediate(preferred, who);
        }
        let mut waiting = None;
        let mut reported = false;
        loop {
            let queue = Queue::lock(&self.state)?;
            // Read after acquiring the gate. Config saves may briefly expose
            // incomplete files. Keep an existing ticket until the config is valid.
            match Config::read(&self.base) {
                Ok(cfg) => {
                    self.cfg = cfg;
                    reported = false;
                }
                Err(e) if waiting.is_some() => {
                    drop(queue);
                    if !reported {
                        eprintln!("agent-cargo: waiting for valid config: {e}");
                        reported = true;
                    }
                    sleep(Duration::from_millis(250));
                    continue;
                }
                Err(e) => return Err(e),
            }
            if waiting.is_none() && self.cfg.pool.scheduling == Scheduling::Immediate {
                drop(queue);
                return self.claim_immediate(preferred, who);
            }
            let count = self.capacity(free(&self.root)?)?;
            if queue.is_turn(waiting.as_ref())
                && let Some(slot) = self.claim(preferred, count, who)?
            {
                drop(waiting);
                return Ok(slot);
            }
            let first = waiting.is_none();
            if first {
                waiting = Some(queue.enroll(&self.state, who)?);
            }
            drop(queue);
            if first {
                eprintln!("agent-cargo: waiting for a free slot ({count} enabled)");
            }
            sleep(Duration::from_millis(250));
        }
    }

    fn claim_immediate(&self, preferred: usize, who: &str) -> Result<(usize, File)> {
        let count = self.capacity(free(&self.root)?)?;
        self.claim(preferred, count, who)?.ok_or_else(|| {
            Error::new(
                io::ErrorKind::WouldBlock,
                format!("all {count} eligible build slots are busy; see agent-cargo status"),
            )
        })
    }

    fn claim(&self, preferred: usize, count: usize, who: &str) -> Result<Option<(usize, File)>> {
        let first = if preferred < count { preferred } else { 0 };
        for i in std::iter::once(first).chain((0..count).filter(|n| *n != first)) {
            let Some(lease) = acquire(&self.lock(i), true)? else {
                continue;
            };
            if i != 0 {
                self.spare(i, true)?;
            }
            if busy(&self.slot(i))? {
                continue;
            }
            write(&self.last(i), who)?;
            return Ok(Some((i, lease)));
        }
        Ok(None)
    }
    pub(super) fn cargo(&mut self, args: &[OsString]) -> Result<u8> {
        let mut cmd = Command::new(self.home.join(".cargo/bin/cargo"));
        cmd.args(args);
        let opts: Vec<_> = args
            .iter()
            .take_while(|s| *s != "--")
            .map(|v| v.to_string_lossy())
            .collect();
        if opts.iter().any(|a| {
            *a == "clean"
                || *a == "--target-dir"
                || a.starts_with("--target-dir=")
                || a.contains("build.target-dir")
                || a.contains("build.build-dir")
        }) {
            return Err(Error::other(
                "clean and directory overrides are disabled in the agent pool",
            ));
        }
        if env::var_os("AGENT_CARGO_ACTIVE").is_some()
            || opts.first().is_some_and(|s| {
                matches!(
                    s.as_ref(),
                    "-V" | "--version"
                        | "version"
                        | "metadata"
                        | "locate-project"
                        | "fmt"
                        | "help"
                        | "fetch"
                )
            })
        {
            return Err(cmd.exec());
        }
        if env::var_os("AGENT_CARGO_NAME").is_none() {
            self.recycle_idle()?;
        }
        let (pref, project) = key(args)?;
        let pref = self.state.join(pref);
        let preferred = if self.cfg.pool.prefer_previous_slot {
            fs::read_to_string(&pref)
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0)
        } else {
            0
        };
        let who = format!(
            "{}  {}  pid={}",
            env::var("AGENT_CARGO_NAME").unwrap_or_default(),
            project,
            std::process::id()
        );
        let (i, lease) = self.reserve(preferred, &who)?;
        let limit = self.cfg.pool.jobs_per_agent;
        let jobs = match self.cfg.pool.scheduling {
            Scheduling::Queued => limit,
            Scheduling::Immediate => {
                let jobs = cpu::available_jobs(limit);
                let count = self.capacity(free(&self.root)?)?;
                if i >= count {
                    return Err(Error::other(format!(
                        "disk space fell below the spare-slot threshold before launch; slot {i} disabled"
                    )));
                }
                eprintln!("agent-cargo: slot {i}, default Cargo jobs {jobs}");
                jobs
            }
        };
        inherit(&lease)?;
        let target = self.slot(i);
        let status = cmd
            .env("AGENT_CARGO_ACTIVE", "1")
            .env("CARGO_TARGET_DIR", &target)
            .env("CARGO_BUILD_BUILD_DIR", &target)
            .env("CARGO_BUILD_JOBS", jobs.to_string())
            .status()?;
        write(&self.last(i), &who)?;
        if status.success() && self.cfg.pool.prefer_previous_slot {
            write(&pref, &i.to_string())?;
        }
        Ok(code(status))
    }
    pub(super) fn status(&self, sizes: bool) -> Result<u8> {
        let gib = free(&self.root)?;
        let eligible = self.capacity(gib).unwrap_or(0);
        let scheduling = match self.cfg.pool.scheduling {
            Scheduling::Queued => "queued",
            Scheduling::Immediate => "immediate",
        };
        println!("Disk free: {gib} GiB");
        println!(
            "Scheduling: {scheduling}; {eligible}/{} slots enabled for new builds",
            self.cfg.pool.slots
        );
        for i in 0..self.cfg.pool.slots {
            let p = self.slot(i);
            let info = self.last(i);
            let label = if acquire(&self.lock(i), true)?.is_none() {
                format!(
                    "BUSY {}  {}s",
                    fs::read_to_string(&info).unwrap_or_default(),
                    age(&info)
                )
            } else if busy(&p)? {
                "BUSY native Cargo".into()
            } else {
                "IDLE".into()
            };
            let disabled = if i >= eligible {
                "  DISABLED for new builds"
            } else {
                ""
            };
            println!("Slot {i}  {label}  {}{disabled}", p.display());
            if sizes && p.is_dir() {
                let mut du = Command::new("/usr/bin/du");
                if i == 0 {
                    du.args(["-I", "slot-*"]);
                }
                du.arg("-sh").arg(&p).status()?;
            }
        }
        let listing = Queue::lock(&self.state)?.listing()?;
        print!("{listing}");
        // Old processes have no queue protocol and can only see their startup slots.
        for entry in fs::read_dir(&self.state)? {
            let p = entry?.path();
            if p.file_name().is_some_and(|v| {
                v.to_string_lossy().starts_with("wait-")
                    && !v.to_string_lossy().starts_with(queue::PREFIX)
            }) && let Ok(lock) = acquire(&p, false)
            {
                if lock.is_some() && age(&p) > 5 {
                    let _ = fs::remove_file(&p);
                } else {
                    println!(
                        "Waiting {}  {}s LEGACY",
                        fs::read_to_string(&p).unwrap_or_default(),
                        age(&p)
                    )
                }
            }
        }
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    struct Fixture(App);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0.home);
        }
    }
    fn fixture() -> Result<Fixture> {
        let home = PathBuf::from(env::var_os("HOME").unwrap())
            .join("agents-tmp")
            .join(format!("pool-test-{}", id()));
        fs::create_dir_all(&home)?;
        let root = home.join("simulated-cache");
        let state = root.join("state");
        fs::create_dir_all(&state)?;
        fs::create_dir_all(home.join("agents-tmp/codex"))?;
        let cfg = toml::from_str(include_str!("../config.toml")).map_err(Error::other)?;
        Ok(Fixture(App {
            home,
            root,
            state,
            cfg,
            base: PathBuf::new(),
        }))
    }
    #[test]
    fn pressure_and_lease() -> Result<()> {
        let Fixture(ref app) = fixture()?;
        assert!(app.capacity(29).is_err());
        assert_eq!(app.capacity(30)?, 1);
        assert_eq!(app.capacity(59)?, 1);
        assert_eq!(app.capacity(60)?, 2);
        let main = app.root.join("keep");
        fs::write(&main, "original")?;
        app.spare(1, true)?;
        let lease = acquire(&app.lock(1), true)?.unwrap();
        app.maintain(5)?;
        assert!(app.slot(1).exists());
        drop(lease);
        app.maintain(100)?;
        assert!(app.slot(1).exists());
        app.maintain(59)?;
        assert!(!app.slot(1).exists());
        assert_eq!(fs::read_to_string(main)?, "original");
        Ok(())
    }
    #[test]
    fn expiration_and_native_lock() -> Result<()> {
        let Fixture(ref app) = fixture()?;
        app.spare(1, true)?;
        File::create(app.last(1))?.set_modified(UNIX_EPOCH)?;
        let d = app.slot(1).join("debug");
        directory(&d)?;
        let f = File::create(d.join(".cargo-build-lock"))?;
        f.lock()?;
        app.maintain(100)?;
        assert!(d.exists());
        drop(f);
        app.maintain(100)?;
        assert!(!d.exists());
        Ok(())
    }
    #[test]
    fn reject_unknown_and_symlink() -> Result<()> {
        let Fixture(ref app) = fixture()?;
        let d = app.slot(1);
        directory(&d)?;
        assert!(app.maintain(0).is_err());
        fs::remove_dir(&d)?;
        symlink(&app.root, &d)?;
        assert!(app.maintain(0).is_err());
        assert!(app.state.exists());
        let tmp = app.home.join("agents-tmp/codex/ac-unknown");
        directory(&tmp)?;
        symlink(&app.root, tmp.join(".agent-cargo-lease-v1"))?;
        app.sweep()?;
        assert!(tmp.exists() && app.state.exists());
        Ok(())
    }
}
