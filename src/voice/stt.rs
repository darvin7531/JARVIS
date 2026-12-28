//! Select a local PCM → JSON recognizer without accepting paths or shell commands.
use super::{Deserialize, DENIED};

#[derive(Deserialize)]
#[serde(try_from = "String")]
pub(super) struct Listener(pub(super) String);

impl Default for Listener {
    fn default() -> Self {
        Self("jarvis-listen".into())
    }
}

impl TryFrom<String> for Listener {
    type Error = &'static str;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        let allowed = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
        if !(1..=64).contains(&id.len()) || !id.bytes().all(allowed) {
            return Err(DENIED);
        }
        Ok(Self(format!("jarvis-listen-{id}")))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Transcript {
    pub text: String,
    pub samples: u64,
    pub stt_ms: u64,
}
