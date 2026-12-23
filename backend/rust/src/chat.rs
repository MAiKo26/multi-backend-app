use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::{RwLock, broadcast};

/// A chat message fanned out to room subscribers. `origin` lets the sender's own socket skip
/// its message (the frontend already appends locally), matching Express/Go behaviour.
#[derive(Debug, Clone)]
pub struct BroadcastMessage {
    pub origin: u64,
    pub payload: String,
}

/// In-memory registry of active chat rooms, each backed by a Tokio broadcast channel.
#[derive(Clone, Default)]
pub struct ChatHub {
    rooms: Arc<RwLock<HashMap<String, broadcast::Sender<BroadcastMessage>>>>,
}

impl ChatHub {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn subscribe(&self, room_id: &str) -> broadcast::Receiver<BroadcastMessage> {
        let mut rooms = self.rooms.write().await;
        let sender = rooms
            .entry(room_id.to_string())
            .or_insert_with(|| broadcast::channel(256).0);
        sender.subscribe()
    }

    pub async fn publish(&self, room_id: &str, message: BroadcastMessage) {
        let rooms = self.rooms.read().await;
        if let Some(sender) = rooms.get(room_id) {
            // No receivers is fine; the message is already persisted in PostgreSQL.
            let _ = sender.send(message);
        }
    }

    /// Drop a room's channel once the last subscriber has gone away.
    pub async fn cleanup_room(&self, room_id: &str) {
        let mut rooms = self.rooms.write().await;
        if let Some(sender) = rooms.get(room_id)
            && sender.receiver_count() == 0
        {
            rooms.remove(room_id);
        }
    }
}
