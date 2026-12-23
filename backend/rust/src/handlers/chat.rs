use std::sync::atomic::{AtomicU64, Ordering};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::response::Response;
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use tokio::sync::broadcast;

use crate::auth::AuthUser;
use crate::chat::BroadcastMessage;
use crate::error::AppError;
use crate::models::{ChatMessage, ChatMessageInput};
use crate::state::AppState;

static NEXT_CONNECTION_ID: AtomicU64 = AtomicU64::new(1);

/// `GET /chat/history/:roomId` — chronological message history for a room.
pub async fn get_history_messages(
    State(state): State<AppState>,
    Path(room_id): Path<String>,
    _user: AuthUser,
) -> Result<axum::Json<Vec<ChatMessage>>, AppError> {
    let messages = sqlx::query_as::<_, ChatMessage>(
        "SELECT message_id AS id, room_id, sender_id, content, created_at, read_by \
         FROM chat_messages WHERE room_id = $1 ORDER BY created_at ASC, message_id ASC",
    )
    .bind(&room_id)
    .fetch_all(&state.pool)
    .await?;
    Ok(axum::Json(messages))
}

/// `WS /chat` and `WS /chat/` — general room.
pub async fn chat_general(ws: WebSocketUpgrade, State(state): State<AppState>) -> Response {
    ws.on_upgrade(move |socket| handle_socket(socket, state, "general".to_string()))
}

/// `WS /chat/:roomId` — private room.
pub async fn chat_room(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    Path(room_id): Path<String>,
) -> Response {
    let room_id = if room_id.trim().is_empty() {
        "general".to_string()
    } else {
        room_id
    };
    ws.on_upgrade(move |socket| handle_socket(socket, state, room_id))
}

async fn initialize_room(pool: &PgPool, room_id: &str) {
    if let Err(error) =
        sqlx::query("INSERT INTO chat_rooms (room_id) VALUES ($1) ON CONFLICT DO NOTHING")
            .bind(room_id)
            .execute(pool)
            .await
    {
        tracing::error!(%error, room_id, "Failed to initialize chat room");
    }
}

async fn persist_message(pool: &PgPool, room_id: &str, message: &ChatMessageInput) {
    let created_at = message
        .created_at
        .as_deref()
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map(|value| value.with_timezone(&Utc).naive_utc())
        .unwrap_or_else(|| Utc::now().naive_utc());

    if let Err(error) = sqlx::query(
        "INSERT INTO chat_messages (room_id, sender_id, content, created_at) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(room_id)
    .bind(&message.sender_id)
    .bind(&message.content)
    .bind(created_at)
    .execute(pool)
    .await
    {
        tracing::error!(%error, room_id, "Failed to persist chat message");
    }
}

async fn handle_socket(socket: WebSocket, state: AppState, room_id: String) {
    use futures_util::{SinkExt, StreamExt};

    initialize_room(&state.pool, &room_id).await;

    let connection_id = NEXT_CONNECTION_ID.fetch_add(1, Ordering::Relaxed);
    let mut broadcast_rx = state.chat.subscribe(&room_id).await;
    let (mut sender, mut receiver) = socket.split();

    loop {
        tokio::select! {
            incoming = receiver.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        let payload = text.to_string();
                        match serde_json::from_str::<ChatMessageInput>(&payload) {
                            Ok(message) => {
                                persist_message(&state.pool, &room_id, &message).await;
                                // Broadcast the original JSON to other clients, matching
                                // Express/Go (the sender already appended it locally).
                                state
                                    .chat
                                    .publish(
                                        &room_id,
                                        BroadcastMessage {
                                            origin: connection_id,
                                            payload,
                                        },
                                    )
                                    .await;
                            }
                            Err(error) => {
                                tracing::warn!(%error, room_id, "Ignoring invalid chat message");
                            }
                        }
                    }
                    Some(Ok(Message::Ping(data))) => {
                        if sender.send(Message::Pong(data)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(_)) => {}
                    Some(Err(error)) => {
                        tracing::debug!(%error, room_id, "Chat WebSocket error");
                        break;
                    }
                }
            }
            broadcast = broadcast_rx.recv() => {
                match broadcast {
                    Ok(message) if message.origin != connection_id => {
                        if sender
                            .send(Message::Text(message.payload.into()))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(skipped, room_id, "Chat client lagged behind broadcast");
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }

    state.chat.cleanup_room(&room_id).await;
}
