//! Unix input for the single-threaded workbench. A disconnected PTY can
//! leave the terminal library polling EOF inside a single nonblocking call.
//! Keep that call off the thread responsible for restoration and drafts.
use crossterm::event::{self, Event};
use std::{
    cell::RefCell,
    io::{self, IsTerminal},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::Duration,
};

thread_local! {
    static INPUT: RefCell<Option<Reader>> = const { RefCell::new(None) };
}

struct Reader {
    request: mpsc::SyncSender<Duration>,
    response: mpsc::Receiver<io::Result<Option<Event>>>,
    pending: Option<Event>,
}

// The helper only reads on demand. In particular it cannot race protected
// prompts or consume input during a network operation.
pub(super) struct Guard(Option<thread::JoinHandle<()>>);

pub(super) fn open() -> io::Result<Guard> {
    let (request, requests) = mpsc::sync_channel(1);
    let (reply, response) = mpsc::sync_channel(1);
    let worker = thread::Builder::new()
        .name("terminal-input".into())
        .spawn(move || {
            while let Ok(timeout) = requests.recv() {
                let result =
                    event::poll(timeout).and_then(|ready| ready.then(event::read).transpose());
                if reply.send(result).is_err() {
                    break;
                }
            }
        })?;
    INPUT.set(Some(Reader {
        request,
        response,
        pending: None,
    }));
    Ok(Guard(Some(worker)))
}

impl Drop for Guard {
    fn drop(&mut self) {
        INPUT.take();
        // After a hangup the reader may be stuck inside poll. The CLI exits
        // after cleanup. Never wait for a disconnected device to produce input.
        if io::stdin().is_terminal()
            && let Some(worker) = self.0.take()
        {
            let _ = worker.join();
        }
    }
}

fn connected() -> io::Result<()> {
    if io::stdin().is_terminal() {
        Ok(())
    } else {
        Err(io::ErrorKind::Interrupted.into())
    }
}

pub(super) fn poll(timeout: Duration) -> io::Result<bool> {
    connected()?;
    INPUT.with_borrow_mut(|slot| {
        let reader = slot.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        if reader.pending.is_some() {
            return Ok(true);
        }
        reader
            .request
            .send(timeout)
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        loop {
            match reader.response.recv_timeout(Duration::from_millis(50)) {
                Ok(result) => {
                    connected()?;
                    reader.pending = result?;
                    return Ok(reader.pending.is_some());
                }
                Err(RecvTimeoutError::Timeout) => connected()?,
                Err(RecvTimeoutError::Disconnected) => return Err(io::ErrorKind::BrokenPipe.into()),
            }
        }
    })
}

pub(super) fn read() -> io::Result<Event> {
    connected()?;
    INPUT.with_borrow_mut(|slot| {
        slot.as_mut()
            .and_then(|reader| reader.pending.take())
            .ok_or(io::ErrorKind::WouldBlock.into())
    })
}
