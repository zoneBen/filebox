//! Event broadcast bus for IPC subscribers.

use filebox_ipc::protocol::RpcNotification;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::broadcast;

/// Broadcasts server notifications (`event.*`) to all connected clients.
#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<RpcNotification>,
}

impl EventBus {
    /// Create a bus with the given per-subscriber buffer capacity.
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity.max(1));
        Self { tx }
    }

    /// Subscribe to future notifications.
    pub fn subscribe(&self) -> broadcast::Receiver<RpcNotification> {
        self.tx.subscribe()
    }

    /// Publish a typed event payload under `method`.
    pub fn publish<T: Serialize>(&self, method: &str, payload: &T) {
        let params = match serde_json::to_value(payload) {
            Ok(value) => value,
            Err(_) => Value::Null,
        };
        let _ = self.tx.send(RpcNotification::new(method, params));
    }

    /// Number of currently connected subscribers.
    pub fn subscriber_count(&self) -> usize {
        self.tx.receiver_count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use filebox_ipc::events::{ToastEvent, EVENT_TOAST};

    #[tokio::test]
    async fn publishes_typed_events_to_subscribers() {
        let bus = EventBus::new(8);
        assert_eq!(bus.subscriber_count(), 0);
        let mut rx = bus.subscribe();
        assert_eq!(bus.subscriber_count(), 1);

        bus.publish(
            EVENT_TOAST,
            &ToastEvent {
                level: "info".into(),
                title: "Hello".into(),
                message: "World".into(),
            },
        );
        let notification = rx.recv().await.unwrap();
        assert_eq!(notification.method, EVENT_TOAST);
        assert_eq!(notification.params["title"], "Hello");
    }
}
