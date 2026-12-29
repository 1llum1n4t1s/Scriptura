use std::{
    io::{self, Read, Write},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use wait_timeout::ChildExt;

pub struct Output {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}
pub fn command(program: &str) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}
/// pipe を EOF まで読む。`limit` があれば末尾のそのバイト数だけを残す（pipe が無ければ空）。
fn read_tail(pipe: Option<impl Read>, limit: Option<usize>) -> io::Result<Vec<u8>> {
    let mut kept = Vec::new();
    let Some(mut pipe) = pipe else {
        return Ok(kept);
    };
    let mut buffer = [0u8; 8192];
    loop {
        let n = match pipe.read(&mut buffer) {
            Ok(0) => return Ok(kept),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        kept.extend_from_slice(&buffer[..n]);
        if let Some(limit) = limit
            && kept.len() > limit
        {
            kept.drain(..kept.len() - limit);
        }
    }
}
/// 直接の子が終わった後の片付け（子孫の終了と pipe の読み切り）と、失敗後の後始末を待つ猶予。
const GRACE: Duration = Duration::from_secs(15);

pub fn capture(
    cmd: Command,
    input: Option<Vec<u8>>,
    timeout: Duration,
    managed: bool,
) -> io::Result<Output> {
    capture_with_grace(cmd, input, timeout, managed, GRACE)
}

fn capture_with_grace(
    mut cmd: Command,
    input: Option<Vec<u8>>,
    timeout: Duration,
    managed: bool,
    grace: Duration,
) -> io::Result<Output> {
    cmd.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(if managed {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(if managed { 0x08000004 } else { 0x08000000 });
    }
    #[cfg(windows)]
    let mut job = if managed { Some(Job::new()?) } else { None };
    let deadline = Instant::now() + timeout;
    let mut child = cmd.spawn()?;
    if managed {
        crate::activity::worker_spawned(child.id());
    }
    #[cfg(windows)]
    if let Some(job) = &job
        && let Err(e) = job.attach(&child)
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    let out = child.stdout.take();
    let diagnostic = child.stderr.take();
    let (tx, rx) = mpsc::channel();
    let out_tx = tx.clone();
    let limit = managed.then_some(8192);
    let reader = thread::spawn(move || {
        let _ = out_tx.send((0, read_tail(out, limit)));
    });
    let err_tx = tx.clone();
    let diagnostic = thread::spawn(move || {
        let _ = err_tx.send((1, read_tail(diagnostic, limit)));
    });
    let writer_tx = tx.clone();
    let writer = input.map(|v| {
        let mut stdin = child.stdin.take().unwrap();
        thread::spawn(move || {
            let result = stdin.write_all(&v);
            drop(stdin);
            let result = match result {
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(vec![]),
                r => r.map(|_| vec![]),
            };
            let _ = writer_tx.send((2, result));
        })
    });
    drop(tx);
    let count = 2 + usize::from(writer.is_some());
    let mut completed = 0;
    let mut out_done = false;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let work = (|| -> io::Result<std::process::ExitStatus> {
        let status = child
            .wait_timeout(deadline.saturating_duration_since(Instant::now()))?
            .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "process timeout"))?;
        let settle = deadline.max(Instant::now() + grace);
        #[cfg(windows)]
        if managed {
            if let Some(job) = &job {
                job.terminate();
                if !job.wait_empty(settle) {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "process termination timeout",
                    ));
                }
            }
            drop(job.take());
        }
        while completed < count {
            let mut wait = settle.saturating_duration_since(Instant::now());
            let only_stdout = managed && !out_done && completed + 1 == count;
            if only_stdout {
                wait = wait.min(Duration::from_secs(2));
            }
            let (kind, result) = match rx.recv_timeout(wait) {
                Ok(v) => v,
                Err(_) if only_stdout => break,
                Err(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "process pipe timeout",
                    ));
                }
            };
            completed += 1;
            out_done |= kind == 0;
            let bytes = result?;
            match kind {
                0 => stdout = bytes,
                1 => stderr = bytes,
                _ => {}
            }
        }
        Ok(status)
    })();
    let status = match work {
        Ok(status) => status,
        Err(error) => {
            if !managed {
                if child.try_wait().ok().flatten().is_none() {
                    let _ = child.kill();
                    let _ = child.wait_timeout(Duration::from_secs(1));
                }
                return Err(io::Error::other("process result unconfirmed"));
            }
            #[cfg(windows)]
            if let Some(job) = &job {
                job.terminate();
            }
            let _ = child.kill();
            let teardown = Instant::now() + grace;
            let reaped = child.wait_timeout(grace).ok().flatten().is_some();
            while completed < count {
                match rx.recv_timeout(teardown.saturating_duration_since(Instant::now())) {
                    Ok(_) => completed += 1,
                    Err(_) => break,
                }
            }
            #[cfg(windows)]
            let empty = job.as_ref().is_none_or(|j| j.wait_empty(teardown));
            #[cfg(not(windows))]
            let empty = true;
            if !reaped || completed < count || !empty {
                return Err(io::Error::other("process termination unconfirmed"));
            }
            let _ = reader.join();
            let _ = diagnostic.join();
            if let Some(writer) = writer {
                let _ = writer.join();
            }
            return Err(error);
        }
    };
    if out_done {
        let _ = reader.join();
    }
    let _ = diagnostic.join();
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    Ok(Output {
        code: status.code(),
        stdout,
        stderr,
    })
}

