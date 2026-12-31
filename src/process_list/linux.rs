//! What Linux tells about processes, in `/proc`.

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::OnceLock;

use jiff::{SignedDuration, Timestamp};

use super::{Launch, Process, ProcessId, lossy, path, texts};

/// What the path of a directory ends with once it was removed.
const REMOVED: &[u8] = b" (deleted)";

fn file(pid: u32, name: &str) -> PathBuf {
    PathBuf::from(format!("/proc/{pid}/{name}"))
}

pub(super) fn pids() -> Vec<u32> {
    let entries = fs::read_dir("/proc").into_iter().flatten().flatten();
    let names = entries.map(|entry| entry.file_name());
    names
        .filter_map(|name| name.to_str()?.parse().ok())
        .collect()
}

pub(super) fn read(pid: u32) -> Option<Process> {
    // SAFETY: this only reads who runs this process.
    let own_user = unsafe { libc::geteuid() };
    if fs::metadata(format!("/proc/{pid}")).ok()?.uid() != own_user {
        return None;
    }
    let stat = lossy(&fs::read(file(pid, "stat")).ok()?);
    // The name can contain anything, also spaces and parentheses.
    let (_, rest) = stat.split_once('(')?;
    let (name, rest) = rest.rsplit_once(')')?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let &[state, parent, _, session, terminal, ..] = &fields[..] else {
        return None;
    };
    if matches!(state, "Z" | "X" | "x") {
        return None;
    }
    let began: u64 = fields.get(19)?.parse().ok()?;
    let since_boot = began.checked_mul(1000)? / ticks_per_second();
    let since_boot = SignedDuration::from_millis(since_boot.try_into().ok()?);
    Some(Process {
        id: ProcessId { pid, began },
        began_at: booted_at()?.checked_add(since_boot).ok()?,
        parent: parent.parse().ok()?,
        session: session.parse().ok()?,
        has_terminal: terminal != "0",
        had_terminal: false,
        name: name.to_string(),
    })
}

/// The unit in which the system counts when a process has begun.
fn ticks_per_second() -> u64 {
    // SAFETY: this only reads a setting.
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    u64::try_from(ticks)
        .ok()
        .filter(|it| *it > 0)
        .unwrap_or(100)
}

fn booted_at() -> Option<Timestamp> {
    static BOOTED_AT: OnceLock<Option<Timestamp>> = OnceLock::new();
    *BOOTED_AT.get_or_init(|| {
        let uptime = fs::read_to_string("/proc/uptime").ok()?;
        let seconds: f64 = uptime.split_whitespace().next()?.parse().ok()?;
        let uptime = SignedDuration::try_from_secs_f64(seconds).ok()?;
        Timestamp::now().checked_sub(uptime).ok()
    })
}

pub(super) fn directory(pid: u32) -> Option<PathBuf> {
    let directory = fs::read_link(file(pid, "cwd")).ok()?;
    let bytes = directory.as_os_str().as_bytes();
    Some(path(bytes.strip_suffix(REMOVED).unwrap_or(bytes)))
}

pub(super) fn launch(pid: u32) -> Option<Launch> {
    let list = |name: &str| {
        let bytes = fs::read(file(pid, name)).ok()?;
        let bytes = bytes.strip_suffix(&[0]).unwrap_or(&bytes);
        // Splitting nothing would still return one empty text.
        let texts = texts(bytes).filter(|_| !bytes.is_empty());
        Some(texts.map(lossy).collect::<Vec<_>>())
    };
    let program = fs::read_link(file(pid, "exe")).unwrap_or_default();
    let bytes = program.as_os_str().as_bytes();
    Some(Launch {
        program: path(bytes.strip_suffix(REMOVED).unwrap_or(bytes)),
        arguments: list("cmdline")?,
        environment: list("environ"),
    })
}
