//! Windows named pipe listener/client.

use std::io;
use std::time::Duration;

use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};

use super::IpcStream;

const PIPE_BUSY: i32 = 231;
const MAX_CONNECT_ATTEMPTS: usize = 50;

/// Windows named pipe listener (one pending pipe instance at a time).
pub struct PipeListener {
    pipe_name: String,
    pending: Option<NamedPipeServer>,
}

impl PipeListener {
    /// Create the first pipe instance, failing if another daemon already owns it.
    pub fn bind(pipe_name: &str) -> io::Result<Self> {
        let mut options = ServerOptions::new();
        options.first_pipe_instance(true);
        options.reject_remote_clients(true);
        let pending = options.create(pipe_name)?;
        Ok(Self {
            pipe_name: pipe_name.to_string(),
            pending: Some(pending),
        })
    }

    /// Wait for a client on the pending instance and prepare the next one.
    pub async fn accept(&mut self) -> io::Result<IpcStream> {
        let server = self
            .pending
            .take()
            .ok_or_else(|| io::Error::other("named pipe listener has no pending instance"))?;
        server.connect().await?;
        let mut options = ServerOptions::new();
        options.reject_remote_clients(true);
        self.pending = Some(options.create(&self.pipe_name)?);
        Ok(IpcStream::new(server))
    }
}

/// Connect to a daemon named pipe, retrying while all instances are busy.
pub async fn connect(pipe_name: &str) -> io::Result<IpcStream> {
    let options = ClientOptions::new();
    for attempt in 0..MAX_CONNECT_ATTEMPTS {
        match options.open(pipe_name) {
            Ok(client) => return Ok(IpcStream::new(client)),
            Err(err)
                if err.raw_os_error() == Some(PIPE_BUSY) && attempt + 1 < MAX_CONNECT_ATTEMPTS =>
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "named pipe remained busy",
    ))
}
