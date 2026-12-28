use super::stt::Transcript;
use super::*;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

const DEVICE: &str = "voice_device";
const ENGINE: &str = "voice_engine";
const CHUNK: usize = 4096;

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn launch(mut cmd: Command) -> Result<Process> {
    let parent = std::process::id() as libc::pid_t;
    // Only async-signal-safe syscalls between fork and exec. Stop audio on parent death.
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 || libc::getppid() != parent
            {
                return Err(io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
    let process = Process(cmd.stderr(Stdio::null()).spawn().map_err(|_| ENGINE)?);
    for fd in [
        process.0.stdout.as_ref().map(AsRawFd::as_raw_fd),
        process.0.stdin.as_ref().map(AsRawFd::as_raw_fd),
    ]
    .into_iter()
    .flatten()
    {
        if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
            return Err(IO);
        }
    }
    Ok(process)
}

pub(super) fn trusted(path: &Path) -> Result<std::fs::Metadata> {
    let meta = path.symlink_metadata().map_err(|_| DENIED)?;
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o022 != 0 {
        return Err(DENIED);
    }
    Ok(meta)
}

pub(super) fn executable(root: &Path, name: &str) -> Result<std::path::PathBuf> {
    let bin = root.join("bin");
    if !trusted(&bin)?.is_dir() {
        return Err(DENIED);
    }
    let path = bin.join(name);
    let meta = trusted(&path)?;
    if !meta.is_file() || meta.mode() & 0o100 == 0 {
        return Err(DENIED);
    }
    Ok(path)
}

fn engine(turn: &Turn<'_>, name: &str) -> Result<Process> {
    let mut cmd = Command::new(executable(turn.root, name)?);
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LANG", "C.UTF-8")
        .arg(turn.root.join("models"))
        .arg(turn.settings.threads.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    if name == "jarvis-speak" {
        cmd.arg(&turn.settings.style);
        if let Some(steps) = turn.settings.steps {
            cmd.arg(steps.to_string());
        }
    } else if let Some(vad) = turn.settings.vad {
        cmd.args(vad.map(|value| value.to_string()));
    }
    launch(cmd)
}

fn pipewire(record: bool) -> Result<Process> {
    const PW_CAT: &str = "/usr/bin/pw-cat";
    // Legacy pw-cat treats '-' as raw PCM. Newer builds require --raw instead.
    let help = Command::new(PW_CAT)
        .arg("--help")
        .env("LC_ALL", "C")
        .output()
        .map_err(|_| DEVICE)?;
    if !help.status.success() {
        return Err(DEVICE);
    }
    let mut cmd = Command::new(PW_CAT);
    if String::from_utf8_lossy(&help.stdout).contains("--raw") {
        cmd.arg("--raw");
    }
    if record {
        cmd.args(["--record", "--rate=16000"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
    } else {
        cmd.args(["--playback", "--rate=44100"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null());
    }
    cmd.args(["--channels=1", "--format=s16", "-"]);
    launch(cmd).map_err(|_| DEVICE)
}

fn pipe(read: bool) -> Result<File> {
    let path = if read {
        "/proc/self/fd/0"
    } else {
        "/proc/self/fd/1"
    };
    let file = OpenOptions::new()
        .read(read)
        .write(!read)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| IO)?;
    if file.metadata().map_err(|_| IO)?.mode() & libc::S_IFMT != libc::S_IFIFO {
        return Err(DENIED);
    }
    Ok(file)
}

fn tick(turn: &Turn<'_>) -> Result<()> {
    turn.check()?;
    std::thread::sleep(Duration::from_millis(5));
    Ok(())
}

fn wait(turn: &Turn<'_>, child: &mut Process, deadline: Instant) -> Result<()> {
    loop {
        turn.check()?;
        if let Some(status) = child.0.try_wait().map_err(|_| IO)? {
            return status.success().then_some(()).ok_or(ENGINE);
        }
        if Instant::now() >= deadline {
            return Err("voice_timeout");
        }
        tick(turn)?;
    }
}

fn indicator(turn: &Turn<'_>, message: &str, id: Option<u32>) -> Result<u32> {
    let mut cmd = Command::new("/usr/bin/notify-send");
    if let Some(id) = id {
        cmd.args(["-r", &id.to_string(), "-t", "1500"]);
    } else {
        cmd.args(["-u", "critical", "-t", "0"]);
    }
    cmd.args(["-p", "JARVIS", message])
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    let mut proc = launch(cmd)?;
    let end = Instant::now() + Duration::from_secs(2);
    if id.is_none() {
        wait(turn, &mut proc, end)?;
    } else {
        while proc.0.try_wait().map_err(|_| IO)?.is_none() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let mut response = String::new();
    proc.0
        .stdout
        .take()
        .ok_or(IO)?
        .take(32)
        .read_to_string(&mut response)
        .map_err(|_| IO)?;
    response
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or(DENIED)
}

fn progress(turn: &Turn<'_>, op: impl FnOnce() -> io::Result<usize>) -> Result<Option<usize>> {
    turn.check()?;
    match op() {
        Ok(size) => Ok(Some(size)),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            tick(turn)?;
            Ok(None)
        }
        Err(_) => Err(IO),
    }
}

fn capture(turn: &Turn<'_>, listener: &mut Process, source: &mut dyn Read) -> Result<()> {
    let end = Instant::now() + Duration::from_secs(30);
    let mut buffer = [0; CHUNK];
    let mut sent = 0;
    let mut input = listener.0.stdin.take().ok_or(IO)?;
    while !turn.released.load(Ordering::Acquire) && sent < 960_000 && Instant::now() < end {
        // Stop feeding audio when the VAD endpoint closes its input or starts replying.
        let mut fds = [
            libc::pollfd {
                fd: listener.0.stdout.as_ref().ok_or(IO)?.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: input.as_raw_fd(),
                events: 0,
                revents: 0,
            },
        ];
        if unsafe { libc::poll(fds.as_mut_ptr(), 2, 0) } > 0 {
            break;
        }
        let limit = CHUNK.min(960_000 - sent);
        let Some(n) = progress(turn, || source.read(&mut buffer[..limit]))? else {
            continue;
        };
        if n == 0 {
            if turn.live {
                return Err(DEVICE);
            }
            break;
        }
        let mut bytes = &buffer[..n];
        while !bytes.is_empty() {
            turn.check()?;
            if turn.released.load(Ordering::Acquire) || Instant::now() >= end {
                return Ok(());
            }
            match input.write(bytes) {
                Ok(0) => return Err(ENGINE),
                Ok(n) => {
                    bytes = &bytes[n..];
                    sent += n;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => tick(turn)?,
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe => return Ok(()),
                Err(_) => return Err(IO),
            }
        }
    }
    Ok(())
}

pub(super) fn listen(turn: &Turn<'_>) -> Result<Transcript> {
    let mut listener = engine(turn, &turn.settings.stt.0)?;
    if turn.live {
        let id = indicator(
            turn,
            "Микрофон включён · отпустите клавишу для завершения",
            None,
        )?;
        let result = (|| {
            turn.check()?;
            if turn.released.load(Ordering::Acquire) {
                return Err("voice_no_speech");
            }
            let mut mic = pipewire(true)?;
            capture(turn, &mut listener, mic.0.stdout.as_mut().ok_or(DEVICE)?)
        })();
        let _ = indicator(turn, "Микрофон выключен", Some(id));
        result?;
    } else {
        capture(turn, &mut listener, &mut pipe(true)?)?;
    }
    turn.state("recognizing")?;
    transcript(turn, listener)
}

pub(super) fn transcribe(turn: &Turn<'_>, mut pcm: &[u8]) -> Result<Transcript> {
    let mut listener = engine(turn, &turn.settings.stt.0)?;
    capture(turn, &mut listener, &mut pcm)?;
    transcript(turn, listener)
}

fn transcript(turn: &Turn<'_>, mut listener: Process) -> Result<Transcript> {
    let mut bytes = Vec::new();
    let mut buffer = [0; CHUNK];
    let mut output = listener.0.stdout.take().ok_or(IO)?;
    loop {
        match progress(turn, || output.read(&mut buffer))? {
            Some(0) => break,
            Some(n) if bytes.len() + n <= 16_384 => bytes.extend_from_slice(&buffer[..n]),
            Some(_) => return Err(ENGINE),
            None => (),
        }
    }
    wait(turn, &mut listener, Instant::now() + Duration::from_secs(2))?;
    let reply: Transcript = serde_json::from_slice(&bytes).map_err(|_| ENGINE)?;
    if reply.samples > 480_000 || (!reply.text.is_empty() && reply.samples == 0) {
        return Err(ENGINE);
    }
    Ok(reply)
}

pub(super) struct Playback {
    pub first_ms: u64,
    pub samples: u64,
}

fn read(turn: &Turn<'_>, input: &mut impl Read, mut bytes: &mut [u8]) -> Result<()> {
    while !bytes.is_empty() {
        match progress(turn, || input.read(bytes))? {
            Some(0) => return Err(ENGINE),
            Some(n) => bytes = &mut bytes[n..],
            None => (),
        }
    }
    Ok(())
}

fn write(turn: &Turn<'_>, out: &mut dyn Write, mut bytes: &[u8]) -> Result<()> {
    while !bytes.is_empty() {
        while turn.paused.load(Ordering::Acquire) {
            tick(turn)?;
        }
        match progress(turn, || out.write(bytes))? {
            Some(0) => return Err(DEVICE),
            Some(n) => bytes = &bytes[n..],
            None => (),
        }
    }
    Ok(())
}

fn frame(turn: &Turn<'_>, speaker: &mut Process, text: &str) -> Result<Vec<u8>> {
    let lang = phrases::language(text);
    let mut line = json!({"lang":lang,"text":text}).to_string();
    line.push('\n');
    let input = speaker.0.stdin.as_mut().ok_or(IO)?;
    let output = speaker.0.stdout.as_mut().ok_or(IO)?;
    write(turn, input, line.as_bytes())?;
    let mut size = [0; 4];
    read(turn, output, &mut size)?;
    let len = u32::from_le_bytes(size);
    if len == 0 || len % 2 != 0 || len > 30 * 44100 * 2 {
        return Err(ENGINE);
    }
    let mut buffer = vec![0; len as usize];
    read(turn, output, &mut buffer)?;
    Ok(buffer)
}

pub(super) fn synthesize(turn: &Turn<'_>, text: &str) -> Result<Vec<u8>> {
    let mut speaker = engine(turn, "jarvis-speak")?;
    let pcm = frame(turn, &mut speaker, text)?;
    drop(speaker.0.stdin.take());
    wait(turn, &mut speaker, Instant::now() + Duration::from_secs(5))?;
    let mut output = speaker.0.stdout.take().ok_or(IO)?;
    if !matches!(output.read(&mut [0]), Ok(0)) {
        return Err(ENGINE);
    }
    Ok(pcm)
}

pub(super) fn play(turn: &Turn<'_>, receive: mpsc::Receiver<String>) -> Result<Playback> {
    let first = receive.recv().map_err(|_| {
        if turn.cancelled.load(Ordering::Acquire) {
            CANCEL
        } else {
            "voice_empty_reply"
        }
    })?;
    turn.check()?;
    let mut speaker = engine(turn, "jarvis-speak")?;
    let mut device = if turn.live {
        Some(pipewire(false)?)
    } else {
        None
    };
    let mut sink: Box<dyn Write> = match device.as_mut() {
        Some(proc) => Box::new(proc.0.stdin.take().ok_or(DEVICE)?),
        None => Box::new(pipe(false)?),
    };
    let mut stats = Playback {
        first_ms: 0,
        samples: 0,
    };
    for text in std::iter::once(first).chain(receive) {
        let buffer = frame(turn, &mut speaker, &text)?;
        for chunk in buffer.chunks(2048) {
            write(turn, sink.as_mut(), chunk)?;
            if stats.samples == 0 {
                stats.first_ms = turn.start.elapsed().as_millis() as u64;
                turn.state("speaking")?;
            }
            stats.samples += chunk.len() as u64 / 2;
        }
    }
    drop(speaker.0.stdin.take());
    drop(sink);
    wait(turn, &mut speaker, Instant::now() + Duration::from_secs(5))?;
    if let Some(mut player) = device {
        wait(turn, &mut player, Instant::now() + Duration::from_secs(6))?;
    }
    Ok(stats)
}
