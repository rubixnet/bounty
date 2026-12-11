//! `traction-budget`: the Step 1 Exit Gate 6 measurement (the "Idle Budget").
//!
//! Spawns a real, release-built `traction-daemon` (temp data dir, temp
//! socket, ephemeral port), registers one throwaway Project through
//! `/v1/project`, leaves presence on and visual proof off, waits for the
//! warm-up, samples the daemon from outside once per interval for the window,
//! prints ONE JSON report on stdout and exits non-zero on a breach.
//!
//! Options: `--daemon <path>` (default: `traction-daemon` next to this
//! binary), `--warmup-secs <n>` (default 30), `--window-secs <n>` (default
//! 60), `--interval-ms <n>` (default 1000), `--report <file>` (also write the
//! JSON there), `--extra-pid <pid>` or `--tray <path>` (a second process,
//! reported under `extra` with informational CPU and memory; `--tray` requires
//! a live, readable helper. It spawns the program and
//! stops it at the end).
//!
//! Memory semantics (the gate uses each OS's true RSS analogue):
//! - Linux: `VmRSS` gated (resident pages incl. shared); `RssAnon` recorded.
//! - macOS: `ri_phys_footprint` gated; `ri_resident_size` recorded (it counts
//!   shared framework `__TEXT` pages, ~12 MiB of the daemon's figure; human
//!   decision after ticket 01). Pages are 16 KiB on Apple Silicon.
//! - Windows: `WorkingSetSize` gated (includes shared DLL pages);
//!   `PrivateUsage` recorded.
//!
//! Gate: any gated sample >= 15 MiB fails; daemon CPU time / wall time over
//! the window >= 0.01 fails. Peak is reported, not separately gated.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// Any gated sample at or above this fails: 15 MiB.
const MEMORY_LIMIT_BYTES: u64 = 15 * 1024 * 1024;
/// CPU time / wall time at or above this fails: 1%.
const CPU_RATIO_LIMIT: f64 = 0.01;

/// One reading of another process.
#[derive(Debug, Clone, Copy)]
struct Reading {
    /// The gated resident figure, bytes.
    gated_bytes: u64,
    /// The recorded (not gated) figure, bytes.
    recorded_bytes: u64,
    /// User + system CPU time, nanoseconds.
    cpu_ns: u64,
}

/// Names of the two memory figures on this OS: (gated, recorded).
const fn metric_names() -> (&'static str, &'static str) {
    if cfg!(target_os = "linux") {
        ("VmRSS", "RssAnon")
    } else if cfg!(target_os = "macos") {
        ("phys_footprint", "resident_size")
    } else {
        ("WorkingSetSize", "PrivateUsage")
    }
}

/// Pure: fails when any gated sample reaches the limit.
fn gate_memory(gated_samples: &[u64]) -> Result<(), String> {
    match gated_samples.iter().find(|b| **b >= MEMORY_LIMIT_BYTES) {
        Some(b) => Err(format!(
            "gated memory sample {b} bytes >= limit {MEMORY_LIMIT_BYTES} bytes"
        )),
        None => Ok(()),
    }
}

/// Pure: CPU time / wall time (0 when no wall time elapsed).
#[allow(clippy::cast_precision_loss)]
fn cpu_ratio(cpu_ns: u64, wall_ns: u64) -> f64 {
    if wall_ns == 0 {
        0.0
    } else {
        cpu_ns as f64 / wall_ns as f64
    }
}

