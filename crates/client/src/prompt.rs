//! Use the controlling terminal for protected prompts and one-time enrollment
//! output. Never write these values to stdout, stderr or a caller-provided file.

use std::io::{self, Read, Write};
use zeroize::Zeroizing;

/// Keep Unix listeners alive even while a bounded network exchange
/// completes. Finish the exchange so issued credentials can be revoked.
pub(crate) struct Prompts {
    #[cfg(unix)]
    signals: [tokio::signal::unix::Signal; 4],
}

impl Prompts {
    pub fn open() -> io::Result<Self> {
        #[cfg(unix)]
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Self {
            #[cfg(unix)]
            signals: [
                signal(SignalKind::interrupt())?,
                signal(SignalKind::terminate())?,
                signal(SignalKind::hangup())?,
                signal(SignalKind::quit())?,
            ],
        })
    }

    pub async fn check(&mut self) -> io::Result<()> {
        self.guard(std::future::ready(Ok(()))).await
    }

    pub async fn ask(&mut self, message: &str) -> io::Result<Zeroizing<String>> {
        self.guard(read(message, false)).await
    }

    pub async fn path(&mut self, message: &str, machine: bool) -> io::Result<Zeroizing<String>> {
        self.guard(read(message, !machine && interactive())).await
    }

    async fn guard<T>(&mut self, op: impl Future<Output = io::Result<T>>) -> io::Result<T> {
        #[cfg(unix)]
        {
            let [interrupt, terminate, hangup, quit] = &mut self.signals;
            tokio::select! {
                biased;
                _ = interrupt.recv() => Err(io::ErrorKind::Interrupted.into()),
                _ = terminate.recv() => Err(io::ErrorKind::Interrupted.into()),
                _ = hangup.recv() => Err(io::ErrorKind::Interrupted.into()),
                _ = quit.recv() => Err(io::ErrorKind::Interrupted.into()),
                result = op => result,
            }
        }
        #[cfg(windows)]
        op.await
    }
}

async fn line<F, Fut>(crlf: bool, mut next: F) -> io::Result<Zeroizing<String>>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = io::Result<u8>>,
{
    let mut input = Zeroizing::new(Vec::with_capacity(512));
    loop {
        match next().await? {
            b'\r' if crlf => {
                if next().await? != b'\n' {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                break;
            }
            b'\n' | b'\r' => break,
            3 | 4 => return Err(io::ErrorKind::Interrupted.into()),
            8 | 127 => {
                while let Some(byte) = input.pop() {
                    if byte & 0xc0 != 0x80 {
                        break;
                    }
                }
            }
            byte if input.len() < 512 => input.push(byte),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
    }
    let text = std::str::from_utf8(&input).map_err(|_| io::ErrorKind::InvalidData)?;
    Ok(Zeroizing::new(text.into()))
}

#[cfg(unix)]
async fn read(message: &str, visible: bool) -> io::Result<Zeroizing<String>> {
    use rustix::termios::{OptionalActions, Termios, tcgetattr, tcsetattr};
    use std::{
        fs::{File, OpenOptions},
        os::unix::fs::OpenOptionsExt,
    };

    struct Restore(File, Termios);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = tcsetattr(&self.0, OptionalActions::Flush, &self.1);
        }
    }
    let tty = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
        .open("/dev/tty")?;
    let original = tcgetattr(&tty)?;
    let mut raw = original.clone();
    if !visible {
        raw.make_raw();
    }
    let mut guard = Restore(tty, original);
    tcsetattr(&guard.0, OptionalActions::Flush, &raw)?;
    guard.0.write_all(message.as_bytes())?;
    let next = || async {
        let mut byte = [0];
        loop {
            match (&guard.0).read_exact(&mut byte) {
                Ok(()) => return Ok(byte[0]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    tokio::time::sleep(std::time::Duration::from_millis(12)).await
                }
                Err(e) => return Err(e),
            }
        }
    };
    let result = line(false, next).await;
    if !visible {
        guard.0.write_all(b"\r\n")?;
    }
    tcsetattr(&guard.0, OptionalActions::Flush, &guard.1)?;
    result
}

#[cfg(windows)]
async fn read(message: &str, visible: bool) -> io::Result<Zeroizing<String>> {
    use winsafe::{HSTD, co};
    struct Restore(HSTD, co::CONSOLE);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = self.0.SetConsoleMode(self.1);
        }
    }
    let mut output = std::fs::OpenOptions::new().write(true).open("CONOUT$")?;
    let input = HSTD::GetStdHandle(co::STD_HANDLE::INPUT)
        .map_err(io::Error::other)?
        .leak();
    let original = input.GetConsoleMode().map_err(io::Error::other)?;
    let guard = Restore(input, original);
    guard
        .0
        .SetConsoleMode(if visible {
            original | co::CONSOLE::ENABLE_ECHO_INPUT | co::CONSOLE::ENABLE_LINE_INPUT
        } else {
            original
                & !(co::CONSOLE::ENABLE_ECHO_INPUT
                    | co::CONSOLE::ENABLE_LINE_INPUT
                    | co::CONSOLE::ENABLE_PROCESSED_INPUT)
        })
        .map_err(io::Error::other)?;
    output.write_all(message.as_bytes())?;
    let result = line(visible, || async {
        let mut byte = [0];
        io::stdin().read_exact(&mut byte)?;
        Ok(byte[0])
    })
    .await;
    output.write_all(b"\r\n")?;
    guard.0.SetConsoleMode(original).map_err(io::Error::other)?;
    result
}

#[cfg(test)]
#[tokio::test]
async fn visible_console_line_leaves_hidden_prompt_intact() -> io::Result<()> {
    let mut bytes = b"folder\r\nquery\r".iter().copied();
    let mut next = || {
        std::future::ready(
            bytes
                .next()
                .ok_or_else(|| io::ErrorKind::UnexpectedEof.into()),
        )
    };
    assert_eq!(line(true, &mut next).await?.as_str(), "folder");
    assert_eq!(line(false, next).await?.as_str(), "query");
    Ok(())
}

pub(crate) fn display(text: &str) -> io::Result<()> {
    let path = if cfg!(windows) { "CONOUT$" } else { "/dev/tty" };
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)?
        .write_all(text.as_bytes())
}

pub(crate) fn interactive() -> bool {
    use std::io::IsTerminal;
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

/// Print the key before dispatch. An uncertain write must never be replayed automatically.
pub(crate) fn request_id() -> Result<String, crate::Error> {
    let id = crate::git::unique()?;
    show_request(&id)?;
    Ok(id)
}

pub(crate) fn show_request(id: &str) -> io::Result<()> {
    display(&ui_format!(
        "Request ID {}  Check before retrying.\r\n",
        "请求号 {}  重试前请先核对结果。\r\n",
        id
    ))
}
