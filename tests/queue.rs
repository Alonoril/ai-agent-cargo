use std::{
    fs,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::PathBuf,
    process::{Child, Command},
    thread::sleep,
    time::{Duration, Instant},
};

struct Pool {
    home: PathBuf,
    children: Vec<Child>,
}

impl Pool {
    fn new(name: &str) -> Self {
        let home = std::env::temp_dir().join(format!("queue-{}-{name}", std::process::id()));
        fs::create_dir(&home).unwrap();
        fs::create_dir_all(home.join(".local/share/agent-cargo")).unwrap();
        fs::create_dir_all(home.join(".cargo/bin")).unwrap();
        let fake = home.join(".cargo/bin/cargo");
        fs::write(
            &fake,
            r#"#!/bin/sh
set -eu
echo "$CARGO_TARGET_DIR $CARGO_BUILD_JOBS" > "$HOME/$1.started"
while [ ! -f "$HOME/$1.release" ]; do sleep 0.05; done
"#,
        )
        .unwrap();
        fs::set_permissions(fake, fs::Permissions::from_mode(0o700)).unwrap();
        let pool = Self {
            home,
            children: vec![],
        };
        pool.configure(1, 2);
        pool
    }

    fn configure(&self, slots: usize, jobs: usize) {
        let config = include_str!("../config.toml")
            .replace("slots = 2", &format!("slots = {slots}"))
            .replace("jobs_per_agent = 8", &format!("jobs_per_agent = {jobs}"))
            .replace("= 60", "= 0")
            .replace("= 30", "= 0");
        fs::write(
            self.home.join(".local/share/agent-cargo/config.toml"),
            config,
        )
        .unwrap();
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_agent-cargo"));
        cmd.env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin");
        cmd
    }

    fn launch(&mut self, name: &str) -> u32 {
        let child = self.command().arg0("cargo").arg(name).spawn().unwrap();
        let pid = child.id();
        self.children.push(child);
        pid
    }

    fn status(&self) -> String {
        let out = self.command().arg("status").output().unwrap();
        assert!(out.status.success(), "{:?}", out.stderr);
        String::from_utf8(out.stdout).unwrap()
    }

    fn waiting(&self, pid: u32) {
        until(|| {
            self.status()
                .lines()
                .any(|line| line.starts_with("Waiting ") && line.contains(&format!("pid={pid} ")))
        });
    }

    fn started(&self, name: &str) -> String {
        let file = self.home.join(format!("{name}.started"));
        until(|| fs::read_to_string(&file).is_ok_and(|s| !s.is_empty()));
        fs::read_to_string(file).unwrap()
    }

    fn prioritize(&self, target: &str) -> bool {
        self.command()
            .args(["prioritize", target])
            .output()
            .unwrap()
            .status
            .success()
    }

    fn release(&self, name: &str) {
        fs::write(self.home.join(format!("{name}.release")), "").unwrap();
    }
}

fn until(ok: impl Fn() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out waiting for scheduler"
        );
        sleep(Duration::from_millis(40));
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        for name in ["a", "b", "c", "d"] {
            let _ = fs::write(self.home.join(format!("{name}.release")), "");
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        for child in &mut self.children {
            while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
                sleep(Duration::from_millis(25));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = fs::remove_dir_all(&self.home);
    }
}

#[test]
fn queued_build_uses_new_capacity_without_restarting_holder() {
    let mut pool = Pool::new("resize");
    let holder = pool.launch("a");
    assert!(pool.started("a").ends_with(".rust_target 2\n"));
    let pid = pool.launch("b");
    pool.waiting(pid);
    fs::write(
        pool.home.join(".local/share/agent-cargo/config.toml"),
        "[pool",
    )
    .unwrap();
    sleep(Duration::from_millis(400));
    pool.configure(2, 5);
    assert!(pool.started("b").ends_with("/slot-1 5\n"));
    let status = pool.status();
    for id in [holder, pid] {
        assert!(
            status
                .lines()
                .any(|l| l.contains("BUSY") && l.contains(&format!("pid={id} ")))
        );
    }
}

#[test]
fn promotion_is_one_shot_and_never_preempts() {
    let mut pool = Pool::new("priority");
    let holder = pool.launch("a");
    pool.started("a");
    let older = pool.launch("b");
    pool.waiting(older);
    let newer = pool.launch("c");
    pool.waiting(newer);
    assert!(!pool.prioritize(&holder.to_string()));
    assert!(pool.prioritize(&older.to_string()));
    assert!(pool.prioritize(&newer.to_string()));
    assert!(
        pool.status()
            .lines()
            .any(|l| l.contains(&format!("pid={newer} ")) && l.contains("PRIORITY"))
    );
    assert!(!pool.prioritize("0"));
    assert!(!pool.home.join("c.started").exists());
    pool.release("a");
    pool.started("c");
    assert!(!pool.home.join("b.started").exists());
    assert!(!pool.prioritize(&newer.to_string()));
    assert!(!pool.status().contains("PRIORITY"));
    pool.release("c");
    pool.started("b");
}

#[test]
fn clearing_priority_restores_fifo_and_cancellation_unblocks_queue() {
    let mut pool = Pool::new("clear");
    pool.launch("a");
    pool.started("a");
    let b = pool.launch("b");
    pool.waiting(b);
    let c = pool.launch("c");
    pool.waiting(c);
    assert!(pool.prioritize(&c.to_string()));
    assert!(pool.prioritize("--clear"));
    pool.release("a");
    pool.started("b");
    let d = pool.launch("d");
    pool.waiting(d);
    assert!(pool.prioritize(&c.to_string()));
    pool.children[2].kill().unwrap();
    pool.children[2].wait().unwrap();
    assert!(!pool.prioritize(&c.to_string()));
    pool.release("b");
    pool.started("d");
}

#[test]
fn legacy_waiter_is_visible_but_cannot_receive_priority() {
    let pool = Pool::new("legacy");
    pool.status();
    let path = pool
        .home
        .join(".rust_target/.agent-cargo/wait-0-12345-1234567890");
    let mut file = fs::File::create_new(path).unwrap();
    file.lock().unwrap();
    use std::io::Write;
    write!(file, "codex  project  pid=12345").unwrap();
    assert!(
        pool.status()
            .lines()
            .any(|line| line.contains("pid=12345 ") && line.contains("LEGACY"))
    );
    assert!(!pool.prioritize("12345"));
}