/// Pure: fails when the CPU ratio reaches the limit. Integer arithmetic so
/// the boundary is exact: `cpu * 100 >= wall`.
fn gate_cpu(cpu_ns: u64, wall_ns: u64) -> Result<(), String> {
    if wall_ns > 0 && u128::from(cpu_ns) * 100 >= u128::from(wall_ns) {
        Err(format!(
            "cpu ratio {:.5} >= limit {CPU_RATIO_LIMIT}",
            cpu_ratio(cpu_ns, wall_ns)
        ))
    } else {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
struct Summary {
    peak: u64,
    mean: u64,
}

fn summarize(values: &[u64]) -> Summary {
    let peak = values.iter().copied().max().unwrap_or(0);
    let sum: u128 = values.iter().map(|v| u128::from(*v)).sum();
    let mean = if values.is_empty() {
        0
    } else {
        u64::try_from(sum / values.len() as u128).unwrap_or(u64::MAX)
    };
    Summary { peak, mean }
}

// ---------------------------------------------------------------- readers

#[cfg(target_os = "linux")]
fn page_size() -> u64 {
    // SAFETY: sysconf has no preconditions.
    u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap_or(4096)
}

#[cfg(target_os = "linux")]
fn parse_status_kb(status: &str, key: &str) -> Option<u64> {
    let line = status.lines().find(|l| l.starts_with(key))?;
    let kb: u64 = line[key.len()..].split_whitespace().next()?.parse().ok()?;
    Some(kb * 1024)
}

/// `utime + stime` clock ticks from `/proc/<pid>/stat`. The command name may
/// hold spaces and parentheses, so fields count from the last `)`.
#[cfg(target_os = "linux")]
fn parse_stat_ticks(stat: &str) -> Option<u64> {
    let rest = &stat[stat.rfind(')')? + 1..];
    let mut fields = rest.split_whitespace();
    let utime: u64 = fields.nth(11)?.parse().ok()?;
    let stime: u64 = fields.next()?.parse().ok()?;
    Some(utime + stime)
}

#[cfg(target_os = "linux")]
fn read_process(pid: u32) -> std::io::Result<Reading> {
    let bad = |what: &str| std::io::Error::other(format!("cannot parse {what} of pid {pid}"));
    let status = std::fs::read_to_string(format!("/proc/{pid}/status"))?;
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
    // SAFETY: sysconf has no preconditions.
    let hz = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) })
        .ok()
        .filter(|hz| *hz > 0)
        .ok_or_else(|| bad("CLK_TCK"))?;
    let ticks = parse_stat_ticks(&stat).ok_or_else(|| bad("stat"))?;
    Ok(Reading {
        gated_bytes: parse_status_kb(&status, "VmRSS:").ok_or_else(|| bad("VmRSS"))?,
        recorded_bytes: parse_status_kb(&status, "RssAnon:").ok_or_else(|| bad("RssAnon"))?,
        cpu_ns: ticks.saturating_mul(1_000_000_000 / hz),
    })
}

#[cfg(target_os = "macos")]
fn page_size() -> u64 {
    // SAFETY: sysconf has no preconditions.
    u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap_or(16384)
}

