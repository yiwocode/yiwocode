//! Disable console line processing before displaying either prompt.

use super::{Confirmation, Password, line};
use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use winsafe::{HSTD, co};

struct Console {
    input: HSTD,
    original: co::CONSOLE,
}

impl Console {
    fn open() -> io::Result<Self> {
        // The standard handle belongs to the process, not this guard.
        let input = HSTD::GetStdHandle(co::STD_HANDLE::INPUT)
            .map_err(io::Error::other)?
            .leak();
        let original = input.GetConsoleMode().map_err(io::Error::other)?;
        let raw = original
            & !(co::CONSOLE::ENABLE_ECHO_INPUT
                | co::CONSOLE::ENABLE_LINE_INPUT
                | co::CONSOLE::ENABLE_PROCESSED_INPUT);
        input.SetConsoleMode(raw).map_err(io::Error::other)?;
        Ok(Self { input, original })
    }

    fn restore(&self) -> io::Result<()> {
        self.input
            .SetConsoleMode(self.original)
            .map_err(io::Error::other)
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

pub(super) async fn prompt(guided: bool) -> io::Result<Confirmation> {
    let mut output = OpenOptions::new().write(true).open("CONOUT$")?;
    let console = Console::open()?;
    let next = || async {
        let mut byte = [0];
        io::stdin().read_exact(&mut byte)?;
        Ok(byte[0])
    };
    output.write_all(b"New admin password: ")?;
    let first = line(next, guided).await?;
    if guided && let Err(error) = Password::validate(first.clone()) {
        writeln!(output, "\r")?;
        return Ok(Err(error));
    }
    output.write_all(b"\r\nConfirm password: ")?;
    let second = line(next, guided).await?;
    output.write_all(b"\r\n")?;
    console.restore()?;
    Ok(Password::confirmed(first, second))
}
