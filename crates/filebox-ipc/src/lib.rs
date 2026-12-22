//! FileBox local IPC: JSON-RPC 2.0-style protocol, bounded NDJSON codec,
//! typed methods/events, Unix socket / Windows named pipe transport and client.

pub mod client;
pub mod codec;
pub mod events;
pub mod methods;
pub mod protocol;
pub mod transport;

pub use client::{ClientError, IpcClient};
pub use codec::{decode_frame, encode_frame, read_frame, write_frame, CodecError, MAX_FRAME_LEN};
pub use protocol::{
    parse_message, ParsedMessage, ProtocolError, RpcError, RpcNotification, RpcRequest, RpcResponse,
};
pub use transport::{IpcEndpoint, IpcListener, IpcStream};
