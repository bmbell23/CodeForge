//! The few places CodeForge talks to the OS directly, with a Linux and a macOS
//! version of each (#158). Everything else is portable Unix; keep it that way by
//! adding any new `/proc`-style dependency here rather than at the call site.

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

/// A command that is killed if it outlives `secs`, so a wedged nvim or a dead
/// network can never hang the server.
#[cfg(not(target_os = "macos"))]
pub fn bounded(secs: u32, program: &str) -> Command {
    let mut cmd = Command::new("timeout");
    cmd.arg(secs.to_string()).arg(program);
    cmd
}

/// macOS ships no `timeout`. A pending alarm survives `exec`, and SIGALRM's
/// default action is to terminate. Unlike `timeout` this signals only the
/// program itself, not its children, so a caller whose program spawns helpers
/// must not wait on pipes those helpers inherit.
#[cfg(target_os = "macos")]
pub fn bounded(secs: u32, program: &str) -> Command {
    let mut cmd = Command::new(program);
    // SAFETY: alarm is async-signal-safe and touches no memory.
    unsafe {
        cmd.pre_exec(move || {
            libc::alarm(secs);
            Ok(())
        });
    }
    cmd
}

/// Run `cmd` in its own session, so it outlives the terminal that started it.
/// Done in the child rather than via the `setsid` binary, which macOS lacks.
pub fn detach(cmd: &mut Command) -> &mut Command {
    // SAFETY: setsid is async-signal-safe and touches no memory.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        })
    }
}

#[cfg(not(target_os = "macos"))]
pub use linux::{mem_percent, proc_cwd, read_cpu};
#[cfg(target_os = "macos")]
pub use macos::{mem_percent, proc_cwd, read_cpu};

#[cfg(not(target_os = "macos"))]
mod linux {
    use super::PathBuf;

