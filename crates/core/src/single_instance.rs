//! One copy of the app at a time. The first copy claims a folder and waits;
//! a later copy asks the first to show its window and exits.
//!
//! The claim is a lock on `instance.lock`, which the OS releases when the
//! process ends however it ends, so a crash leaves nothing stale. The first
//! copy listens on a loopback port it writes to `instance.port`; the later
//! copy connects there and sends [`SHOW`].

use std::fs::{self, File, TryLockError};
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

const LOCK_FILE: &str = "instance.lock";
const PORT_FILE: &str = "instance.port";
/// The line a later copy sends to the first.
const SHOW: &str = "show";
/// How long a later copy keeps trying to reach a first copy that holds the
/// lock but has not written its port yet.
const HANDOVER_WINDOW: Duration = Duration::from_secs(3);
const HANDOVER_RETRY: Duration = Duration::from_millis(100);
const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);

/// What a launch found in the folder.
#[derive(Debug)]
pub enum Claim {
    /// This is the only copy. It stays the only one while the guard lives.
    First(FirstCopy),
    /// Another copy is running; it was asked to show its window, if it
    /// could be reached. This copy should exit.
    AlreadyRunning,
}

/// Holds the claim. Dropping it lets another copy start.
#[derive(Debug)]
pub struct FirstCopy {
    _lock: File,
}

/// Claims `folder` for this copy, creating it if needed. `show` runs on a
/// background thread each time a later copy launches.
pub fn claim(folder: &Path, show: impl Fn() + Send + 'static) -> io::Result<Claim> {
    fs::create_dir_all(folder)?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(folder.join(LOCK_FILE))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            if !ask_first_copy_to_show(&folder.join(PORT_FILE)) {
                log::warn!("another copy is running but did not answer");
            }
            return Ok(Claim::AlreadyRunning);
        }
        Err(TryLockError::Error(e)) => return Err(e),
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    fs::write(folder.join(PORT_FILE), port.to_string())?;
    thread::Builder::new()
        .name("single-instance".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                if said_show(stream) {
                    show();
                }
            }
        })?;
    Ok(Claim::First(FirstCopy { _lock: lock }))
}

fn said_show(stream: TcpStream) -> bool {
    // A connection that says nothing must not hold up the next launch.
    let _ = stream.set_read_timeout(Some(CONNECT_TIMEOUT));
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).is_ok() && line.trim_end() == SHOW
}

fn ask_first_copy_to_show(port_file: &Path) -> bool {
    let deadline = Instant::now() + HANDOVER_WINDOW;
    loop {
        if send_show(port_file).is_ok() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(HANDOVER_RETRY);
    }
}

fn send_show(port_file: &Path) -> io::Result<()> {
    let port: u16 = fs::read_to_string(port_file)?
        .trim()
        .parse()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT)?;
    writeln!(stream, "{SHOW}")
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn a_second_launch_asks_the_first_copy_to_show_its_window_and_stands_down() {
        let folder = tempfile::tempdir().unwrap();
        let (shown, was_shown) = mpsc::channel();
        let first = claim(folder.path(), move || shown.send(()).unwrap()).unwrap();
        assert!(matches!(first, Claim::First(_)));

        let second = claim(folder.path(), || panic!("the second copy must not listen")).unwrap();

        assert!(matches!(second, Claim::AlreadyRunning));
        was_shown.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn a_launch_after_the_first_copy_ended_is_the_first_again() {
        let folder = tempfile::tempdir().unwrap();
        drop(claim(folder.path(), || {}).unwrap());

        let next = claim(folder.path(), || {}).unwrap();

        assert!(matches!(next, Claim::First(_)));
    }

    #[test]
    fn a_stray_connection_does_not_show_the_window() {
        let folder = tempfile::tempdir().unwrap();
        let (shown, was_shown) = mpsc::channel();
        let _first = claim(folder.path(), move || shown.send(()).unwrap()).unwrap();
        let port: u16 = fs::read_to_string(folder.path().join(PORT_FILE))
            .unwrap()
            .parse()
            .unwrap();

        let mut stray = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        writeln!(stray, "hello").unwrap();
        drop(stray);

        assert!(was_shown.recv_timeout(Duration::from_millis(300)).is_err());
    }
}
