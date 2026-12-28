//! Device-free, one-shot browser requests. Selection never edits the desktop configuration.
use super::*;
use serde_json::Value;
use std::fs;

const STYLES: [&str; 10] = ["F1", "F2", "F3", "F4", "F5", "M1", "M2", "M3", "M4", "M5"];

fn settings(root: &Path) -> Result<Settings> {
    match root.join("voice.json").symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings {
            microphone: false,
            threads: 2,
            style: String::new(),
            steps: None,
            vad: None,
            stt: stt::Listener::default(),
            persona: None,
            language: None,
        }),
        _ => Settings::load(root),
    }
}

fn installed(root: &Path, style: &str) -> bool {
    let models = root.join("models");
    let dir = models.join("voice_styles");
    STYLES.contains(&style)
        && audio::trusted(&models).is_ok_and(|m| m.is_dir())
        && audio::trusted(&dir).is_ok_and(|m| m.is_dir())
        && audio::trusted(&dir.join(format!("{style}.json"))).is_ok_and(|m| m.is_file())
}

fn listener(id: &str) -> Result<stt::Listener> {
    if id.is_empty() {
        Ok(stt::Listener::default())
    } else {
        stt::Listener::try_from(id.to_owned())
    }
}

fn status(root: &Path, config: &Settings) -> Result<Value> {
    let bin = root.join("bin");
    let mut listeners = Vec::new();
    if audio::trusted(&bin).is_ok_and(|m| m.is_dir()) {
        for (index, entry) in fs::read_dir(bin).map_err(|_| IO)?.enumerate() {
            if index >= 1024 {
                return Err(DENIED);
            }
            let name = entry.map_err(|_| IO)?.file_name();
            let Some(name) = name.to_str() else { continue };
            let id = name.strip_prefix("jarvis-listen-").unwrap_or_default();
            if listener(id).is_ok_and(|l| l.0 == name) && audio::executable(root, name).is_ok() {
                listeners.push(id.to_owned());
            }
        }
        listeners.sort_unstable();
    }
    let speaker = audio::executable(root, "jarvis-speak").is_ok();
    let styles: Vec<_> = STYLES
        .into_iter()
        .filter(|s| speaker && installed(root, s))
        .collect();
    let id = config
        .stt
        .0
        .strip_prefix("jarvis-listen-")
        .unwrap_or_default();
    Ok(json!({"listeners":listeners,"stt":id,"speaker":speaker,
        "styles":styles,"style":config.style}))
}

fn decode(pcm: &str) -> Result<Vec<u8>> {
    if pcm.is_empty()
        || pcm.len() > 480_000 * 4
        || !pcm.len().is_multiple_of(4)
        || !pcm.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(DENIED);
    }
    (0..pcm.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&pcm[i..i + 2], 16).map_err(|_| DENIED))
        .collect()
}

fn encode(pcm: &[u8]) -> String {
    const HEX: &[u8] = b"0123456789abcdef";
    let mut text = String::with_capacity(pcm.len() * 2);
    for &byte in pcm {
        text.push(HEX[(byte >> 4) as usize] as char);
        text.push(HEX[(byte & 15) as usize] as char);
    }
    text
}

pub(crate) fn panel(root: &Path, op: &str, data: &Value) -> Result<Value> {
    check_root(root)?;
    let fields = data.as_object().ok_or(DENIED)?;
    let mut config = settings(root)?;
    if op == "voice.status" && fields.is_empty() {
        return status(root, &config);
    }
    if fields.len() != 2 {
        return Err(DENIED);
    }
    disable_dumps()?;
    let _foreground =
        jarvis::storage::SqliteStore::voice_foreground(root).map_err(|_| "voice_busy")?;
    let timeout = Duration::from_secs(45);
    match op {
        "voice.transcribe" => {
            config.stt = listener(data["stt"].as_str().ok_or(DENIED)?)?;
            let pcm = decode(data["pcm"].as_str().ok_or(DENIED)?)?;
            let turn = Turn::new(root, config, timeout);
            let heard = audio::transcribe(&turn, &pcm)?;
            if heard.samples > pcm.len() as u64 / 2 {
                return Err("voice_engine");
            }
            if heard.text.trim().is_empty() {
                return Err("voice_no_speech");
            }
            Ok(json!({"text":heard.text.trim()}))
        }
        "voice.speak" => {
            let style = data["style"].as_str().ok_or(DENIED)?;
            let text = data["text"].as_str().ok_or(DENIED)?;
            if !installed(root, style)
                || text.trim().is_empty()
                || text.chars().count() > 240
                || text.chars().any(char::is_control)
            {
                return Err(DENIED);
            }
            config.style = style.to_owned();
            let turn = Turn::new(root, config, timeout);
            let pcm = audio::synthesize(&turn, text)?;
            Ok(json!({"pcm":encode(&pcm)}))
        }
        _ => Err(DENIED),
    }
}
