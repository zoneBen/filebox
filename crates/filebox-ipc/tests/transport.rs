#[cfg(windows)]
use std::sync::atomic::{AtomicU64, Ordering};

use filebox_ipc::codec::{decode_frame, read_frame, write_frame, MAX_FRAME_LEN};
use filebox_ipc::protocol::{RpcNotification, RpcRequest, RpcResponse};
use filebox_ipc::transport::{IpcEndpoint, IpcListener};
use filebox_ipc::IpcClient;
use serde_json::{json, Value};
use tokio::io::BufReader;
use tokio::io::{AsyncRead, AsyncWrite};

#[cfg(windows)]
static COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_endpoint() -> (tempfile::TempDir, IpcEndpoint) {
    let temp = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    let endpoint = IpcEndpoint::from_string(
        temp.path()
            .join("filebox-test.sock")
            .to_string_lossy()
            .into_owned(),
    );
    #[cfg(windows)]
    let (temp, endpoint) = {
        let _ = &temp;
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let name = format!(r"\\.\pipe\filebox-ipc-test-{}-{}", std::process::id(), id);
        (temp, IpcEndpoint::from_string(name))
    };
    (temp, endpoint)
}

async fn echo_connection<S>(stream: S)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (reader, mut writer) = tokio::io::split(stream);
    let mut reader = BufReader::new(reader);
    let frame = read_frame(&mut reader, MAX_FRAME_LEN)
        .await
        .unwrap()
        .unwrap();
    let request: RpcRequest = decode_frame(&frame).unwrap();
    let event = RpcNotification::new("event.toast", json!({"title": "hello"}));
    write_frame(&mut writer, &event, MAX_FRAME_LEN)
        .await
        .unwrap();
    let response = RpcResponse::ok(
        request.id,
        json!({"echo": request.params.unwrap_or(Value::Null)}),
    );
    write_frame(&mut writer, &response, MAX_FRAME_LEN)
        .await
        .unwrap();
}

#[tokio::test]
async fn transport_roundtrip_unix_socket_or_named_pipe() {
    let (_temp, endpoint) = unique_endpoint();
    let mut listener = IpcListener::bind(&endpoint).unwrap();
    let server = tokio::spawn(async move {
        let stream = listener.accept().await.unwrap();
        echo_connection(stream).await;
    });

    let mut client = IpcClient::connect(&endpoint).await.unwrap();
    let result: Value = client
        .call_with_params("test.echo", &json!({"hello": "world"}))
        .await
        .unwrap();
    assert_eq!(result, json!({"echo": {"hello": "world"}}));

    let events = client.take_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].method, "event.toast");
    assert_eq!(events[0].params["title"], "hello");
    server.await.unwrap();
}

#[tokio::test]
async fn second_listener_cannot_duplicate_endpoint() {
    let (_temp, endpoint) = unique_endpoint();
    let _first = IpcListener::bind(&endpoint).unwrap();
    let second = IpcListener::bind(&endpoint);
    // On Unix we remove the socket file and bind again; the daemon lock file
    // prevents duplicate daemons, while Windows named pipes enforce
    // first-instance exclusivity in the OS.
    #[cfg(windows)]
    assert!(second.is_err());
    #[cfg(unix)]
    assert!(second.is_ok());
}
