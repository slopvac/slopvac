//! Standard input and output as a [`lsp_server::Connection`], with bounded framing.
//!
//! This replaces `Connection::stdio()`, whose reader allocates the `Content-Length` a
//! client claims. The threads end as the `lsp-server` ones do: the reader stops after it
//! reads an `exit` notification or fails on a frame, and the writer stops when the
//! connection's sender drops.

use std::io::{self, BufReader};
use std::thread::JoinHandle;

use crossbeam_channel::bounded;
use lsp_server::{Connection, Message};

use crate::frame::{FrameError, read_message};

/// The reader and writer threads of a stdio [`Connection`].
pub(crate) struct IoThreads {
    reader: JoinHandle<Result<(), FrameError>>,
    writer: JoinHandle<io::Result<()>>,
}

impl IoThreads {
    /// Wait for both threads. The detail names an error kind only, because a frame error
    /// must not quote client text, and a frame error maps to [`FrameError::io_kind`].
    pub(crate) fn join(self) -> Result<(), String> {
        self.reader
            .join()
            .map_err(|_| "reader thread failed".to_owned())?
            .map_err(|e| e.io_kind().to_string())?;
        self.writer
            .join()
            .map_err(|_| "writer thread failed".to_owned())?
            .map_err(|e| e.kind().to_string())
    }
}

/// A connection on standard input and output, and the threads that serve it.
pub(crate) fn stdio() -> io::Result<(Connection, IoThreads)> {
    let (writer_sender, writer_receiver) = bounded::<Message>(0);
    let writer = std::thread::Builder::new()
        .name("slopvac-lsp-stdout".to_owned())
        .spawn(move || {
            let mut stdout = io::stdout().lock();
            writer_receiver
                .into_iter()
                .try_for_each(|message| message.write(&mut stdout))
        })?;
    let (reader_sender, reader_receiver) = bounded::<Message>(0);
    let reader = std::thread::Builder::new()
        .name("slopvac-lsp-stdin".to_owned())
        .spawn(move || {
            let mut stdin = BufReader::new(io::stdin().lock());
            while let Some(message) = read_message(&mut stdin)? {
                let is_exit = matches!(&message, Message::Notification(n) if n.method == "exit");
                if reader_sender.send(message).is_err() {
                    // The server stopped listening.
                    return Ok(());
                }
                if is_exit {
                    break;
                }
            }
            Ok(())
        })?;
    Ok((
        Connection {
            sender: writer_sender,
            receiver: reader_receiver,
        },
        IoThreads { reader, writer },
    ))
}
