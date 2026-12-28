use serde_json::{Value, json};
#[cfg(unix)]
use std::fs;
use std::io;
#[cfg(unix)]
pub fn stats() -> io::Result<Value> {
    let rss = fs::read_to_string("/proc/self/statm")?
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<u64>()
        .unwrap()
        * 4096;
    let stat = fs::read_to_string("/proc/self/stat")?;
    let ticks: u64 = stat
        .rsplit_once(')')
        .unwrap()
        .1
        .split_whitespace()
        .skip(11)
        .take(2)
        .map(|s| s.parse::<u64>().unwrap())
        .sum();
    Ok(
        json!({"rss":rss,"cpu":ticks as f64 / unsafe{libc::sysconf(libc::_SC_CLK_TCK)} as f64,"fds":fs::read_dir("/proc/self/fd")?.count()}),
    )
}
#[cfg(windows)]
pub fn stats() -> io::Result<Value> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::{GetCurrentProcess, GetProcessHandleCount, GetProcessTimes},
    };
    let mut mem = PROCESS_MEMORY_COUNTERS::default();
    let mut count = 0;
    let [mut start, mut exit, mut user, mut kernel] = [FILETIME::default(); 4];
    let ticks = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
    unsafe {
        let h = GetCurrentProcess();
        if K32GetProcessMemoryInfo(
            h,
            &mut mem,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ) == 0
            || GetProcessHandleCount(h, &mut count) == 0
            || GetProcessTimes(h, &mut start, &mut exit, &mut kernel, &mut user) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(json!({"rss":mem.WorkingSetSize,"cpu":(ticks(user)+ticks(kernel)) as f64/1e7,"fds":count}))
}
