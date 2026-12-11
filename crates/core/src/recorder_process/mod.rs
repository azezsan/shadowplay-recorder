//! The recorder process, seen from the app: the child process that hosts
//! OBS's engine for the built-in recorder (`docs/adr/0004`). The process
//! itself is the `recorder-process` crate; `protocol` is what the two say to
//! each other.
//!
//! [`RecorderProcess`] starts the child, sends it commands and hands back
//! what it reports. When the child dies, however it dies, the next
//! [`RecorderProcess::next`] says [`Notice::Exited`], and
//! [`RecorderProcess::start`] starts a new one. Nothing here restarts it by
//! itself: when and how often to try again is the caller's rule.
//!
//! [`RecorderProcess::record_for`] is the whole exchange for one short
//! recording, which is what the window's test button runs.

pub mod protocol;

use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command as Process, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use protocol::{Command, EngineKind, Event, VideoSettings};

use crate::mp4::{self, Mp4Facts};
use crate::platform;

/// The recorder process's file name, without the extension Windows adds.
pub const PROGRAM: &str = "recorder-process";
/// The argument that makes a recorder process run its stand-in engine.
pub const STAND_IN: &str = "--stand-in";

/// How long a recorder process told to shut down may take before it is
/// killed. Finishing a recording's file is what takes time.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(10);

/// How long OBS's engine may take to come up. It loads its modules and asks
/// each graphics card's encoder whether it works.
const READY_WITHIN: Duration = Duration::from_secs(30);
/// How long a recording may take to begin, with every encoder tried.
const STARTED_WITHIN: Duration = Duration::from_secs(30);
/// How long a recording may take to finish its file.
const STOPPED_WITHIN: Duration = Duration::from_secs(40);

/// A recording made by [`RecorderProcess::record_for`], and what its file
/// turned out to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortRecording {
    pub file: PathBuf,
    /// The engine's name for the video encoder it used.
    pub encoder: String,
    /// False when the processor encoded, the fallback.
    pub hardware: bool,
    pub facts: Mp4Facts,
}

/// What a recorder process did since the last look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    Event(Event),
    /// The process is gone, with its exit code if it left one. Commands
    /// fail until it is started again.
    Exited(Option<i32>),
}

/// One recorder process and the pipes to it.
pub struct RecorderProcess {
    program: PathBuf,
    arguments: Vec<String>,
    running: Option<Running>,
    /// Whether the process last said it runs the stand-in engine.
    stand_in: bool,
}

struct Running {
    child: Child,
    commands: ChildStdin,
    /// Each event the child wrote. The sender is dropped when the child's
    /// output closes, which is how its death is noticed.
    events: Receiver<Event>,
}

