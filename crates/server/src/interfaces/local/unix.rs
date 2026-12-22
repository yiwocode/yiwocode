//! Guard terminal state across both prompts, including signal cancellation.

use super::{Confirmation, Password, line};
use rustix::fs::OFlags;
use rustix::termios::{OptionalActions, Termios, tcgetattr, tcsetattr};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::time::Duration;
use tokio::signal::unix::{SignalKind, signal};

struct Terminal {
    tty: File,
    original: Option<Termios>,
}

impl Terminal {
    fn open() -> io::Result<Self> {
        let tty = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(OFlags::NONBLOCK.bits() as i32)
            .open("/dev/tty")?;
        let original = tcgetattr(&tty)?;
        let mut raw = original.clone();
        raw.make_raw();
        tcsetattr(&tty, OptionalActions::Flush, &raw)?;
        Ok(Self {
            tty,
            original: Some(original),
        })
    }

    fn restore(&mut self) -> io::Result<()> {
        if let Some(original) = &self.original {
            tcsetattr(&self.tty, OptionalActions::Flush, original)?;
            self.original = None;
        }
        Ok(())
    }

    async fn next(&self) -> io::Result<u8> {
        // Periodically yield on an idle terminal so signals cancel the read.
        let mut byte = [0];
        loop {
            match (&self.tty).read_exact(&mut byte) {
                Ok(()) => return Ok(byte[0]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(e) => return Err(e),
            }
        }
    }

    async fn confirm(&self, guided: bool) -> io::Result<Confirmation> {
        let mut tty = &self.tty;
        tty.write_all(b"New admin password: ")?;
        let first = line(|| self.next(), guided).await?;
        if guided && let Err(error) = Password::validate(first.clone()) {
            writeln!(tty, "\r")?;
            return Ok(Err(error));
        }
        tty.write_all(b"\r\nConfirm password: ")?;
        let second = line(|| self.next(), guided).await?;
        tty.write_all(b"\r\n")?;
        Ok(Password::confirmed(first, second))
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

pub(super) async fn prompt(guided: bool) -> io::Result<Confirmation> {
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    let mut quit = signal(SignalKind::quit())?;
    let mut terminal = Terminal::open()?;
    let result = tokio::select! {
        biased;
        _ = interrupt.recv() => Err(io::ErrorKind::Interrupted.into()),
        _ = terminate.recv() => Err(io::ErrorKind::Interrupted.into()),
        _ = hangup.recv() => Err(io::ErrorKind::Interrupted.into()),
        _ = quit.recv() => Err(io::ErrorKind::Interrupted.into()),
        result = terminal.confirm(guided) => result,
    };
    result.and_then(|confirmation| {
        terminal.restore()?;
        Ok(confirmation)
    })
}
