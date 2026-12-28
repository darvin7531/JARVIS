//! One half-duplex owner turn. No audio, transcript or reply goes into the task journal.
mod audio;
mod browser;
mod control;
mod phrases;
mod stt;

pub(crate) use browser::panel;
use serde::Deserialize;
use serde_json::json;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, &'static str>;
const DENIED: &str = "voice_denied";
const IO: &str = "voice_io";
const CANCEL: &str = "cancelled";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    microphone: bool,
    threads: u8,
    style: String,
    steps: Option<u8>,
    vad: Option<[u16; 3]>,
    #[serde(default)]
    stt: stt::Listener,
    persona: Option<String>,
    language: Option<String>,
}

impl Settings {
    fn load(root: &Path) -> Result<Self> {
        let mut bytes = Vec::new();
        crate::world::owner_file(&root.join("voice.json"))
            .map_err(|_| DENIED)?
            .take(4097)
            .read_to_end(&mut bytes)
            .map_err(|_| IO)?;
        let value: Self = serde_json::from_slice(&bytes).map_err(|_| DENIED)?;
        if bytes.len() > 4096
            || !matches!(value.style.as_bytes(), [b'M' | b'F', b'1'..=b'5'])
            || !matches!(value.threads, 1 | 2 | 4 | 8)
            || !matches!(value.steps, None | Some(1..=32))
            || !matches!(value.vad, None | Some([1..=99, 0..=2000, 32..=5000]))
            || !matches!(value.language.as_deref(), None | Some("ru" | "en"))
            || (value.language.is_some() && value.persona.is_none())
        {
            return Err(DENIED);
        }
        Ok(value)
    }
}

struct Turn<'a> {
    root: &'a Path,
    settings: Settings,
    live: bool,
    id: String,
    start: Instant,
    timeout: Duration,
    cancelled: Arc<AtomicBool>,
    released: AtomicBool,
    paused: AtomicBool,
    done: AtomicBool,
}

impl<'a> Turn<'a> {
    fn new(root: &'a Path, settings: Settings, timeout: Duration) -> Self {
        Self {
            root,
            settings,
            live: false,
            id: String::new(),
            start: Instant::now(),
            timeout,
            cancelled: Arc::new(AtomicBool::new(false)),
            paused: AtomicBool::new(false),
            released: AtomicBool::new(false),
            done: AtomicBool::new(false),
        }
    }

    fn check(&self) -> Result<()> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(CANCEL);
        }
        if self.start.elapsed() >= self.timeout {
            return Err("voice_timeout");
        }
        Ok(())
    }

    fn state(&self, phase: &str) -> Result<()> {
        let event = json!({"turn_id":self.id,"voice":phase});
        writeln!(std::io::stderr().lock(), "{event}").map_err(|_| IO)
    }

    fn reply(&self, config: &crate::chat::Config, prompt: &str) -> Result<audio::Playback> {
        let persona = self
            .settings
            .persona
            .as_deref()
            .map(|name| (name, self.settings.language.as_deref()));
        let (send, receive) = mpsc::sync_channel(4);
        std::thread::scope(|scope| {
            let speaker = scope.spawn(|| {
                let result = audio::play(self, receive);
                if result.is_err() {
                    self.cancelled.store(true, Ordering::Release);
                }
                result
            });
            let mut queue = phrases::Queue::new(self, send);
            let result =
                crate::chat::voice_reply(config, prompt, persona, &self.cancelled, &mut |s| {
                    queue.push(s)
                })
                .and_then(|_| queue.flush());
            if result.is_err() {
                self.cancelled.store(true, Ordering::Release);
            }
            drop(queue);
            let played = speaker.join().map_err(|_| IO)?;
            if let Err(code) = played {
                if code != CANCEL {
                    return Err(code);
                }
            }
            result?;
            self.check()?;
            played
        })
    }

    fn execute(&self, config: &crate::chat::Config) -> Result<()> {
        self.state(if self.live { "microphone" } else { "pcm_input" })?;
        let heard = audio::listen(self)?;
        self.check()?;
        let prompt = heard.text.trim();
        if prompt.is_empty() {
            return Err("voice_no_speech");
        }
        self.state("thinking")?;
        let played = self.reply(config, prompt)?;
        let event = json!({"turn_id":self.id,"voice":"complete","speech_samples":heard.samples,
            "stt_ms":heard.stt_ms,"ttfa_ms":played.first_ms,"output_samples":played.samples,
            "elapsed_ms":self.start.elapsed().as_millis()});
        writeln!(std::io::stderr().lock(), "{event}").map_err(|_| IO)
    }
}

fn check_root(root: &Path) -> Result<()> {
    let meta = root.symlink_metadata().map_err(|_| DENIED)?;
    if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
        return Err(DENIED);
    }
    Ok(())
}

fn disable_dumps() -> Result<()> {
    // A turn holds private PCM and text in memory, including in its helper processes.
    let limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    if unsafe { libc::setrlimit(libc::RLIMIT_CORE, &limit) } != 0 {
        return Err(DENIED);
    }
    Ok(())
}

pub(crate) fn run(args: Vec<OsString>) -> Result<()> {
    let [op, dir, tail @ ..] = args.as_slice() else {
        return Err("invalid_arguments");
    };
    let root = Path::new(dir);
    check_root(root)?;
    let live = match (op.to_str(), tail) {
        (Some("hold"), []) => true,
        (Some("pipe"), []) => false,
        (Some(action @ ("cancel" | "release" | "pause" | "resume" | "status")), _) => {
            return control::send(root, action, tail);
        }
        _ => return Err("invalid_arguments"),
    };
    let settings = Settings::load(root)?;
    if (live && !settings.microphone) || (!live && unsafe { libc::isatty(1) } != 0) {
        return Err(DENIED);
    }
    disable_dumps()?;
    let config = crate::chat::voice_config(root)?;
    let _foreground =
        jarvis::storage::SqliteStore::voice_foreground(root).map_err(|_| "voice_busy")?;
    let mut turn = Turn::new(root, settings, Duration::from_secs(180));
    turn.live = live;
    for signal in [libc::SIGINT, libc::SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&turn.cancelled)).map_err(|_| IO)?;
    }
    let mut random = [0; 8];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut random))
        .map_err(|_| IO)?;
    turn.id = format!("{:016x}", u64::from_le_bytes(random));
    control::with_socket(&turn, || turn.execute(&config))
}
