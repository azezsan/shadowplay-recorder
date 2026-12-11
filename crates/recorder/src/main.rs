//! The recorder process's exe. See the library's doc comment.
//!
//! Commands arrive on standard input and events leave on standard output,
//! so nothing else may print there: the log goes to standard error, which
//! the app copies into its own log.

use std::io;
use std::process::ExitCode;

use recorder_core::recorder_process::STAND_IN;
use recorder_process::stand_in::StandIn;
use recorder_process::{lines, serve};

struct ErrorStreamLog;

impl log::Log for ErrorStreamLog {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            eprintln!(
                "{}: {}",
                record.level().as_str().to_lowercase(),
                record.args()
            );
        }
    }

    fn flush(&self) {}
}

fn main() -> ExitCode {
    if log::set_logger(&ErrorStreamLog).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    let stand_in = std::env::args().any(|argument| argument == STAND_IN);
    let commands = lines(io::BufReader::new(io::stdin()));
    let events = io::stdout();

    #[cfg(windows)]
    if !stand_in {
        serve(
            recorder_process::capture::Obs::start_engine,
            commands,
            events,
        );
        return ExitCode::SUCCESS;
    }
    // Off Windows there is no other engine, with or without the argument.
    let _ = stand_in;
    serve(|| Ok(StandIn::default()), commands, events);
    ExitCode::SUCCESS
}
