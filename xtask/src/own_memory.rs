//! Memory of the calling process: its RSS now and its peak RSS so far
//! (Working Set and Peak Working Set on Windows, `VmRSS` and `VmHWM` on
//! Linux). Tests that must not hold a large input whole (Phase 1 milestone
//! 8: a 100 MB body is streamed) compare the peak after the work with the
//! RSS before it. `None` where the OS gives no reading (macOS here).

/// RSS now and the peak so far, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rss {
    pub now: u64,
    pub peak: u64,
}

/// The calling process's [`Rss`].
#[cfg(windows)]
pub fn rss() -> Option<Rss> {
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    // SAFETY: `PROCESS_MEMORY_COUNTERS` is plain data, valid when zeroed.
    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    let size = u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS>()).ok()?;
    // SAFETY: `GetCurrentProcess` returns a pseudo handle that needs no
    // closing; the pointer and size describe `counters`.
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &raw mut counters, size) };
    (ok != 0).then_some(Rss {
        now: counters.WorkingSetSize as u64,
        peak: counters.PeakWorkingSetSize as u64,
    })
}

/// The calling process's [`Rss`].
#[cfg(target_os = "linux")]
pub fn rss() -> Option<Rss> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let field = |name: &str| {
        status.lines().find_map(|line| {
            let kib: u64 = line
                .strip_prefix(name)?
                .trim()
                .strip_suffix("kB")?
                .trim()
                .parse()
                .ok()?;
            Some(kib * 1024)
        })
    };
    Some(Rss {
        now: field("VmRSS:")?,
        peak: field("VmHWM:")?,
    })
}

/// The calling process's [`Rss`]: not read on this OS.
#[cfg(not(any(windows, target_os = "linux")))]
pub fn rss() -> Option<Rss> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_this_process() {
        if !cfg!(any(windows, target_os = "linux")) {
            return;
        }
        let rss = rss().expect("a reading on Windows and Linux");
        assert!(rss.now > 0);
        assert!(rss.peak >= rss.now, "{rss:?}");
    }
}
