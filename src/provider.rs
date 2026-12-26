//! Streaming local Ollama provider. Prompts and server errors are never logged.
use std::{
    io::{Read, Write},
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidRequest,
    Cancelled,
    Timeout,
    Budget,
    Incomplete(Usage),
    Transport,
    InvalidStream,
    Truncated,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}
pub struct ContextBounds {
    pub input: u32,
    pub window: u32,
}
pub struct Request<'a> {
    pub model: &'a str,
    pub prompt: &'a str,
    pub max_tokens: u32,
    pub max_output_bytes: usize,
    pub deadline: Instant,
}
/// Emitted text is provisional until `generate` returns success with usage.
/// Callbacks must return promptly: timeout and cancellation cannot interrupt them.
pub trait Provider {
    fn generate(
        &self,
        request: &Request<'_>,
        cancelled: &Arc<AtomicBool>,
        emit: &mut dyn FnMut(&str),
    ) -> Result<Usage, Error>;
}
fn check_deadline(r: &Request<'_>, cancelled: &AtomicBool) -> Result<(), Error> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    if Instant::now() >= r.deadline {
        return Err(Error::Timeout);
    }
    Ok(())
}
fn validate(r: &Request<'_>, cancelled: &AtomicBool) -> Result<(), Error> {
    check_deadline(r, cancelled)?;
    if r.model.is_empty()
        || r.prompt.len() > 1024 * 1024
        || r.max_tokens == 0
        || r.max_output_bytes == 0
    {
        return Err(Error::InvalidRequest);
    }
    Ok(())
}
pub struct MockProvider {
    text: String,
}
impl MockProvider {
    pub fn new(text: &str) -> Self {
        Self { text: text.into() }
    }
}
impl Provider for MockProvider {
    fn generate(
        &self,
        r: &Request<'_>,
        cancelled: &Arc<AtomicBool>,
        emit: &mut dyn FnMut(&str),
    ) -> Result<Usage, Error> {
        validate(r, cancelled)?;
        if self.text.len() > r.max_output_bytes {
            return Err(Error::Budget);
        }
        check_deadline(r, cancelled)?;
        emit(&self.text);
        Ok(Usage {
            input_tokens: 1,
            output_tokens: 1,
        })
    }
}
struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Uses curl for HTTP framing. Loopback does not guarantee the server handles data locally.
pub struct Ollama {
    pub port: u16,
    pub trusted_no_truncation: bool,
}
impl Provider for Ollama {
    fn generate(
        &self,
        r: &Request<'_>,
        cancelled: &Arc<AtomicBool>,
        emit: &mut dyn FnMut(&str),
    ) -> Result<Usage, Error> {
        self.generate_bounded(r, cancelled, emit, None)
    }
}
impl Ollama {
    pub fn generate_bounded(
        &self,
        r: &Request<'_>,
        cancelled: &Arc<AtomicBool>,
        emit: &mut dyn FnMut(&str),
        max_input_tokens: Option<u32>,
    ) -> Result<Usage, Error> {
        let bounds = max_input_tokens.map(|input| ContextBounds {
            input,
            window: input,
        });
        self.generate_bounded_json(r, cancelled, emit, bounds, None, None)
    }

