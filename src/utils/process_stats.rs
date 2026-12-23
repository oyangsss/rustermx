//! Cheap, dependency-light process statistics for the diagnostics panel.
//!
//! Memory is the resident set size (working set on Windows, `VmRSS` on
//! Linux). CPU usage is the process CPU time consumed between two samples,
//! divided by wall time and the number of logical CPUs.

use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub struct ProcessStats {
    pub rss_bytes: Option<u64>,
    /// Highest resident set size since the process started.
    pub peak_rss_bytes: Option<u64>,
    pub cpu_percent: Option<f32>,
    last_sample: Option<(Instant, Duration)>,
    last_refresh: Option<Instant>,
}

impl ProcessStats {
    /// Refreshes the numbers if at least `min_interval` has passed.
    /// Returns `true` when a new sample was taken.
    pub fn refresh_every(&mut self, min_interval: Duration) -> bool {
        if let Some(t) = self.last_refresh {
            if t.elapsed() < min_interval {
                return false;
            }
        }
        self.refresh();
        true
    }

    pub fn refresh(&mut self) {
        let now = Instant::now();
        self.last_refresh = Some(now);
        let mem = memory();
        self.rss_bytes = mem.map(|m| m.0);
        self.peak_rss_bytes = mem.map(|m| m.1);
        if let Some(cpu) = cpu_time() {
            if let Some((t0, c0)) = self.last_sample {
                let wall = now.duration_since(t0).as_secs_f32();
                if wall > 0.0 {
                    let cpus = std::thread::available_parallelism()
                        .map(|n| n.get())
                        .unwrap_or(1) as f32;
                    let used = cpu.saturating_sub(c0).as_secs_f32();
                    self.cpu_percent = Some((used / wall / cpus * 100.0).clamp(0.0, 100.0));
                }
            }
            self.last_sample = Some((now, cpu));
        }
    }
}

/// Formats a byte count as `12.3 MB`.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[unit])
    }
}

/// (current, peak) resident set size.
#[cfg(windows)]
fn memory() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: PROCESS_MEMORY_COUNTERS is a plain C struct; zeroed is a valid
    // initial state and `cb` tells the API its size.
    unsafe {
        let mut counters: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let ok = GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb);
        (ok != 0).then_some((
            counters.WorkingSetSize as u64,
            counters.PeakWorkingSetSize as u64,
        ))
    }
}

#[cfg(windows)]
fn cpu_time() -> Option<Duration> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: all out-pointers reference valid stack FILETIMEs.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    if ok == 0 {
        return None;
    }
    let ticks = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
    // FILETIME is in 100 ns units.
    Some(Duration::from_nanos((ticks(kernel) + ticks(user)) * 100))
}

#[cfg(target_os = "linux")]
fn memory() -> Option<(u64, u64)> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let field = |name: &str| {
        status.lines().find_map(|line| {
            let rest = line.strip_prefix(name)?;
            let kb: u64 = rest.trim().trim_end_matches("kB").trim().parse().ok()?;
            Some(kb * 1024)
        })
    };
    let rss = field("VmRSS:")?;
    Some((rss, field("VmHWM:").unwrap_or(rss)))
}

#[cfg(target_os = "linux")]
fn cpu_time() -> Option<Duration> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    // The command name may contain spaces, so parse after the last ')'.
    let rest = &stat[stat.rfind(')')? + 1..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // After ')' field 0 is `state`; utime and stime are fields 11 and 12.
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    // USER_HZ is 100 on all mainstream Linux kernels.
    Some(Duration::from_millis((utime + stime) * 10))
}

#[cfg(target_os = "macos")]
fn usage() -> Option<libc::rusage> {
    // SAFETY: a plain C structure that the call fills in.
    unsafe {
        let mut u: libc::rusage = std::mem::zeroed();
        (libc::getrusage(libc::RUSAGE_SELF, &mut u) == 0).then_some(u)
    }
}

#[cfg(target_os = "macos")]
fn memory() -> Option<(u64, u64)> {
    let size = std::mem::size_of::<libc::proc_taskinfo>() as i32;
    // SAFETY: the buffer is a plain C structure of the size given.
    let now = unsafe {
        let mut t: libc::proc_taskinfo = std::mem::zeroed();
        let n = libc::proc_pidinfo(
            std::process::id() as i32,
            libc::PROC_PIDTASKINFO,
            0,
            (&raw mut t).cast(),
            size,
        );
        (n == size).then_some(t.pti_resident_size)?
    };
    // macOS reports the peak in bytes.
    let peak = usage().map_or(now, |u| u.ru_maxrss as u64);
    Some((now, peak.max(now)))
}

#[cfg(target_os = "macos")]
fn cpu_time() -> Option<Duration> {
    let u = usage()?;
    let time = |t: libc::timeval| {
        Duration::from_secs(t.tv_sec as u64) + Duration::from_micros(t.tv_usec as u64)
    };
    Some(time(u.ru_utime) + time(u.ru_stime))
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn memory() -> Option<(u64, u64)> {
    None
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn cpu_time() -> Option<Duration> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_bytes() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(50 * 1024 * 1024), "50.0 MB");
    }

    #[test]
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    fn reads_own_memory() {
        let mut s = ProcessStats::default();
        s.refresh();
        assert!(s.rss_bytes.unwrap_or(0) > 0);
    }
}