impl RecorderProcess {
    /// A recorder process that is not started yet. `program` is its exe.
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            arguments: Vec::new(),
            running: None,
            stand_in: false,
        }
    }

    /// The recorder process that ships beside the running exe.
    pub fn beside_current_exe() -> io::Result<Self> {
        let exe = std::env::current_exe()?;
        let name = format!("{PROGRAM}{}", std::env::consts::EXE_SUFFIX);
        Ok(Self::new(exe.with_file_name(name)))
    }

    /// Adds an argument each start passes, such as [`STAND_IN`].
    pub fn with_argument(mut self, argument: &str) -> Self {
        self.arguments.push(argument.to_string());
        self
    }

    /// Starts the process unless one is running. Its [`Event::Ready`]
    /// arrives through [`Self::next`].
    pub fn start(&mut self) -> io::Result<()> {
        if self.running.is_some() {
            return Ok(());
        }
        let mut process = Process::new(&self.program);
        process
            .args(&self.arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        platform::hide_console(&mut process);
        let mut child = process.spawn()?;
        let commands = child.stdin.take().expect("stdin was piped");
        let output = child.stdout.take().expect("stdout was piped");
        let log = child.stderr.take().expect("stderr was piped");

        let (sender, events) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                match protocol::decode(&line) {
                    Some(event) => {
                        if sender.send(event).is_err() {
                            break;
                        }
                    }
                    None => log::debug!("recorder process said: {line}"),
                }
            }
        });
        thread::spawn(move || {
            for line in BufReader::new(log).lines().map_while(Result::ok) {
                log::info!("recorder process: {line}");
            }
        });
        log::info!("started the recorder process ({})", child.id());
        self.running = Some(Running {
            child,
            commands,
            events,
        });
        Ok(())
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// The running process's id.
    pub fn id(&self) -> Option<u32> {
        self.running.as_ref().map(|running| running.child.id())
    }

    /// Sends a command. An error means the process is not running or has
    /// just died; [`Self::next`] then reports the exit.
    pub fn send(&mut self, command: &Command) -> io::Result<()> {
        let running = self
            .running
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "not running"))?;
        running
            .commands
            .write_all(protocol::encode(command).as_bytes())?;
        running.commands.flush()
    }

    /// Waits up to `timeout` for the next thing the process did. `None`
    /// when nothing happened in that time, or when it is not running.
    pub fn next(&mut self, timeout: Duration) -> Option<Notice> {
        let running = self.running.as_mut()?;
        match running.events.recv_timeout(timeout) {
            Ok(event) => Some(Notice::Event(event)),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => {
                let mut running = self.running.take()?;
                let code = running.child.wait().ok().and_then(|status| status.code());
                log::warn!("the recorder process exited ({code:?})");
                Some(Notice::Exited(code))
            }
        }
    }

    /// Records the main screen into `file` for `length` and reads the file's
    /// facts. Starts the process first if it is not running, so a process
    /// that died during the last recording is replaced by this one.
    ///
    /// The error is a sentence for the window. The stand-in engine records
    /// nothing, which is reported as an error too.
    pub fn record_for(
        &mut self,
        file: PathBuf,
        video: VideoSettings,
        length: Duration,
    ) -> Result<ShortRecording, String> {
        if !self.is_running() {
            self.start()
                .map_err(|e| format!("The recorder process could not be started: {e}"))?;
            match self.wait_for(READY_WITHIN, "to be ready")? {
                Event::Ready {
                    engine, version, ..
                } => {
                    log::info!("the recorder process is ready ({engine:?} {version})");
                    if engine == EngineKind::StandIn {
                        self.stand_in = true;
                    }
                }
                other => return Err(self.unexpected(other)),
            }
        }
        self.command(&Command::Start {
            file: file.clone(),
            video,
        })?;
        let (encoder, hardware) = match self.wait_for(STARTED_WITHIN, "to start recording")? {
            Event::Started {
                encoder, hardware, ..
            } => (encoder, hardware),
            other => return Err(self.unexpected(other)),
        };
        thread::sleep(length);
        self.command(&Command::Stop)?;
        match self.wait_for(STOPPED_WITHIN, "to finish the file")? {
            Event::Stopped { .. } => {}
            other => return Err(self.unexpected(other)),
        }
        if self.stand_in {
            return Err("The stand-in recorder answered and recorded nothing. \
                        Real recording needs Windows."
                .into());
        }
        let facts = mp4::facts(&file)
            .map_err(|e| format!("The recording at {} cannot be read: {e}", file.display()))?;
        Ok(ShortRecording {
            file,
            encoder,
            hardware,
            facts,
        })
    }

    fn command(&mut self, command: &Command) -> Result<(), String> {
        self.send(command)
            .map_err(|e| match self.next(Duration::ZERO) {
                Some(Notice::Exited(code)) => exited(code),
                _ => format!("The recorder process did not take the command: {e}"),
            })
    }

    /// The next event that answers a command, or why there is none. What
    /// the recorder process says of its own accord about the capture comes
    /// at any moment and is only logged here.
    fn wait_for(&mut self, timeout: Duration, what: &str) -> Result<Event, String> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.next(deadline.saturating_duration_since(Instant::now())) {
                Some(Notice::Event(Event::Capture {
                    capture, reason, ..
                })) => {
                    log::info!("the recorder process captures the {capture:?}: {reason}");
                }
                // An answer to a question asked before this exchange began.
                Some(Notice::Event(Event::Progress { .. } | Event::Rebuilt)) => {}
                // Recording lighter (#85): comes with such a progress.
                Some(Notice::Event(Event::FrameCounts { .. })) => {}
                // Said on the way to the start's own answer.
                Some(Notice::Event(Event::EncoderFailed { encoder, reason })) => {
                    log::warn!("the encoder {encoder} did not start: {reason}");
                }
                // Instant replay (#81) goes on beside the exchange.
                Some(Notice::Event(
                    Event::ReplayStarted
                    | Event::ReplayEnded { .. }
                    | Event::ReplayProgress { .. }
                    | Event::ReplaySaved { .. }
                    | Event::ReplaySaveFailed { .. }
                    // On disk (#82).
                    | Event::ReplaySealed
                    | Event::ReplayRingFailed { .. },
                )) => {}
                // Look back (#89): an answer to a question of its own.
                Some(Notice::Event(Event::AppSound { .. })) => {}
                Some(Notice::Event(event)) => return Ok(event),
                Some(Notice::Exited(code)) => return Err(exited(code)),
                None => {
                    // Whatever it is doing, it is no use any more.
                    self.kill();
                    return Err(format!(
                        "The recorder process took more than {} s {what}.",
                        timeout.as_secs()
                    ));
                }
            }
        }
    }

    /// An event that is a failure, or one that should not come now.
    fn unexpected(&mut self, event: Event) -> String {
        match event {
            Event::EngineFailed { reason } => format!("The recorder could not start: {reason}"),
            Event::StartFailed { reason } => format!("The recording did not start: {reason}"),
            Event::StopFailed { reason } => format!("The recording did not finish: {reason}"),
            other => {
                self.kill();
                format!("The recorder process said {other:?} out of turn.")
            }
        }
    }

    /// Ends the process at once, whatever it is doing. A recording in
    /// progress keeps the fragments written so far.
    pub fn kill(&mut self) {
        if let Some(mut running) = self.running.take() {
            let _ = running.child.kill();
            let _ = running.child.wait();
        }
    }

    /// Asks the process to stop whatever records and exit, and kills it if
    /// it has not within the grace time.
    pub fn shut_down(&mut self) {
        let Some(mut running) = self.running.take() else {
            return;
        };
        let asked = running
            .commands
            .write_all(protocol::encode(&Command::Shutdown).as_bytes())
            .and_then(|()| running.commands.flush());
        // Closing its input also ends it, should the command not arrive.
        drop(running.commands);
        let deadline = std::time::Instant::now() + SHUTDOWN_GRACE;
        while asked.is_ok() && std::time::Instant::now() < deadline {
            if !matches!(running.child.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = running.child.kill();
        let _ = running.child.wait();
    }
}

fn exited(code: Option<i32>) -> String {
    match code {
        Some(code) => format!("The recorder process stopped by itself (exit code {code})."),
        None => "The recorder process stopped by itself.".into(),
    }
}

impl Drop for RecorderProcess {
    fn drop(&mut self) {
        self.shut_down();
    }
}