    pub fn generate_bounded_json(
        &self,
        r: &Request<'_>,
        cancelled: &Arc<AtomicBool>,
        emit: &mut dyn FnMut(&str),
        bounds: Option<ContextBounds>,
        format: Option<&serde_json::Value>,
        system: Option<&str>,
    ) -> Result<Usage, Error> {
        validate(r, cancelled)?;
        if !self.trusted_no_truncation {
            return Err(Error::InvalidRequest);
        }
        let mut payload = serde_json::json!({"model":r.model,"prompt":r.prompt,"stream":true,"truncate":false,"shift":false,"options":{"num_predict":r.max_tokens}});
        if let Some(system) = system {
            payload["system"] = system.into();
        }
        if let Some(format) = format {
            payload["format"] = format.clone();
        }
        if let Some(bound) = &bounds {
            payload["options"]["num_ctx"] = bound.window.into();
        }
        let max_input_tokens = bounds.map(|bound| bound.input);
        let payload = serde_json::to_vec(&payload).map_err(|_| Error::InvalidRequest)?;
        check_deadline(r, cancelled)?;
        let parent = std::process::id();
        let mut command = Command::new("curl");
        // PR_SET_PDEATHSIG is not inherited across fork; bind curl to its worker.
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::getppid() != parent as libc::pid_t {
                    return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
        let mut child = ChildGuard(
            command
                .args([
                    "--disable",
                    "--silent",
                    "--fail",
                    "--no-buffer",
                    "--noproxy",
                    "*",
                    "--header",
                    "Content-Type: application/json",
                    "--data-binary",
                    "@-",
                    &format!("http://127.0.0.1:{}/api/generate", self.port),
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|_| Error::Transport)?,
        );
        check_deadline(r, cancelled)?;
        let mut input = child.0.stdin.take().ok_or(Error::Transport)?;
        let deadline = r.deadline;
        let writer_cancelled = Arc::clone(cancelled);
        thread::spawn(move || {
            let mut remaining = payload.as_slice();
            while !remaining.is_empty()
                && !writer_cancelled.load(Ordering::Relaxed)
                && Instant::now() < deadline
            {
                match input.write(remaining) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => remaining = &remaining[n..],
                }
            }
        });
        let mut output = child.0.stdout.take().ok_or(Error::Transport)?;
        let (tx, rx) = mpsc::sync_channel(2);
        let reader_cancelled = Arc::clone(cancelled);
        thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                if reader_cancelled.load(Ordering::Relaxed) || Instant::now() >= deadline {
                    break;
                }
                match output.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx.send(Ok(buf[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                    Err(_) => {
                        let _ = tx.send(Err(()));
                        break;
                    }
                }
            }
        });
        let mut line = Vec::new();
        let mut output_bytes = 0usize;
        let mut usage = None;
        let mut incomplete = false;
        let result = loop {
            if let Err(error) = check_deadline(r, cancelled) {
                break Err(error);
            }
            match rx.recv_timeout(Duration::from_millis(25)) {
                Ok(Ok(bytes)) => {
                    if let Err(error) = check_deadline(r, cancelled) {
                        break Err(error);
                    }
                    let mut error = None;
                    for byte in bytes {
                        if usage.is_some() {
                            error = Some(Error::InvalidStream);
                            break;
                        }
                        if byte != b'\n' {
                            line.push(byte);
                            if line.len() > 1024 * 1024 {
                                error = Some(Error::Budget);
                                break;
                            }
                            continue;
                        }
                        let parsed: Result<serde_json::Value, _> = serde_json::from_slice(&line);
                        line.clear();
                        let value = match parsed {
                            Ok(v) => v,
                            Err(_) => {
                                error = Some(Error::InvalidStream);
                                break;
                            }
                        };
                        let Some(done) = value.get("done").and_then(|v| v.as_bool()) else {
                            error = Some(Error::InvalidStream);
                            break;
                        };
                        let Some(text) = value.get("response").and_then(|v| v.as_str()) else {
                            error = Some(Error::InvalidStream);
                            break;
                        };
                        let next_bytes = output_bytes.checked_add(text.len());
                        let over_bytes = next_bytes.is_none_or(|n| n > r.max_output_bytes);
                        if over_bytes && !done {
                            error = Some(Error::Budget);
                            break;
                        }
                        output_bytes = next_bytes.unwrap_or(usize::MAX);
                        if done {
                            match value.get("done_reason") {
                                Some(reason) if reason.as_str() == Some("stop") => {}
                                Some(reason) if reason.as_str() == Some("length") => {
                                    incomplete = true
                                }
                                _ => {
                                    error = Some(Error::InvalidStream);
                                    break;
                                }
                            }
                            match (
                                value.get("prompt_eval_count").and_then(|v| v.as_u64()),
                                value.get("eval_count").and_then(|v| v.as_u64()),
                            ) {
                                (Some(input_tokens), Some(output_tokens)) => {
                                    if output_tokens > u64::from(r.max_tokens)
                                        || max_input_tokens
                                            .is_some_and(|max| input_tokens > u64::from(max))
                                    {
                                        incomplete = true;
                                    }
                                    usage = Some(Usage {
                                        input_tokens,
                                        output_tokens,
                                    })
                                }
                                _ => {
                                    error = Some(Error::InvalidStream);
                                    break;
                                }
                            }
                            if over_bytes {
                                incomplete = true;
                            }
                        }
                        if !(over_bytes
                            || (done
                                && incomplete
                                && (usage.as_ref().is_some_and(|u| {
                                    u.output_tokens > u64::from(r.max_tokens)
                                        || max_input_tokens
                                            .is_some_and(|max| u.input_tokens > u64::from(max))
                                }))))
                        {
                            if let Err(e) = check_deadline(r, cancelled) {
                                error = Some(e);
                                break;
                            }
                            emit(text);
                        }
                    }
                    if let Some(e) = error {
                        break Err(e);
                    }
                }
                Ok(Err(())) => break Err(Error::Transport),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let status = loop {
                        check_deadline(r, cancelled)?;
                        if let Some(status) = child.0.try_wait().map_err(|_| Error::Transport)? {
                            break status;
                        }
                        thread::sleep(Duration::from_millis(25));
                    };
                    check_deadline(r, cancelled)?;
                    break if !status.success() {
                        Err(Error::Transport)
                    } else if !line.is_empty() {
                        Err(Error::Truncated)
                    } else {
                        match usage {
                            Some(usage) if incomplete => Err(Error::Incomplete(usage)),
                            Some(usage) => Ok(usage),
                            None => Err(Error::Truncated),
                        }
                    };
                }
            }
        };
        result
    }
}
