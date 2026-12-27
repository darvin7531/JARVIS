use super::*;

pub(super) struct Queue<'a> {
    turn: &'a Turn<'a>,
    send: mpsc::SyncSender<String>,
    text: String,
    count: usize,
}

impl<'a> Queue<'a> {
    pub(super) fn new(turn: &'a Turn<'a>, send: mpsc::SyncSender<String>) -> Self {
        Self {
            turn,
            send,
            text: String::new(),
            count: 0,
        }
    }

    pub(super) fn push(&mut self, chunk: &str) -> Result<()> {
        self.turn.check()?;
        for c in chunk.chars() {
            if c.is_whitespace() && self.text.ends_with(['.', '?', '!', '…']) || c == '\n' {
                self.flush()?;
            } else if c.is_whitespace() {
                if !self.text.is_empty() && !self.text.ends_with(' ') {
                    self.text.push(' ');
                }
            } else if !c.is_control() {
                self.text.push(c);
            }
            let limit = if c.is_whitespace() { 220 } else { 240 };
            if self.text.chars().count() >= limit {
                self.flush()?;
            }
        }
        Ok(())
    }

    pub(super) fn flush(&mut self) -> Result<()> {
        let mut phrase = self.text.trim().to_owned();
        self.text.clear();
        if phrase.is_empty() {
            return Ok(());
        }
        self.count += 1;
        if self.count > 64 {
            return Err("voice_reply_limit");
        }
        loop {
            self.turn.check()?;
            match self.send.try_send(phrase) {
                Ok(()) => return Ok(()),
                Err(mpsc::TrySendError::Disconnected(_)) => return Err(CANCEL),
                Err(mpsc::TrySendError::Full(pending)) => {
                    phrase = pending;
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }
}

pub(super) fn language(text: &str) -> &'static str {
    if text.chars().any(|c| ('\u{0400}'..='\u{04ff}').contains(&c)) {
        "ru"
    } else {
        "en"
    }
}
