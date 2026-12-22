//! Local IPC transport: Unix domain sockets and Windows named pipes.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use filebox_core::config::AppPaths;
#[cfg(windows)]
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

#[cfg(windows)]
pub mod pipe;
#[cfg(unix)]
pub mod uds;

/// Endpoint identifying the daemon's local IPC stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpcEndpoint(String);

impl IpcEndpoint {
    /// Default endpoint for the given application paths.
    pub fn default_for_paths(paths: &AppPaths) -> Self {
        #[cfg(unix)]
        {
            let path = paths.run_dir().join("fileboxd.sock");
            Self(path.to_string_lossy().into_owned())
        }
        #[cfg(windows)]
        {
            let _ = paths;
            Self(default_pipe_name())
        }
    }

    /// Use an explicit endpoint string (socket path or named pipe name).
    pub fn from_string(endpoint: impl Into<String>) -> Self {
        Self(endpoint.into())
    }

    /// Endpoint string as passed to the OS.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for IpcEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(windows)]
fn default_pipe_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".to_string());
    let domain = std::env::var("USERDOMAIN").unwrap_or_default();
    let mut hasher = Sha256::new();
    hasher.update(domain.as_bytes());
    hasher.update(b"\\");
    hasher.update(user.as_bytes());
    let digest = hasher.finalize();
    let mut suffix = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut suffix, "{byte:02x}");
    }
    format!(r"\\.\pipe\filebox-daemon-{suffix}")
}

/// Object-safe duplex stream trait used to erase platform-specific stream types.
pub trait Duplex: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Duplex for T {}

/// Platform-independent local IPC stream.
pub struct IpcStream {
    inner: Box<dyn Duplex>,
}

impl IpcStream {
    /// Wrap a platform stream.
    pub fn new<S>(stream: S) -> Self
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        Self {
            inner: Box::new(stream),
        }
    }
}

impl AsyncRead for IpcStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for IpcStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut *self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.inner).poll_shutdown(cx)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut *self.inner).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }
}

/// Local IPC listener for either Unix sockets or Windows named pipes.
pub struct IpcListener {
    #[cfg(unix)]
    inner: uds::UdsListener,
    #[cfg(windows)]
    inner: pipe::PipeListener,
    endpoint: IpcEndpoint,
}

impl IpcListener {
    /// Bind a listener to `endpoint`.
    pub fn bind(endpoint: &IpcEndpoint) -> io::Result<Self> {
        #[cfg(unix)]
        let inner = uds::UdsListener::bind(std::path::Path::new(endpoint.as_str()))?;
        #[cfg(windows)]
        let inner = pipe::PipeListener::bind(endpoint.as_str())?;
        Ok(Self {
            inner,
            endpoint: endpoint.clone(),
        })
    }

    /// Endpoint this listener is bound to.
    pub fn endpoint(&self) -> &IpcEndpoint {
        &self.endpoint
    }

    /// Wait for the next client connection.
    pub async fn accept(&mut self) -> io::Result<IpcStream> {
        self.inner.accept().await
    }
}

/// Connect to the daemon at `endpoint`.
pub async fn connect_stream(endpoint: &IpcEndpoint) -> io::Result<IpcStream> {
    #[cfg(unix)]
    {
        let stream = tokio::net::UnixStream::connect(endpoint.as_str()).await?;
        Ok(IpcStream::new(stream))
    }
    #[cfg(windows)]
    {
        pipe::connect(endpoint.as_str()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_default_and_override() {
        let paths = AppPaths::with_root("/tmp/filebox-test-home");
        let endpoint = IpcEndpoint::default_for_paths(&paths);
        #[cfg(unix)]
        assert!(endpoint.as_str().ends_with("fileboxd.sock"));
        #[cfg(windows)]
        assert!(endpoint.as_str().starts_with(r"\\.\pipe\filebox-daemon-"));
        assert_eq!(IpcEndpoint::from_string("custom").as_str(), "custom");
        assert_eq!(endpoint.to_string(), endpoint.as_str());
    }
}
