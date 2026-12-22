//! Bounded NDJSON framing for local IPC.

use serde::de::DeserializeOwned;
use serde::Serialize;
use thiserror::Error;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

/// Maximum frame payload size (1 MiB).
pub const MAX_FRAME_LEN: usize = 1024 * 1024;

/// Errors from framing or JSON (de)serialization.
#[derive(Debug, Error)]
pub enum CodecError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("frame exceeds maximum size of {MAX_FRAME_LEN} bytes")]
    FrameTooLarge,
    #[error("empty frame")]
    EmptyFrame,
    #[error("connection closed in the middle of a frame")]
    IncompleteFrame,
}

/// Read one newline-delimited frame (without the trailing `\n` / `\r\n`).
///
/// Returns `Ok(None)` on clean EOF at a frame boundary.
pub async fn read_frame<R>(reader: &mut R, max_len: usize) -> Result<Option<Vec<u8>>, CodecError>
where
    R: AsyncBufRead + Unpin,
{
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            return Err(CodecError::IncompleteFrame);
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            if buf.len().saturating_add(pos) > max_len {
                return Err(CodecError::FrameTooLarge);
            }
            buf.extend_from_slice(&available[..pos]);
            reader.consume(pos + 1);
            if buf.ends_with(b"\r") {
                buf.pop();
            }
            return Ok(Some(buf));
        }
        let len = available.len();
        if buf.len().saturating_add(len) > max_len {
            return Err(CodecError::FrameTooLarge);
        }
        buf.extend_from_slice(available);
        reader.consume(len);
    }
}

/// Serialize `value` as a single NDJSON line and write it.
pub async fn write_frame<W, T>(writer: &mut W, value: &T, max_len: usize) -> Result<(), CodecError>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let mut bytes = serde_json::to_vec(value)?;
    if bytes.len() > max_len {
        return Err(CodecError::FrameTooLarge);
    }
    bytes.push(b'\n');
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

/// Decode one frame's bytes as JSON into `T`.
pub fn decode_frame<T: DeserializeOwned>(frame: &[u8]) -> Result<T, CodecError> {
    if frame.is_empty() {
        return Err(CodecError::EmptyFrame);
    }
    serde_json::from_slice(frame).map_err(CodecError::from)
}

/// Encode `value` into a single NDJSON frame without writing it.
pub fn encode_frame<T: Serialize>(value: &T, max_len: usize) -> Result<Vec<u8>, CodecError> {
    let mut bytes = serde_json::to_vec(value)?;
    if bytes.len() > max_len {
        return Err(CodecError::FrameTooLarge);
    }
    bytes.push(b'\n');
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use tokio::io::{duplex, BufReader};

    #[tokio::test]
    async fn frame_roundtrip_and_crlf() {
        let (mut client, server) = duplex(1024);
        let reader_task = tokio::spawn(async move {
            let mut reader = BufReader::new(server);
            let first = read_frame(&mut reader, 1024).await.unwrap().unwrap();
            let second = read_frame(&mut reader, 1024).await.unwrap().unwrap();
            let third = read_frame(&mut reader, 1024).await.unwrap();
            (first, second, third)
        });

        write_frame(&mut client, &json!({"id": 1}), 1024)
            .await
            .unwrap();
        client.write_all(b"{\"id\":2}\r\n").await.unwrap();
        client.shutdown().await.unwrap();

        let (first, second, third) = reader_task.await.unwrap();
        assert_eq!(decode_frame::<Value>(&first).unwrap(), json!({"id": 1}));
        assert_eq!(decode_frame::<Value>(&second).unwrap(), json!({"id": 2}));
        assert!(third.is_none());
    }

    #[tokio::test]
    async fn oversized_frame_is_rejected_on_read_and_write() {
        let (mut client, server) = duplex(4096);
        let reader_task = tokio::spawn(async move {
            let mut reader = BufReader::new(server);
            read_frame(&mut reader, 16).await
        });
        // 32-byte frame exceeds limit.
        client
            .write_all(b"{\"data\":\"012345678901234567890123456789\"}\n")
            .await
            .unwrap();
        let result = reader_task.await.unwrap();
        assert!(matches!(result, Err(CodecError::FrameTooLarge)));

        let (mut sink, _server) = duplex(128);
        let result = write_frame(&mut sink, &json!({"data": "1234567890"}), 8).await;
        assert!(matches!(result, Err(CodecError::FrameTooLarge)));
    }

    #[tokio::test]
    async fn incomplete_frame_and_empty_decode() {
        let (mut client, server) = duplex(128);
        let reader_task = tokio::spawn(async move {
            let mut reader = BufReader::new(server);
            read_frame(&mut reader, 128).await
        });
        client.write_all(b"{\"partial\":true").await.unwrap();
        client.shutdown().await.unwrap();
        let result = reader_task.await.unwrap();
        assert!(matches!(result, Err(CodecError::IncompleteFrame)));

        assert!(matches!(
            decode_frame::<Value>(b""),
            Err(CodecError::EmptyFrame)
        ));
        assert!(matches!(
            decode_frame::<Value>(b"{bad"),
            Err(CodecError::Json(_))
        ));
    }

    #[test]
    fn encode_frame_appends_newline_and_checks_limit() {
        let frame = encode_frame(&json!({"ok": true}), 100).unwrap();
        assert_eq!(frame.last(), Some(&b'\n'));
        assert!(encode_frame(&json!({"ok": true}), 2).is_err());
    }
}
