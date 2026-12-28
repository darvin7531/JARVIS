use super::{json, transfer, Result, Scene, INVALID, OFFLINE, STALE, TTL};
use serde::Deserialize;
use std::env;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const LAYER: &str = "screen_overlay";
const CAPTURE: &str = "screen_capture";
const PROGRAM: &str = include_str!("../../native/screen/layer.py");

pub(super) struct Desktop {
    root: PathBuf,
    lease: File,
    display: String,
    runtime: PathBuf,
}

pub(super) struct Layer(Child);

impl Drop for Layer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Desktop {
    pub fn open() -> Result<Self> {
        let runtime = PathBuf::from(env::var_os("XDG_RUNTIME_DIR").ok_or(OFFLINE)?);
        let meta = runtime.symlink_metadata().map_err(|_| OFFLINE)?;
        let instance = env::var("HYPRLAND_INSTANCE_SIGNATURE").map_err(|_| OFFLINE)?;
        let display = env::var("WAYLAND_DISPLAY").map_err(|_| OFFLINE)?;
        if !runtime.is_absolute()
            || !meta.is_dir()
            || meta.mode() & 0o077 != 0
            || meta.uid() != unsafe { libc::geteuid() }
            || instance.is_empty()
            || !instance
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || display.is_empty()
            || display.contains('/')
        {
            return Err(OFFLINE);
        }
        let root = runtime.join("hypr").join(instance);
        let lease = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&root)
            .map_err(|_| OFFLINE)?;
        lease.try_lock().map_err(|_| "screen_busy")?;
        let mut info = String::new();
        File::options()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(root.join("hyprland.lock"))
            .and_then(|f| f.take(512).read_to_string(&mut info))
            .map_err(|_| OFFLINE)?;
        if info.lines().nth(1) != Some(display.as_str()) {
            return Err(OFFLINE);
        }
        Ok(Self {
            root,
            lease,
            display,
            runtime,
        })
    }

    pub fn scene(&self) -> Result<Scene> {
        // One synchronous hyprctl JSON batch, no commands derived from the reply.
        let mut ipc = UnixStream::connect(self.root.join(".socket.sock")).map_err(|_| OFFLINE)?;
        if !crate::daemon::peer_is_owner(&ipc) {
            return Err(OFFLINE);
        }
        let limit = Some(Duration::from_millis(400));
        ipc.set_read_timeout(limit).map_err(|_| OFFLINE)?;
        ipc.write_all(b"[[BATCH]]j/locked;j/activewindow;j/monitors;j/cursorpos")
            .map_err(|_| OFFLINE)?;
        let mut bytes = Vec::new();
        ipc.take(262145)
            .read_to_end(&mut bytes)
            .map_err(|_| OFFLINE)?;
        if bytes.len() > 262144 {
            return Err(INVALID);
        }
        #[derive(Deserialize)]
        struct Session {
            locked: bool,
        }
        let mut data = serde_json::Deserializer::from_slice(&bytes);
        let session = Session::deserialize(&mut data).map_err(|_| OFFLINE)?;
        if session.locked {
            return Err("screen_denied");
        }
        let window = Deserialize::deserialize(&mut data).map_err(|_| INVALID)?;
        let outputs = Deserialize::deserialize(&mut data).map_err(|_| INVALID)?;
        let cursor = Deserialize::deserialize(&mut data).map_err(|_| INVALID)?;
        data.end().map_err(|_| INVALID)?;
        Scene::new(window, outputs, cursor)
    }

    fn command(&self, path: &str) -> Command {
        let mut cmd = Command::new(path);
        cmd.env_clear()
            .env("WAYLAND_DISPLAY", &self.display)
            .env("XDG_RUNTIME_DIR", &self.runtime)
            .env("LANG", "C.UTF-8")
            .current_dir("/")
            .stderr(Stdio::null())
            .stdout(Stdio::piped());
        let parent = std::process::id() as libc::pid_t;
        let lease = self.lease.as_raw_fd();
        // Keep the lock through child exit, even if the owner process is killed mid-frame.
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0
                    || libc::getppid() != parent
                    || libc::fcntl(lease, libc::F_SETFD, 0) < 0
                {
                    return Err(io::Error::from_raw_os_error(libc::ESRCH));
                }
                libc::alarm(20);
                Ok(())
            });
        }
        cmd
    }

    pub fn layer(&self, scene: &Scene) -> Result<Layer> {
        let geometry = serde_json::to_string(&scene.output().bounds()?).map_err(|_| INVALID)?;
        let mut cmd = self.command("/usr/bin/python3");
        cmd.env("GDK_BACKEND", "wayland")
            .env("NO_AT_BRIDGE", "1")
            .args(["-I", "-B", "-c", PROGRAM, &geometry])
            .stdin(Stdio::piped());
        let layer = Layer(cmd.spawn().map_err(|_| LAYER)?);
        let fd = layer.0.stdout.as_ref().ok_or(LAYER)?.as_raw_fd();
        if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
            return Err(LAYER);
        }
        Ok(layer)
    }

    pub fn capture(&self, scene: &Scene, start: Instant) -> Result<Vec<u8>> {
        let [x, y] = scene.window.at;
        let [w, h] = scene.window.size;
        let region = format!("{x},{y} {w}x{h}");
        let mut cmd = self.command("/usr/bin/grim");
        cmd.args(["-c", "-s", "1", "-l", "1", "-g", &region, "-"])
            .stdin(Stdio::null());
        scene.check(&self.scene()?, start.elapsed())?;
        writeln!(io::stderr(), "{{\"screen\":\"capturing\"}}").map_err(|_| CAPTURE)?;
        let result = cmd.output();
        writeln!(io::stderr(), "{{\"screen\":\"hidden\"}}").map_err(|_| CAPTURE)?;
        let result = result.map_err(|_| CAPTURE)?;
        let png = result.stdout;
        if !result.status.success()
            || !png.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
            || png.get(16..20) != Some(w.to_be_bytes().as_slice())
            || png.get(20..24) != Some(h.to_be_bytes().as_slice())
            || !png.ends_with(b"\0\0\0\0IEND\xaeB`\x82")
        {
            return Err(CAPTURE);
        }
        scene.check(&self.scene()?, start.elapsed())?;
        Ok(png)
    }
}

impl Layer {
    fn draw(&mut self, data: &str) -> Result<()> {
        let input = self.0.stdin.as_mut().ok_or(LAYER)?;
        writeln!(input, "{data}").map_err(|_| LAYER)?;
        let output = self.0.stdout.as_mut().ok_or(LAYER)?;
        let mut ack = [0];
        let n = transfer(Instant::now(), output.as_raw_fd(), libc::POLLIN, || {
            output.read(&mut ack)
        })?;
        (n == 1 && ack[0] == b'+').then_some(()).ok_or(LAYER)
    }

    pub fn notice(&mut self) -> Result<()> {
        self.draw("null")
    }

    pub fn show(
        &mut self,
        desktop: &Desktop,
        scene: &Scene,
        rect: [i32; 4],
        label: &str,
        start: Instant,
    ) -> Result<()> {
        self.draw(&json!({"rect":rect,"label":label}).to_string())?;
        loop {
            if let Some(status) = self.0.try_wait().map_err(|_| LAYER)? {
                return status.success().then_some(()).ok_or(LAYER);
            }
            if start.elapsed() >= TTL {
                return Err(STALE);
            }
            scene.check(&desktop.scene()?, start.elapsed())?;
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
