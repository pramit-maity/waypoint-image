//! One request per OS process. Only the host touches paths. The worker sees
//! bytes, decoder options, and bounded framing over stdin and stdout.
use crate::{
    ColorStatus, DecodedImage, Error, Format, Frame, Limits, Options, Result, RgbaImage, invalid,
};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Response {
    format: Format,
    width: u32,
    height: u32,
    plays: Option<u32>,
    orientation: u8,
    orientation_applied: bool,
    color: ColorStatus,
    timing: Vec<[u32; 2]>,
    isolation: Isolation,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Isolation {
    InProcess,
    LinuxSeccomp,
    WindowsJobLowIntegrity,
    Process,
}
fn put<T: Serialize>(w: &mut impl Write, v: &T) -> Result<()> {
    let bytes = serde_json::to_vec(v).map_err(invalid)?;
    if bytes.len() > 32768 {
        return Err(invalid("worker metadata too long"));
    }
    w.write_all(&(bytes.len() as u32).to_le_bytes())?;
    w.write_all(&bytes)?;
    Ok(())
}
fn get<T: serde::de::DeserializeOwned>(r: &mut impl Read) -> Result<T> {
    let mut b = [0; 4];
    r.read_exact(&mut b)?;
    let n = u32::from_le_bytes(b) as usize;
    if n > 32768 {
        return Err(invalid("worker metadata too long"));
    }
    let mut v = vec![0; n];
    r.read_exact(&mut v)?;
    serde_json::from_slice(&v).map_err(invalid)
}
fn check_options(o: Options) -> Result<()> {
    let signed = o.limits;
    let cap = Limits::default();
    if signed.max_input > cap.max_input
        || signed.max_output > cap.max_output
        || signed.max_frames > cap.max_frames
        || signed.max_side > cap.max_side
        || signed.max_pixels > cap.max_pixels
    {
        return Err(Error::Limit("worker options may only lower the defaults"));
    }
    Ok(())
}
#[doc(hidden)]
pub fn worker_main(preview: bool) -> Result<()> {
    let isolation = platform::restrict(15)?;
    let mut r = io::stdin().lock();
    let mut w = io::stdout().lock();
    let opts: Options = get(&mut r)?;
    check_options(opts)?;
    let result = if preview {
        let mut data = Vec::new();
        r.take(opts.limits.max_input + 1).read_to_end(&mut data)?;
        if data.len() as u64 > opts.limits.max_input {
            return Err(Error::Limit("stream bytes"));
        }
        crate::stream::preview(&data, opts)
    } else {
        crate::decode_reader(r, opts)
    };
    let d = match result {
        Ok(d) => d,
        Err(e) => {
            let msg = e.to_string().chars().take(256).collect::<String>();
            put(&mut w, &std::result::Result::<Response, String>::Err(msg))?;
            w.flush()?;
            return Ok(());
        }
    };
    let header = Response {
        format: d.format,
        width: d.width,
        height: d.height,
        plays: d.plays,
        orientation: d.orientation,
        orientation_applied: d.orientation_applied,
        color: d.color_management,
        timing: d
            .frames
            .iter()
            .map(|f| [f.delay_ms_num, f.delay_ms_den])
            .collect(),
        isolation,
    };
    put(&mut w, &std::result::Result::<Response, String>::Ok(header))?;
    for f in &d.frames {
        w.write_all(f.rgba())?
    }
    w.flush()?;
    Ok(())
}
fn receive(mut r: impl Read, o: Options) -> Result<DecodedImage> {
    let head: std::result::Result<Response, String> = get(&mut r)?;
    let h = head.map_err(|s| {
        invalid(
            s.chars()
                .filter(|ch| !ch.is_control())
                .take(256)
                .collect::<String>(),
        )
    })?;
    let n = h.timing.len();
    o.limits.check(h.width, h.height, n)?;
    if n == 0
        || (o.first_only && n != 1)
        || !(1..=8).contains(&h.orientation)
        || h.isolation == Isolation::InProcess
    {
        return Err(invalid("invalid worker header"));
    }
    let mut frames = Vec::with_capacity(n);
    for [num, den] in h.timing {
        if den == 0 {
            return Err(invalid("invalid frame time base"));
        }
        let mut pixels = RgbaImage::new(h.width, h.height);
        r.read_exact(pixels.as_mut())?;
        frames.push(Frame {
            pixels,
            delay_ms_num: num,
            delay_ms_den: den,
        })
    }
    if r.read(&mut [0; 1])? != 0 {
        return Err(invalid("trailing worker data"));
    }
    Ok(DecodedImage {
        width: h.width,
        height: h.height,
        format: h.format,
        frames,
        plays: h.plays,
        first_only: o.first_only,
        orientation: h.orientation,
        orientation_applied: h.orientation_applied,
        color_management: h.color,
        isolation: h.isolation,
    })
}
/// Decode in a separate, disposable instance of the trusted imgdecode executable.
/// Resolve the executable path in the host app, never from the image or URL.
pub fn decode_isolated(
    exe: &Path,
    bytes: &[u8],
    o: Options,
    timeout: Duration,
) -> Result<DecodedImage> {
    run(exe, bytes, o, timeout, false)
}
pub(super) fn run(
    exe: &Path,
    bytes: &[u8],
    o: Options,
    timeout: Duration,
    preview: bool,
) -> Result<DecodedImage> {
    check_options(o)?;
    if bytes.len() as u64 > o.limits.max_input {
        return Err(Error::Limit("encoded input bytes"));
    }
    if timeout.is_zero() {
        return Err(Error::Limit("worker timeout"));
    }
    let started = Instant::now();
    let mut cmd = Command::new(exe.canonicalize()?);
    cmd.arg(if preview {
        "--internal-preview-v4"
    } else {
        "--internal-worker-v4"
    })
    .env_clear()
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
        if let Some(root) = std::env::var_os("SystemRoot") {
            cmd.env("SystemRoot", root);
        }
    }
    let mut child = cmd.spawn()?;
    // The child blocks on stdin until the operating system limits are in place.
    let _control = match platform::attach(&child) {
        Ok(job) => job,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    };
    let mut tx = child.stdin.take().unwrap();
    let rx = child.stdout.take().unwrap();
    thread::scope(|scope| {
        let writer = scope.spawn(move || -> Result<()> {
            put(&mut tx, &o)?;
            tx.write_all(bytes)?;
            Ok(())
        });
        let reader = scope.spawn(move || receive(rx, o));
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(e.into());
                }
                _ if started.elapsed() >= timeout => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Error::Limit("worker timeout"));
                }
                _ => thread::sleep(Duration::from_millis(2)),
            }
        };
        let write = writer
            .join()
            .map_err(|_| invalid("worker input thread failed"))?;
        let result = reader
            .join()
            .map_err(|_| invalid("worker output thread failed"))?;
        if !status.success() {
            return Err(invalid(format!("decoder process exited with {status}")));
        }
        write?;
        result
    })
}
#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use seccompiler::{BpfProgram, SeccompAction, SeccompFilter};
    pub(super) struct Control;
    pub(super) fn attach(_: &std::process::Child) -> Result<Control> {
        Ok(Control)
    }
    pub(super) fn restrict(_cpu_seconds: u64) -> Result<Isolation> {
        use libc::*;
        for (resource, limit) in [
            (RLIMIT_AS, 1024u64 << 20),
            (RLIMIT_CPU, _cpu_seconds),
            (RLIMIT_CORE, 0),
            (RLIMIT_FSIZE, 0),
        ] {
            let bounds = rlimit {
                rlim_cur: limit,
                rlim_max: limit,
            };
            // SAFETY: the limits live through setrlimit and affect this child only.
            if unsafe { setrlimit(resource, &bounds) } != 0 {
                return Err(io::Error::last_os_error().into());
            }
        }
        // No pathname opens, socket creation, process creation, exec, or ptrace.
        let allow = [
            SYS_read,
            SYS_write,
            SYS_readv,
            SYS_writev,
            SYS_close,
            SYS_brk,
            SYS_mmap,
            SYS_mprotect,
            SYS_munmap,
            SYS_mremap,
            SYS_madvise,
            SYS_futex,
            SYS_sched_yield,
            SYS_sched_getaffinity,
            SYS_getrandom,
            SYS_getpid,
            SYS_gettid,
            SYS_clock_gettime,
            SYS_sigaltstack,
            SYS_rt_sigreturn,
            SYS_rt_sigaction,
            SYS_rt_sigprocmask,
            SYS_exit_group,
            SYS_exit,
            SYS_fstat,
            SYS_lseek,
            SYS_fcntl,
            SYS_restart_syscall,
        ];
        let arch = std::env::consts::ARCH.try_into().map_err(invalid)?;
        let bpf: BpfProgram = SeccompFilter::new(
            allow.into_iter().map(|k| (k, Vec::new())).collect(),
            SeccompAction::Errno(EPERM as u32),
            SeccompAction::Allow,
            arch,
        )
        .map_err(invalid)?
        .try_into()
        .map_err(invalid)?;
        seccompiler::apply_filter(&bpf).map_err(invalid)?;
        Ok(Isolation::LinuxSeccomp)
    }
}
#[cfg(windows)]
mod platform {
    use super::*;
    use std::{
        mem::size_of,
        os::windows::io::AsRawHandle,
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE},
        Security::*,
        System::{
            JobObjects::*,
            SystemServices::SE_GROUP_INTEGRITY,
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    };
    pub(super) struct Owned(HANDLE);
    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: the wrapper owns a unique non-null Win32 handle.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
    fn ok(b: i32) -> Result<()> {
        if b == 0 {
            Err(io::Error::last_os_error().into())
        } else {
            Ok(())
        }
    }
    pub(super) fn attach(child: &std::process::Child) -> Result<Owned> {
        // SAFETY: the handle is checked before use. The job data and process
        // handle remain valid until the API calls complete.
        unsafe {
            let job = CreateJobObjectW(null(), null());
            if job.is_null() {
                return Err(io::Error::last_os_error().into());
            }
            let job = Owned(job);
            let mut cfg = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            cfg.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_ACTIVE_PROCESS
                | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
            cfg.BasicLimitInformation.ActiveProcessLimit = 1;
            cfg.ProcessMemoryLimit = 1024usize << 20;
            ok(SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const cfg).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ))?;
            ok(AssignProcessToJobObject(job.0, child.as_raw_handle()))?;
            Ok(job)
        }
    }
    pub(super) fn restrict(_cpu_seconds: u64) -> Result<Isolation> {
        // SAFETY: the SID buffer is u32-aligned, owned here and large enough
        // for any Windows SID. The process token is closed by Owned on exit.
        unsafe {
            let mut t = null_mut();
            ok(OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ADJUST_DEFAULT | TOKEN_QUERY,
                &mut t,
            ))?;
            let t = Owned(t);
            let mut storage = [0u32; SECURITY_MAX_SID_SIZE as usize / 4];
            let mut n = SECURITY_MAX_SID_SIZE;
            let sid = storage.as_mut_ptr().cast();
            ok(CreateWellKnownSid(WinLowLabelSid, null_mut(), sid, &mut n))?;
            let label = TOKEN_MANDATORY_LABEL {
                Label: SID_AND_ATTRIBUTES {
                    Sid: sid,
                    Attributes: SE_GROUP_INTEGRITY as u32,
                },
            };
            ok(SetTokenInformation(
                t.0,
                TokenIntegrityLevel,
                (&raw const label).cast(),
                size_of::<TOKEN_MANDATORY_LABEL>() as u32 + n,
            ))?;
        }
        Ok(Isolation::WindowsJobLowIntegrity)
    }
}
#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    use super::*;
    pub(super) struct Control;
    pub(super) fn attach(_: &std::process::Child) -> Result<Control> {
        Ok(Control)
    }
    pub(super) fn restrict(_cpu_seconds: u64) -> Result<Isolation> {
        Ok(Isolation::Process)
    }
}

/// Media uses the same process policy, with a longer CPU budget for sequential frames.
/// Call in the worker before receiving any untrusted input.
pub fn restrict_media() -> Result<Isolation> {
    platform::restrict(120)
}

/// Keep the process guard alive until the child has exited.
pub fn attach_media(child: &std::process::Child) -> Result<impl Sized + use<>> {
    platform::attach(child)
}
