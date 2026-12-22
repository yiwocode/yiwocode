//! Offline password confirmation with bounded input and no echo.

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use crate::application::{AdminError, AdminResult};
use crate::domain::{IdentityError, Password};
use std::io::{self, IsTerminal};
use zeroize::Zeroizing;

pub(crate) fn require_terminal() -> AdminResult<()> {
    if !io::stdin().is_terminal() {
        return Err(AdminError::Terminal);
    }
    Ok(())
}

pub(crate) async fn read_password() -> AdminResult<Password> {
    read(false).await
}

pub(crate) async fn read_guided() -> AdminResult<Password> {
    loop {
        match read(true).await {
            Err(AdminError::Identity(err)) => eprintln!("{err}"),
            result => return result,
        }
    }
}

async fn read(guided: bool) -> AdminResult<Password> {
    #[cfg(unix)]
    let result = unix::prompt(guided).await;
    #[cfg(windows)]
    let result = tokio::task::spawn_blocking(move || {
        tokio::runtime::Handle::current().block_on(windows::prompt(guided))
    })
    .await
    .map_err(|e| AdminError::Input(Box::new(e)))?;
    Ok(result.map_err(|e| AdminError::Input(Box::new(e)))??)
}

// Keep the full UTF-8 input, including unsupported controls, until validation.
// Only line endings, explicit cancellation and backspace are editing keys.
async fn line<F, Fut>(mut next: F, guided: bool) -> io::Result<Zeroizing<String>>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = io::Result<u8>>,
{
    const LIMIT: usize = 128 * 4;
    let mut overflow = false;
    let mut bytes = Zeroizing::new(Vec::with_capacity(LIMIT));
    loop {
        match next().await? {
            b'\n' | b'\r' => break,
            3 | 4 => return Err(io::ErrorKind::Interrupted.into()),
            _ if overflow => continue,
            8 | 127 => {
                while let Some(byte) = bytes.pop() {
                    if byte & 0xc0 != 0x80 {
                        break;
                    }
                }
            }
            byte if bytes.len() < LIMIT => bytes.push(byte),
            _ if guided => overflow = true,
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
    }
    if overflow {
        // A control character is always invalid, including in the confirmation.
        return Ok(Zeroizing::new(String::from("\0")));
    }
    let text =
        std::str::from_utf8(&bytes).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    Ok(Zeroizing::new(text.to_owned()))
}

type Confirmation = Result<Password, IdentityError>;