    /// Read a process's current working directory via /proc.
    pub fn proc_cwd(pid: u32) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
    }

    /// Read the aggregate CPU counters from `/proc/stat` as `(idle, total)` jiffies.
    pub fn read_cpu() -> Option<(u64, u64)> {
        let stat = std::fs::read_to_string("/proc/stat").ok()?;
        let line = stat.lines().next()?; // "cpu  user nice system idle iowait irq ..."
        let vals: Vec<u64> = line
            .split_whitespace()
            .skip(1)
            .filter_map(|v| v.parse().ok())
            .collect();
        if vals.len() < 4 {
            return None;
        }
        let idle = vals[3] + vals.get(4).copied().unwrap_or(0); // idle + iowait
        let total: u64 = vals.iter().sum();
        Some((idle, total))
    }

    /// Used-memory percentage from `/proc/meminfo`.
    pub fn mem_percent() -> Option<u8> {
        let info = std::fs::read_to_string("/proc/meminfo").ok()?;
        let mut total = 0u64;
        let mut avail = 0u64;
        for line in info.lines() {
            let mut it = line.split_whitespace();
            match it.next() {
                Some("MemTotal:") => total = it.next()?.parse().ok()?,
                Some("MemAvailable:") => avail = it.next()?.parse().ok()?,
                _ => {}
            }
        }
        if total == 0 {
            return None;
        }
        Some((((total - avail) as f64 / total as f64) * 100.0).round() as u8)
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::PathBuf;
    use std::ffi::{c_int, c_void, CStr, OsStr};
    use std::mem::{size_of, zeroed};
    use std::os::unix::ffi::OsStrExt;
    use std::sync::OnceLock;

    /// Read a process's current working directory via libproc.
    pub fn proc_cwd(pid: u32) -> Option<PathBuf> {
        // SAFETY: the kernel writes at most `size` bytes into a zeroed struct of
        // that size, and the path is NUL-terminated within its MAXPATHLEN field.
        unsafe {
            let mut info: libc::proc_vnodepathinfo = zeroed();
            let size = size_of::<libc::proc_vnodepathinfo>() as c_int;
            let n = libc::proc_pidinfo(
                pid as c_int,
                libc::PROC_PIDVNODEPATHINFO,
                0,
                (&mut info as *mut libc::proc_vnodepathinfo).cast::<c_void>(),
                size,
            );
            if n != size {
                return None;
            }
            let path = CStr::from_ptr(info.pvi_cdir.vip_path.as_ptr().cast());
            (!path.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(path.to_bytes())))
        }
    }

    /// The host port, fetched once: each `mach_host_self` call takes another
    /// reference that would never be released.
    fn host() -> libc::mach_port_t {
        static HOST: OnceLock<libc::mach_port_t> = OnceLock::new();
        // libc deprecates this in favour of the `mach2` crate; one call doesn't
        // earn another dependency.
        #[allow(deprecated)]
        // SAFETY: takes no arguments and cannot fail.
        *HOST.get_or_init(|| unsafe { libc::mach_host_self() })
    }

    /// Aggregate CPU counters as `(idle, total)` ticks.
    pub fn read_cpu() -> Option<(u64, u64)> {
        // SAFETY: `count` tells the kernel how much room `info` has.
        let info = unsafe {
            let mut info: libc::host_cpu_load_info = zeroed();
            let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
            let rc = libc::host_statistics64(
                host(),
                libc::HOST_CPU_LOAD_INFO,
                (&mut info as *mut libc::host_cpu_load_info).cast(),
                &mut count,
            );
            if rc != libc::KERN_SUCCESS {
                return None;
            }
            info
        };
        let idle = u64::from(info.cpu_ticks[libc::CPU_STATE_IDLE as usize]);
        let total = info.cpu_ticks.iter().map(|&t| u64::from(t)).sum();
        Some((idle, total))
    }

    /// Used-memory percentage: active + wired + compressed, which is close to
    /// what Activity Monitor calls "Memory Used". Cached files don't count.
    pub fn mem_percent() -> Option<u8> {
        // SAFETY: both calls are told the size of the buffer they fill.
        unsafe {
            let mut vm: libc::vm_statistics64 = zeroed();
            let mut count = libc::HOST_VM_INFO64_COUNT;
            let rc = libc::host_statistics64(
                host(),
                libc::HOST_VM_INFO64,
                (&mut vm as *mut libc::vm_statistics64).cast(),
                &mut count,
            );
            if rc != libc::KERN_SUCCESS {
                return None;
            }
            let mut total = 0u64;
            let mut len = size_of::<u64>();
            let rc = libc::sysctlbyname(
                c"hw.memsize".as_ptr(),
                (&mut total as *mut u64).cast::<c_void>(),
                &mut len,
                std::ptr::null_mut(),
                0,
            );
            let page = libc::sysconf(libc::_SC_PAGESIZE);
            if rc != 0 || total == 0 || page <= 0 {
                return None;
            }
            let pages = u64::from(vm.active_count)
                + u64::from(vm.wire_count)
                + u64::from(vm.compressor_page_count);
            let used = pages * page as u64;
            Some(((used as f64 / total as f64) * 100.0).round().min(100.0) as u8)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn bounded_kills_a_command_that_overruns() {
        let start = Instant::now();
        let status = bounded(1, "sleep").arg("20").status().unwrap();
        assert!(!status.success());
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn bounded_passes_a_quick_command_through() {
        let out = bounded(5, "echo").arg("hi").output().unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, b"hi\n");
    }

    #[test]
    fn detach_starts_a_new_session() {
        let mut cmd = Command::new("sleep");
        let mut child = detach(cmd.arg("20")).spawn().unwrap();
        let pid = child.id() as libc::pid_t;
        // SAFETY: getsid only reads process state.
        let sid = unsafe { libc::getsid(pid) };
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(sid, pid);
    }

    #[test]
    fn proc_cwd_reads_a_live_process() {
        let cwd = proc_cwd(std::process::id()).unwrap();
        assert_eq!(
            cwd.canonicalize().unwrap(),
            std::env::current_dir().unwrap().canonicalize().unwrap()
        );
    }

    #[test]
    fn cpu_and_memory_are_readable() {
        assert!(read_cpu().is_some_and(|(idle, total)| idle <= total && total > 0));
        assert!(mem_percent().is_some_and(|m| m > 0 && m <= 100));
    }
}