/// `proc_pid_rusage(RUSAGE_INFO_V4)` works on another same-user process with
/// no entitlement (unlike `task_for_pid`). Its CPU times are in Mach absolute
/// time units, converted with `mach_timebase_info` (not 1:1 on Apple Silicon).
// libc marks the Mach timebase API deprecated in favour of the `mach2` crate;
// one call does not justify a new dependency.
#[allow(deprecated)]
#[cfg(target_os = "macos")]
fn read_process(pid: u32) -> std::io::Result<Reading> {
    let pid = libc::c_int::try_from(pid).map_err(std::io::Error::other)?;
    // SAFETY: zeroed is a valid bit pattern for this plain C struct, and the
    // kernel fills it through a correctly sized, aligned pointer.
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::proc_pid_rusage(
            pid,
            libc::RUSAGE_INFO_V4,
            (&raw mut info).cast::<libc::rusage_info_t>(),
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut timebase = libc::mach_timebase_info { numer: 0, denom: 0 };
    // SAFETY: valid out pointer.
    if unsafe { libc::mach_timebase_info(&raw mut timebase) } != 0 || timebase.denom == 0 {
        return Err(std::io::Error::other("mach_timebase_info failed"));
    }
    let ticks = info.ri_user_time.saturating_add(info.ri_system_time);
    let cpu_ns = u128::from(ticks) * u128::from(timebase.numer) / u128::from(timebase.denom);
    Ok(Reading {
        gated_bytes: info.ri_phys_footprint,
        recorded_bytes: info.ri_resident_size,
        cpu_ns: u64::try_from(cpu_ns).unwrap_or(u64::MAX),
    })
}

#[cfg(windows)]
fn page_size() -> u64 {
    use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
    // SAFETY: zeroed SYSTEM_INFO is valid; GetSystemInfo fills it.
    let mut info: SYSTEM_INFO = unsafe { std::mem::zeroed() };
    unsafe { GetSystemInfo(&raw mut info) };
    u64::from(info.dwPageSize)
}

#[cfg(windows)]
fn read_process(pid: u32) -> std::io::Result<Reading> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    let ft = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    // SAFETY: plain Win32 calls with valid out pointers; the handle is closed
    // on every path below.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let mut counters: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        counters.cb = u32::try_from(std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>()).unwrap();
        let mem_ok = GetProcessMemoryInfo(handle, (&raw mut counters).cast(), counters.cb);
        let mem_err = std::io::Error::last_os_error();
        let (mut creation, mut exit, mut kernel, mut user): (
            FILETIME,
            FILETIME,
            FILETIME,
            FILETIME,
        ) = std::mem::zeroed();
        let times_ok = GetProcessTimes(
            handle,
            &raw mut creation,
            &raw mut exit,
            &raw mut kernel,
            &raw mut user,
        );
        let times_err = std::io::Error::last_os_error();
        CloseHandle(handle);
        if mem_ok == 0 {
            return Err(mem_err);
        }
        if times_ok == 0 {
            return Err(times_err);
        }
        // An exited-but-not-reaped process still opens; its exit time is set.
        if ft(exit) != 0 {
            return Err(std::io::Error::other("process has exited"));
        }
        Ok(Reading {
            gated_bytes: counters.WorkingSetSize as u64,
            recorded_bytes: counters.PrivateUsage as u64,
            // FILETIME units are 100 ns.
            cpu_ns: (ft(kernel) + ft(user)).saturating_mul(100),
        })
    }
}

// ----------------------------------------------------------------- driver

struct Options {
    daemon: PathBuf,
    warmup: Duration,
    window: Duration,
    interval: Duration,
    report: Option<PathBuf>,
    extra_pid: Option<u32>,
    tray: Option<PathBuf>,
}

fn parse_args() -> Result<Options, String> {
    let mut o = Options {
        daemon: std::env::current_exe()
            .map_err(|e| e.to_string())?
            .with_file_name(format!("traction-daemon{}", std::env::consts::EXE_SUFFIX)),
        warmup: Duration::from_secs(30),
        window: Duration::from_secs(60),
        interval: Duration::from_millis(1000),
        report: None,
        extra_pid: None,
        tray: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        let num = |v: String| v.parse::<u64>().map_err(|_| format!("{arg}: bad number"));
        match arg.as_str() {
            "--daemon" => o.daemon = PathBuf::from(value()?),
            "--warmup-secs" => o.warmup = Duration::from_secs(num(value()?)?),
            "--window-secs" => o.window = Duration::from_secs(num(value()?)?),
            "--interval-ms" => o.interval = Duration::from_millis(num(value()?)?.max(1)),
            "--report" => o.report = Some(PathBuf::from(value()?)),
            "--extra-pid" => o.extra_pid = Some(num(value()?)?.try_into().map_err(|_| "bad pid")?),
            "--tray" => o.tray = Some(PathBuf::from(value()?)),
            _ => return Err(format!("unknown option {arg}")),
        }
    }
    Ok(o)
}

/// Kills the child when dropped so a failed run never leaks a daemon.
struct Guard(Child);

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_daemon(
    daemon: &Path,
    data_dir: &Path,
    home: &Path,
) -> Result<(Guard, SocketAddr), String> {
    let mut command = Command::new(daemon);
    command
        .arg("--data-dir")
        .arg(data_dir)
        .args(["--port", "0"])
        // A scratch home: the temp folder itself may never be a Project Root,
        // but a folder below `$HOME` may, and no real Harness data is read.
        .env("HOME", home)
        .env("USERPROFILE", home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    command.arg("--socket-path").arg(data_dir.join("d.sock"));
    let mut child = command
        .spawn()
        .map_err(|e| format!("cannot spawn {}: {e}", daemon.display()))?;
    let stderr = child.stderr.take().ok_or("no daemon stderr")?;
    let guard = Guard(child);
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut tx = Some(tx);
        // Keep draining after the address line so the daemon never blocks.
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if let Some(addr) = line.split("listening on ").nth(1)
                && let Some(tx) = tx.take()
            {
                let _ = tx.send(addr.trim().to_owned());
            }
        }
    });
    let addr = rx
        .recv_timeout(Duration::from_secs(30))
        .map_err(|_| "daemon did not report its address within 30 s")?;
    let addr = addr
        .parse()
        .map_err(|e| format!("bad address {addr}: {e}"))?;
    Ok((guard, addr))
}

