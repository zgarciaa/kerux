//! Memory of a running process: RSS (Working Set on Windows), its private
//! part (private working set on Windows, `smaps_rollup` private on Linux),
//! which is the idle budget line, and on Windows the private commit
//! (Private Bytes), recorded for context.

use std::io;
use std::process::{Child, ExitStatus};

/// One memory sample, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mem {
    pub rss: u64,
    /// Resident pages no other process shares: Windows private working set
    /// (Task Manager's "Memory" column), Linux `Private_*` of `smaps_rollup`.
    pub private: u64,
    /// Windows Private Bytes (committed private memory, resident or not).
    /// `None` on Linux.
    pub commit: Option<u64>,
}

impl Mem {
    /// The larger of each field: the strict reading of several samples.
    pub fn max(self, other: Mem) -> Mem {
        Mem {
            rss: self.rss.max(other.rss),
            private: self.private.max(other.private),
            commit: self.commit.max(other.commit),
        }
    }
}

/// Samples `child` now. `None` if it exited or the OS refused.
#[cfg(windows)]
pub fn of(child: &Child) -> Option<Mem> {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
    };

    // `_EX2` (Windows 10 1809 and later) adds the private working set.
    // SAFETY: `PROCESS_MEMORY_COUNTERS_EX2` is plain data, valid when zeroed.
    let mut counters: PROCESS_MEMORY_COUNTERS_EX2 = unsafe { std::mem::zeroed() };
    let size = u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS_EX2>()).ok()?;
    // SAFETY: the handle is the child's process handle, open with full access
    // while `child` lives; the pointer and size describe `counters`.
    let ok = unsafe {
        GetProcessMemoryInfo(
            child.as_raw_handle(),
            (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            size,
        )
    };
    (ok != 0).then_some(Mem {
        rss: counters.WorkingSetSize as u64,
        private: counters.PrivateWorkingSetSize as u64,
        commit: Some(counters.PrivateUsage as u64),
    })
}

/// Samples `child` now. `None` if it exited or `/proc` could not be read.
#[cfg(target_os = "linux")]
pub fn of(child: &Child) -> Option<Mem> {
    let pid = child.id();
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let rollup = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).ok()?;
    Some(Mem {
        rss: vm_rss(&status)?,
        private: smaps_private(&rollup)?,
        commit: None,
    })
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn of(_child: &Child) -> Option<Mem> {
    None
}

/// Waits for `child` and gives its peak RSS (Peak Working Set on Windows).
#[cfg(windows)]
pub fn wait_with_peak(child: &mut Child) -> io::Result<(ExitStatus, Option<u64>)> {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };

    let status = child.wait()?;
    // SAFETY: `PROCESS_MEMORY_COUNTERS` is plain data, valid when zeroed.
    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: the handle stays open while `child` lives, and Windows keeps
    // the peak of a process that exited; the pointer and size describe
    // `counters`.
    let ok = unsafe { GetProcessMemoryInfo(child.as_raw_handle(), &raw mut counters, size) };
    let peak = counters.PeakWorkingSetSize as u64;
    Ok((status, (ok != 0 && peak > 0).then_some(peak)))
}

/// Waits for `child` and gives its peak RSS: the last `VmHWM` before it
/// exits, read without pause because `/proc` drops it at the exit.
#[cfg(target_os = "linux")]
pub fn wait_with_peak(child: &mut Child) -> io::Result<(ExitStatus, Option<u64>)> {
    let path = format!("/proc/{}/status", child.id());
    let mut peak = None;
    loop {
        if let Ok(status) = std::fs::read_to_string(&path) {
            peak = peak.max(status.lines().find_map(|line| kib_field(line, "VmHWM:")));
        }
        if let Some(status) = child.try_wait()? {
            return Ok((status, peak));
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn wait_with_peak(child: &mut Child) -> io::Result<(ExitStatus, Option<u64>)> {
    Ok((child.wait()?, None))
}

/// `VmRSS` of `/proc/<pid>/status`, in bytes.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn vm_rss(status: &str) -> Option<u64> {
    status.lines().find_map(|line| kib_field(line, "VmRSS:"))
}

/// `Private_Clean + Private_Dirty + Private_Hugetlb` of
/// `/proc/<pid>/smaps_rollup`, in bytes.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn smaps_private(rollup: &str) -> Option<u64> {
    let fields = ["Private_Clean:", "Private_Dirty:", "Private_Hugetlb:"];
    let mut found = false;
    let total = rollup
        .lines()
        .filter_map(|line| fields.iter().find_map(|f| kib_field(line, f)))
        .inspect(|_| found = true)
        .sum();
    found.then_some(total)
}

/// `<name>   1234 kB` → 1234 × 1024.
fn kib_field(line: &str, name: &str) -> Option<u64> {
    let rest = line.strip_prefix(name)?.trim();
    let kib: u64 = rest.strip_suffix("kB")?.trim().parse().ok()?;
    Some(kib * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_vm_rss() {
        let status = "Name:\tkerux-gui\nVmPeak:\t  900000 kB\nVmRSS:\t   51200 kB\nThreads:\t12\n";
        assert_eq!(vm_rss(status), Some(51200 * 1024));
        assert_eq!(vm_rss("Name:\tx\n"), None);
    }

    #[test]
    fn sums_private_fields_of_smaps_rollup() {
        let rollup = "00400000-7ffd [rollup]\nRss:              60000 kB\n\
                      Shared_Clean:      20000 kB\nPrivate_Clean:      1000 kB\n\
                      Private_Dirty:     30000 kB\nPrivate_Hugetlb:        0 kB\n";
        assert_eq!(smaps_private(rollup), Some(31000 * 1024));
        assert_eq!(smaps_private("Rss: 1 kB\n"), None);
    }

    #[test]
    fn max_takes_each_field_apart() {
        let a = Mem {
            rss: 10,
            private: 5,
            commit: Some(9),
        };
        let b = Mem {
            rss: 8,
            private: 7,
            commit: Some(11),
        };
        assert_eq!(
            a.max(b),
            Mem {
                rss: 10,
                private: 7,
                commit: Some(11),
            }
        );
    }
}
