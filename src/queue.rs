use super::*;
use std::io::Read;

// The gate serializes enrollment, promotion and the final slot claim. A ticket's
// separate lease lives across sleeps, so a crashed waiter cannot block the queue.
pub(super) struct Queue {
    _gate: File,
    entries: Vec<Entry>,
    priority: PathBuf,
}

pub(super) struct Ticket {
    path: PathBuf,
    _lease: File,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

struct Entry {
    path: PathBuf,
    pid: u32,
    time: u128,
    promoted: bool,
}

impl Queue {
    pub(super) fn lock(state: &Path) -> Result<Self> {
        let gate = open(&state.join("queue-lock"), true)?;
        gate.lock()?;
        let priority = state.join("queue-priority");
        let mut selected = String::new();
        open(&priority, true)?.read_to_string(&mut selected)?;
        let mut entries = Vec::new();
        for item in fs::read_dir(state)? {
            let item = item?;
            let name = item.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(key) = name.strip_prefix("wait-v2-") else {
                continue;
            };
            let Some((pid, time)) = key.split_once('-') else {
                continue;
            };
            let (Ok(pid), Ok(time)) = (pid.parse(), time.parse()) else {
                continue;
            };
            let path = item.path();
            match acquire(&path, false) {
                Ok(None) => entries.push(Entry {
                    path,
                    pid,
                    time,
                    promoted: name == selected,
                }),
                Ok(Some(_)) => {
                    let _ = fs::remove_file(path);
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            }
        }
        entries.sort_by_key(|e| (!e.promoted, e.time, e.pid));
        if !selected.is_empty() && !entries.iter().any(|e| e.promoted) {
            write(&priority, "")?;
        }
        Ok(Self {
            _gate: gate,
            entries,
            priority,
        })
    }

    pub(super) fn enroll(&self, state: &Path, who: &str) -> Result<Ticket> {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(Error::other)?
            .as_nanos();
        let path = state.join(format!("wait-v2-{}-{time}", std::process::id()));
        let mut file = File::create_new(&path)?;
        file.lock()?;
        file.write_all(who.as_bytes())?;
        Ok(Ticket { path, _lease: file })
    }

    pub(super) fn is_turn(&self, ticket: Option<&Ticket>) -> bool {
        self.entries
            .first()
            .is_none_or(|first| ticket.is_some_and(|t| t.path == first.path))
    }

    pub(super) fn prioritize(&self, target: &str) -> Result<u8> {
        if target == "--clear" {
            write(&self.priority, "")?;
            println!("Priority cleared");
            return Ok(0);
        }
        let pid = target
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| Error::other("usage: agent-cargo prioritize <PID> | --clear"))?;
        let entry = self.entries.iter().find(|e| e.pid == pid).ok_or_else(|| {
            Error::other(format!(
                "pid={pid} is not waiting in this queue (legacy tasks cannot be prioritized)"
            ))
        })?;
        let key = entry
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| Error::other("invalid queue ticket"))?;
        write(&self.priority, key)?;
        println!("Next in queue: pid={pid}");
        Ok(0)
    }

    pub(super) fn show(&self) -> Result<()> {
        for e in &self.entries {
            let mut who = String::new();
            open(&e.path, false)?.read_to_string(&mut who)?;
            let flag = if e.promoted { " PRIORITY" } else { "" };
            println!("Waiting {who}  {}s{flag}", age(&e.path));
        }
        Ok(())
    }
}
