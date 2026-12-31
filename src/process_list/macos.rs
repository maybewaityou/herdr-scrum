//! What macOS tells about processes.

use std::ffi::{c_char, c_int, c_void};
use std::mem::{MaybeUninit, size_of};
use std::path::PathBuf;
use std::ptr;

use jiff::Timestamp;

use super::{Launch, Process, ProcessId, lossy, path, texts};

/// `PROC_FLAG_CONTROLT` of `sys/proc_info.h`: it has a terminal, or had one that is gone.
const HAS_OR_HAD_TERMINAL: u32 = 0x80;
/// `NODEV`: no terminal.
const NO_DEVICE: u32 = u32::MAX;

pub(super) fn pids() -> Vec<u32> {
    // SAFETY: without a buffer, this only returns how many there are.
    let count = unsafe { libc::proc_listallpids(ptr::null_mut(), 0) };
    // Others can start in between.
    let mut pids: Vec<c_int> = vec![0; usize::try_from(count).unwrap_or(0) + 64];
    let size = c_int::try_from(pids.len() * size_of::<c_int>()).unwrap_or(c_int::MAX);
    // SAFETY: the buffer has this size.
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), size) };
    pids.truncate(usize::try_from(count).unwrap_or(0));
    let pids = pids.into_iter().filter_map(|pid| u32::try_from(pid).ok());
    pids.filter(|pid| *pid > 0).collect()
}

pub(super) fn read(pid: u32) -> Option<Process> {
    let info: libc::proc_bsdinfo = info(pid, libc::PROC_PIDTBSDINFO)?;
    // SAFETY: this only reads who runs this process.
    let own_user = unsafe { libc::geteuid() };
    if info.pbi_status == libc::SZOMB || info.pbi_uid != own_user {
        return None;
    }
    // SAFETY: this only asks for the session of a process.
    let session = unsafe { libc::getsid(c_int::try_from(pid).ok()?) };
    let has_terminal = info.e_tdev != NO_DEVICE;
    let began = info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec;
    let name = text(&info.pbi_name);
    Some(Process {
        id: ProcessId { pid, began },
        began_at: Timestamp::from_microsecond(began.try_into().ok()?).ok()?,
        parent: info.pbi_ppid,
        session: u32::try_from(session).ok()?,
        has_terminal,
        had_terminal: !has_terminal && info.pbi_flags & HAS_OR_HAD_TERMINAL != 0,
        name: match name.is_empty() {
            true => text(&info.pbi_comm),
            false => name,
        },
    })
}

/// `flavor` is the one that `T` belongs to.
fn info<T>(pid: u32, flavor: c_int) -> Option<T> {
    let mut info = MaybeUninit::<T>::zeroed();
    let size = c_int::try_from(size_of::<T>()).ok()?;
    let pid = c_int::try_from(pid).ok()?;
    // SAFETY: the buffer has this size, and the system writes at most that much.
    let written = unsafe { libc::proc_pidinfo(pid, flavor, 0, info.as_mut_ptr().cast(), size) };
    // SAFETY: it is plain data, and the system has filled in all of it.
    (written == size).then(|| unsafe { info.assume_init() })
}

fn text(chars: &[c_char]) -> String {
    let bytes = chars.iter().map(|char| char.to_ne_bytes()[0]);
    lossy(&bytes.take_while(|byte| *byte != 0).collect::<Vec<u8>>())
}

pub(super) fn directory(pid: u32) -> Option<PathBuf> {
    let info: libc::proc_vnodepathinfo = info(pid, libc::PROC_PIDVNODEPATHINFO)?;
    // The system has one array, which the `libc` crate declares in two dimensions.
    let bytes = info.pvi_cdir.vip_path.as_flattened().iter();
    let bytes = bytes.map(|char| char.to_ne_bytes()[0]);
    let bytes: Vec<u8> = bytes.take_while(|byte| *byte != 0).collect();
    (!bytes.is_empty()).then(|| path(&bytes))
}

pub(super) fn launch(pid: u32) -> Option<Launch> {
    let bytes = arguments(pid)?;
    // How many arguments there are, the path of the program, and after some zero bytes the
    // arguments and the environment. What the system adds for the program comes after an empty
    // text, or takes the place of an environment that it keeps to itself.
    let (count, bytes) = bytes.split_first_chunk::<{ size_of::<c_int>() }>()?;
    let count = usize::try_from(c_int::from_ne_bytes(*count)).ok()?;
    let end = bytes.iter().position(|byte| *byte == 0)?;
    let (program, rest) = bytes.split_at(end);
    let begin = rest.iter().position(|byte| *byte != 0)?;
    let mut rest = texts(&rest[begin..]);
    let arguments = rest.by_ref().take(count).map(lossy).collect();
    let environment: Vec<String> = rest.take_while(|it| !it.is_empty()).map(lossy).collect();
    Some(Launch {
        program: path(program),
        arguments,
        environment: (!environment.is_empty()).then_some(environment),
    })
}

fn arguments(pid: u32) -> Option<Vec<u8>> {
    let mut which = [
        libc::CTL_KERN,
        libc::KERN_PROCARGS2,
        c_int::try_from(pid).ok()?,
    ];
    let mut ask = |buffer: *mut c_void, size: &mut usize| {
        // SAFETY: the system writes at most `size` bytes to `buffer`, or only their number to
        // `size` if there is no buffer.
        let result =
            unsafe { libc::sysctl(which.as_mut_ptr(), 3, buffer, size, ptr::null_mut(), 0) };
        (result == 0).then_some(())
    };
    let mut size = 0;
    ask(ptr::null_mut(), &mut size)?;
    let mut bytes = vec![0; size];
    ask(bytes.as_mut_ptr().cast(), &mut size)?;
    bytes.truncate(size);
    Some(bytes)
}