#[cfg(windows)]
pub struct Job(windows_sys::Win32::Foundation::HANDLE);
#[cfg(windows)]
impl Job {
    pub fn new() -> io::Result<Self> {
        unsafe {
            use windows_sys::Win32::System::JobObjects::*;
            let job = Self(CreateJobObjectW(std::ptr::null(), std::ptr::null()));
            if job.0.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mut limit: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limit.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                &limit as *const _ as *const _,
                std::mem::size_of_val(&limit) as u32,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }
    }
    pub fn attach(&self, child: &std::process::Child) -> io::Result<()> {
        unsafe {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
            #[link(name = "ntdll")]
            unsafe extern "system" {
                fn NtResumeProcess(process: windows_sys::Win32::Foundation::HANDLE) -> i32;
            }
            if AssignProcessToJobObject(self.0, child.as_raw_handle()) == 0 {
                return Err(io::Error::last_os_error());
            }
            if NtResumeProcess(child.as_raw_handle()) != 0 {
                return Err(io::Error::other("worker resume failed"));
            }
            Ok(())
        }
    }
    pub fn terminate(&self) {
        unsafe {
            windows_sys::Win32::System::JobObjects::TerminateJobObject(self.0, 1);
        }
    }
    pub fn wait_empty(&self, deadline: Instant) -> bool {
        unsafe {
            use windows_sys::Win32::System::JobObjects::*;
            loop {
                let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
                if QueryInformationJobObject(
                    self.0,
                    JobObjectBasicAccountingInformation,
                    &mut info as *mut _ as *mut _,
                    std::mem::size_of_val(&info) as u32,
                    std::ptr::null_mut(),
                ) == 0
                {
                    return false;
                }
                if info.ActiveProcesses == 0 {
                    return true;
                }
                if Instant::now() >= deadline {
                    return false;
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
    }
}
#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `seconds` 秒ほど pipe を握る子孫を残して、すぐ正常終了する子。
    fn leaving_a_descendant(seconds: u32) -> Command {
        #[cfg(windows)]
        {
            let mut cmd = command("cmd");
            cmd.args(["/c", "start", "/b", "ping", "-n"])
                .arg((seconds + 1).to_string())
                .arg("127.0.0.1");
            cmd
        }
        #[cfg(not(windows))]
        {
            let mut cmd = command("sh");
            cmd.arg("-c").arg(format!("sleep {seconds} & exit 0"));
            cmd
        }
    }

    #[test]
    fn a_child_that_finished_in_time_gets_a_grace_for_its_pipes() {
        let output = capture_with_grace(
            leaving_a_descendant(5),
            None,
            Duration::from_secs(3),
            false,
            Duration::from_secs(20),
        )
        .unwrap();
        assert_eq!(output.code, Some(0));
    }

    #[test]
    fn a_descendant_outliving_the_grace_leaves_the_result_unconfirmed() {
        let started = Instant::now();
        let error = capture_with_grace(
            leaving_a_descendant(8),
            None,
            Duration::from_secs(3),
            false,
            Duration::from_secs(1),
        )
        .err()
        .expect("timeout expected");
        assert_eq!(error.to_string(), "process result unconfirmed");
        assert!(started.elapsed() < Duration::from_secs(6));
    }

    /// managed の worker が残した子孫は、期限や猶予を待たずに job ごと止める。
    #[cfg(windows)]
    #[test]
    fn a_managed_worker_does_not_wait_for_what_it_left_behind() {
        let started = Instant::now();
        let output = capture(
            leaving_a_descendant(30),
            None,
            Duration::from_secs(20),
            true,
        )
        .unwrap();
        assert_eq!(output.code, Some(0));
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[cfg(unix)]
    #[test]
    fn a_managed_worker_finished_in_time_gets_the_same_grace() {
        let output = capture_with_grace(
            leaving_a_descendant(5),
            None,
            Duration::from_secs(3),
            true,
            Duration::from_secs(20),
        )
        .unwrap();
        assert_eq!(output.code, Some(0));
    }

    #[cfg(unix)]
    #[test]
    fn a_managed_descendant_outliving_the_grace_is_unconfirmed() {
        let error = capture_with_grace(
            leaving_a_descendant(8),
            None,
            Duration::from_secs(3),
            true,
            Duration::from_secs(1),
        )
        .err()
        .expect("timeout expected");
        assert_eq!(error.to_string(), "process termination unconfirmed");
    }

    #[cfg(unix)]
    #[test]
    fn a_descendant_holding_only_stdout_does_not_fail_a_finished_worker() {
        let mut cmd = command("sh");
        cmd.arg("-c").arg("sleep 8 2>/dev/null & exit 0");
        let started = Instant::now();
        let output = capture(cmd, None, Duration::from_secs(30), true).unwrap();
        assert_eq!(output.code, Some(0));
        assert!(started.elapsed() < Duration::from_secs(6));
    }

    #[cfg(unix)]
    #[test]
    fn unmanaged_timeout_reaps_the_killed_child() {
        let dir = std::env::temp_dir().join(format!("scriptura-process-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("pid");
        let script = format!("echo $$ > '{}'; exec sleep 30", pid_file.display());
        let mut cmd = command("sh");
        cmd.arg("-c").arg(script);
        let error = capture(cmd, None, Duration::from_millis(1500), false)
            .err()
            .expect("timeout expected");
        assert_eq!(error.to_string(), "process result unconfirmed");
        let pid = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .to_owned();
        let ps = Command::new("ps")
            .args(["-o", "stat=", "-p", &pid])
            .output()
            .unwrap();
        assert!(
            String::from_utf8_lossy(&ps.stdout).trim().is_empty(),
            "the killed child was not reaped"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
