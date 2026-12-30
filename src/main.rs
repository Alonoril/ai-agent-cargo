mod admin;
mod setup;
use serde::Deserialize;
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, Error, Result, Write},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawFd,
        process::{CommandExt, ExitStatusExt},
    },
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
mod cpu;
mod pool;
mod queue;
mod scratch;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    pool: Pool,
    disk: Disk,
    cleanup: Cleanup,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pool {
    root: String,
    slots: usize,
    jobs_per_agent: usize,
    prefer_previous_slot: bool,
    #[serde(default)]
    scheduling: Scheduling,
}
#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Scheduling {
    #[default]
    Queued,
    Immediate,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Disk {
    disable_spare_below_gib: u64,
    pause_build_below_gib: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cleanup {
    enabled: bool,
    spare_max_idle_days: u64,
}
struct App {
    home: PathBuf,
    base: PathBuf,
    root: PathBuf,
    state: PathBuf,
    cfg: Config,
}
fn directory(p: &Path) -> Result<()> {
    match fs::create_dir(p) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let m = p.symlink_metadata()?;
    if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } {
        return Err(Error::other(format!("unsafe directory {}", p.display())));
    }
    Ok(())
}
fn open(p: &Path, create: bool) -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(p)?;
    let m = f.metadata()?;
    if !m.is_file() || m.nlink() != 1 || m.uid() != unsafe { libc::geteuid() } {
        return Err(Error::other("unsafe state file"));
    }
    Ok(f)
}
fn acquire(p: &Path, create: bool) -> Result<Option<File>> {
    let f = open(p, create)?;
    match f.try_lock() {
        Ok(()) => Ok(Some(f)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn inherit(f: &File) -> Result<()> {
    // Keep the lease in Cargo even if its supervising process is killed.
    if unsafe { libc::fcntl(f.as_raw_fd(), libc::F_SETFD, 0) } < 0 {
        return Err(Error::last_os_error());
    }
    Ok(())
}
fn write(p: &Path, s: &str) -> Result<()> {
    let mut f = open(p, true)?;
    f.set_len(0)?;
    f.write_all(s.as_bytes())
}
fn age(p: &Path) -> u64 {
    p.metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .unwrap_or_default()
        .as_secs()
}
fn home_dir() -> Result<PathBuf> {
    let home = PathBuf::from(env::var_os("HOME").ok_or(Error::other("missing HOME"))?);
    if !home.is_absolute() {
        return Err(Error::other("HOME must be absolute"));
    }
    Ok(home)
}
fn id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    format!(
        "{}-{}-{}",
        SEQUENCE.fetch_add(1, Ordering::Relaxed),
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    )
}
fn code(status: std::process::ExitStatus) -> u8 {
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(1)) as u8
}
impl Config {
    fn read(base: &Path) -> Result<Self> {
        let cfg: Config =
            toml::from_str(&fs::read_to_string(base.join("config.toml"))?).map_err(Error::other)?;
        if cfg.pool.root != "~/.rust_target"
            || !(1..=32).contains(&cfg.pool.slots)
            || cfg.pool.jobs_per_agent == 0
            || cfg.disk.pause_build_below_gib > cfg.disk.disable_spare_below_gib
            || cfg.cleanup.spare_max_idle_days == 0
        {
            return Err(Error::other("invalid pool configuration"));
        }
        Ok(cfg)
    }
}
impl App {
    fn load() -> Result<Self> {
        let home = home_dir()?;
        let base = home.join(".local/share/agent-cargo");
        let cfg = Config::read(&base)?;
        let root = home.join(".rust_target");
        let state = root.join(".agent-cargo");
        for p in [&root, &state, &home.join("agents-tmp")] {
            directory(p)?
        }
        Ok(Self {
            home,
            base,
            root,
            state,
            cfg,
        })
    }
    fn start(mut self) -> Result<u8> {
        let mut args = env::args_os();
        let exe = args.next().unwrap_or_default();
        let args: Vec<_> = args.collect();
        if Path::new(&exe).file_name() == Some("cargo".as_ref()) {
            return self.cargo(&args);
        }
        match args.first().and_then(|v| v.to_str()) {
            Some("status") => self.status(args.get(1).is_some_and(|s| s == "--sizes")),
            Some("prioritize") if args.len() == 2 => {
                let message =
                    queue::Queue::lock(&self.state)?.prioritize(&args[1].to_string_lossy())?;
                println!("{message}");
                Ok(0)
            }
            Some("run") if args.len() >= 3 => {
                self.run(args[1].to_str().unwrap_or_default(), &args[2..])
            }
            _ => Err(Error::other(
                "usage: agent-cargo status [--sizes] | prioritize <PID> | prioritize --clear | run codex|gemini|antigravity|claude COMMAND [ARGS...]",
            )),
        }
    }
}
fn main() -> ExitCode {
    match admin::dispatch() {
        Ok(n) => n.into(),
        Err(e) => {
            eprintln!("agent-cargo: {e}");
            ExitCode::FAILURE
        }
    }
}