fn register_project(addr: SocketAddr, token: &str, project: &Path) -> Result<(), String> {
    let body = json!({ "path": project.to_string_lossy() }).to_string();
    let request = format!(
        "POST /v1/project HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {token}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        addr.port(),
        body.len()
    );
    let mut stream =
        TcpStream::connect_timeout(&addr, Duration::from_secs(5)).map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|e| e.to_string())?;
    stream
        .write_all(request.as_bytes())
        .map_err(|e| e.to_string())?;
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
    let status = response.split_whitespace().nth(1).unwrap_or("");
    if status.starts_with('2') {
        Ok(())
    } else {
        Err(format!(
            "/v1/project answered {}",
            response.lines().next().unwrap_or("nothing")
        ))
    }
}

fn read_token(data_dir: &Path) -> Result<String, String> {
    let path = data_dir.join("daemon.token");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(token) = std::fs::read_to_string(&path)
            && !token.trim().is_empty()
        {
            return Ok(token.trim().to_owned());
        }
        if Instant::now() > deadline {
            return Err(format!("no token at {}", path.display()));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn scratch_dir() -> Result<PathBuf, String> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let dir = std::env::temp_dir().join(format!("tb-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(dir.join("data")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir.join("home/project")).map_err(|e| e.to_string())?;
    // Canonical, so the daemon's `$HOME` and the Project path agree.
    dir.canonicalize().map_err(|e| e.to_string())
}

fn sample_json(t_ms: u128, r: &Reading) -> Value {
    json!({
        "t_ms": t_ms as u64,
        "gated_bytes": r.gated_bytes,
        "recorded_bytes": r.recorded_bytes,
        "cpu_ns": r.cpu_ns,
    })
}

fn run(o: &Options) -> Result<(Value, bool), String> {
    let scratch = scratch_dir()?;
    let result = measure(o, &scratch);
    let _ = std::fs::remove_dir_all(&scratch);
    result
}

fn measure(o: &Options, scratch: &Path) -> Result<(Value, bool), String> {
    let data_dir = scratch.join("data");
    let home = scratch.join("home");
    let project = home.join("project");
    let (mut daemon, addr) = spawn_daemon(&o.daemon, &data_dir, &home)?;
    let pid = daemon.0.id();
    let token = read_token(&data_dir)?;
    register_project(addr, &token, &project)?;

    // The helper is pointed at the measured daemon (its scratch data folder,
    // port and socket), so it is measured doing its real idle work: one
    // status poll, not "offline".
    let mut tray = match &o.tray {
        Some(path) => {
            let mut command = Command::new(path);
            command
                .arg("--data-dir")
                .arg(&data_dir)
                .args(["--port", &addr.port().to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            #[cfg(unix)]
            command.arg("--socket-path").arg(data_dir.join("d.sock"));
            Some(Guard(command.spawn().map_err(|e| {
                format!("cannot spawn tray {}: {e}", path.display())
            })?))
        }
        None => None,
    };
    let extra_pid = tray.as_mut().map(|t| t.0.id()).or(o.extra_pid);

    std::thread::sleep(o.warmup);

    let started = Instant::now();
    let mut samples: Vec<(u128, Reading)> = Vec::new();
    let mut extra_samples: Vec<(u128, Reading)> = Vec::new();
    loop {
        let t = started.elapsed();
        samples.push((
            t.as_nanos(),
            read_process(pid).map_err(|e| format!("daemon exited or unreadable: {e}"))?,
        ));
        if let Some(tray) = tray.as_mut() {
            if child_exited(tray) {
                return Err("tray exited during warm-up or sampling".to_owned());
            }
            let reading =
                read_process(tray.0.id()).map_err(|e| format!("tray exited or unreadable: {e}"))?;
            extra_samples.push((t.as_nanos(), reading));
        } else if let Some(p) = extra_pid
            && let Ok(reading) = read_process(p)
        {
            extra_samples.push((t.as_nanos(), reading));
        }
        if t >= o.window {
            break;
        }
        std::thread::sleep(
            o.interval
                .min(o.window.saturating_sub(t).max(Duration::from_millis(1))),
        );
    }
    // A daemon that died mid-window must not pass.
    if child_exited(&mut daemon) {
        return Err("daemon exited during the window".to_owned());
    }

    if tray.as_mut().is_some_and(child_exited) {
        return Err("tray exited during the window".to_owned());
    }

    let gated: Vec<u64> = samples.iter().map(|(_, r)| r.gated_bytes).collect();
    let recorded: Vec<u64> = samples.iter().map(|(_, r)| r.recorded_bytes).collect();
    let (first, last) = (samples.first().unwrap(), samples.last().unwrap());
    let wall_ns = u64::try_from(last.0 - first.0).unwrap_or(u64::MAX);
    let cpu_ns = last.1.cpu_ns.saturating_sub(first.1.cpu_ns);
    let mut failures = Vec::new();
    if let Err(e) = gate_memory(&gated) {
        failures.push(e);
    }
    if let Err(e) = gate_cpu(cpu_ns, wall_ns) {
        failures.push(e);
    }
    let (gm, rm) = metric_names();
    let (gs, rs) = (summarize(&gated), summarize(&recorded));
    let extra = match (extra_pid, extra_samples.first(), extra_samples.last()) {
        (Some(p), Some(f), Some(l)) => {
            let eg: Vec<u64> = extra_samples.iter().map(|(_, r)| r.gated_bytes).collect();
            let er: Vec<u64> = extra_samples
                .iter()
                .map(|(_, r)| r.recorded_bytes)
                .collect();
            let ew = u64::try_from(l.0 - f.0).unwrap_or(u64::MAX);
            let ec = l.1.cpu_ns.saturating_sub(f.1.cpu_ns);
            json!({
                "pid": p, "gated": {"peak": summarize(&eg).peak, "mean": summarize(&eg).mean},
                "recorded": {"peak": summarize(&er).peak, "mean": summarize(&er).mean},
                "cpu": {"cpu_ns": ec, "wall_ns": ew, "ratio": cpu_ratio(ec, ew)},
                "gated_result": "not gated",
                "samples": extra_samples.iter().map(|(t, r)| sample_json(t / 1_000_000, r)).collect::<Vec<_>>(),
            })
        }
        _ => Value::Null,
    };
    let report = json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "page_size": page_size(),
        "metrics": {"gated": gm, "recorded": rm},
        "config": {
            "warmup_secs": o.warmup.as_secs(), "window_secs": o.window.as_secs(),
            "interval_ms": o.interval.as_millis() as u64,
            "memory_limit_bytes": MEMORY_LIMIT_BYTES, "cpu_ratio_limit": CPU_RATIO_LIMIT,
        },
        "gated": {"metric": gm, "peak": gs.peak, "mean": gs.mean},
        "recorded": {"metric": rm, "peak": rs.peak, "mean": rs.mean},
        "cpu": {"cpu_ns": cpu_ns, "wall_ns": wall_ns, "ratio": cpu_ratio(cpu_ns, wall_ns)},
        "samples": samples.iter().map(|(t, r)| sample_json(t / 1_000_000, r)).collect::<Vec<_>>(),
        "extra": extra,
        "pass": failures.is_empty(),
        "failures": failures,
    });
    Ok((report, failures.is_empty()))
}

fn child_exited(child: &mut Guard) -> bool {
    !matches!(child.0.try_wait(), Ok(None))
}

fn main() -> ExitCode {
    let options = match parse_args() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("traction-budget: {e}");
            return ExitCode::from(2);
        }
    };
    match run(&options) {
        Ok((report, pass)) => {
            let text = serde_json::to_string_pretty(&report).unwrap_or_default();
            println!("{text}");
            if let Some(path) = &options.report
                && let Err(e) = std::fs::write(path, &text)
            {
                eprintln!("traction-budget: cannot write report: {e}");
                return ExitCode::from(2);
            }
            if pass {
                ExitCode::SUCCESS
            } else {
                eprintln!("traction-budget: BUDGET BREACH");
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            eprintln!("traction-budget: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1024 * 1024;

    #[test]
    fn memory_gate_fails_at_exactly_15_mib() {
        assert!(gate_memory(&[15 * MIB - 1, 1]).is_ok());
        assert!(gate_memory(&[1, 15 * MIB]).is_err());
        assert!(gate_memory(&[]).is_ok());
    }

    #[test]
    fn cpu_gate_fails_at_one_percent() {
        let wall = 60_000_000_000;
        assert!(gate_cpu(599_999_999, wall).is_ok());
        assert!(gate_cpu(600_000_000, wall).is_err());
        assert!(gate_cpu(0, 0).is_ok());
    }

    #[test]
    fn summary_reports_peak_and_mean() {
        let s = summarize(&[10, 30, 20]);
        assert_eq!((s.peak, s.mean), (30, 20));
    }

    #[test]
    fn reads_own_process() {
        let pid = std::process::id();
        let first = read_process(pid).expect("read self");
        assert!(first.gated_bytes > 100 * 1024, "{first:?}");
        assert!(first.gated_bytes < 4 * 1024 * MIB, "{first:?}");
        assert!(first.recorded_bytes > 0, "{first:?}");
        let start = std::time::Instant::now();
        let mut x = 1u64;
        while start.elapsed() < std::time::Duration::from_millis(200) {
            x = std::hint::black_box(x.wrapping_mul(6364136223846793005).wrapping_add(1));
        }
        let second = read_process(pid).expect("read self again");
        assert!(second.cpu_ns >= first.cpu_ns);
        assert!(
            second.cpu_ns > first.cpu_ns,
            "burning 200 ms of CPU must move the clock: {first:?} {second:?}"
        );
        assert!(page_size() >= 4096 && page_size().is_power_of_two());
    }

    #[test]
    fn reading_a_dead_pid_fails() {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--list")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        child.wait().unwrap();
        assert!(read_process(pid).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_gates_phys_footprint_and_records_resident_size() {
        assert_eq!(metric_names(), ("phys_footprint", "resident_size"));
        let raw = |pid: libc::c_int| {
            // SAFETY: zeroed is valid for this C struct; the kernel fills it.
            let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
            let rc = unsafe {
                libc::proc_pid_rusage(
                    pid,
                    libc::RUSAGE_INFO_V4,
                    (&raw mut info).cast::<libc::rusage_info_t>(),
                )
            };
            assert_eq!(rc, 0);
            (info.ri_phys_footprint, info.ri_resident_size)
        };
        let pid = std::process::id();
        let (fp_before, res_before) = raw(pid as libc::c_int);
        let r = read_process(pid).unwrap();
        let (fp_after, res_after) = raw(pid as libc::c_int);
        let slack = MIB;
        assert!(
            r.gated_bytes + slack >= fp_before.min(fp_after)
                && r.gated_bytes <= fp_before.max(fp_after) + slack,
            "gated must be phys_footprint: {r:?} {fp_before} {fp_after}"
        );
        assert!(
            r.recorded_bytes + slack >= res_before.min(res_after)
                && r.recorded_bytes <= res_before.max(res_after) + slack,
            "recorded must be resident_size: {r:?} {res_before} {res_after}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn parses_proc_fixtures() {
        let status = "Name:\tx\nVmRSS:\t    1234 kB\nRssAnon:\t     800 kB\n";
        assert_eq!(parse_status_kb(status, "VmRSS:"), Some(1234 * 1024));
        assert_eq!(parse_status_kb(status, "RssAnon:"), Some(800 * 1024));
        let stat = "42 (a (b) c) S 1 2 3 4 5 6 7 8 9 10 100 50 0 0";
        assert_eq!(parse_stat_ticks(stat), Some(150));
    }
}
