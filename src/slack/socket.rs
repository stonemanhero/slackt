use crate::config::sanitize_single_line;
use crate::slack::client::{parse_message, SlackClient};
use crate::slack::{ApiEvent, SocketState, TrafficCounters};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message as WsMessage;

/// Runs a persistent Slack Socket Mode WebSocket connection with automatic
/// reconnection, envelope acknowledgment, and graceful cancellation.
pub async fn run_socket_mode(
    client: SlackClient,
    app_token: String,
    evt_tx: mpsc::UnboundedSender<ApiEvent>,
    mut cancel_rx: watch::Receiver<bool>,
    traffic: Arc<TrafficCounters>,
) {
    let mut backoff_secs = 2u64;

    loop {
        if *cancel_rx.borrow() {
            break;
        }

        let _ = evt_tx.send(ApiEvent::SocketState(SocketState::Connecting));

        let wss_url = match client.open_socket_connection(&app_token).await {
            Ok(url) => url,
            Err(e) => {
                let _ = evt_tx.send(ApiEvent::SocketState(SocketState::Off));
                let _ = evt_tx.send(ApiEvent::Error(format!(
                    "Socket Mode unavailable (using polling): {e}"
                )));
                if wait_or_cancel(&mut cancel_rx, Duration::from_secs(backoff_secs)).await {
                    break;
                }
                backoff_secs = (backoff_secs * 2).min(30);
                continue;
            }
        };

        let ws_stream = match tokio_tungstenite::connect_async(&wss_url).await {
            Ok((stream, _)) => stream,
            Err(e) => {
                let _ = evt_tx.send(ApiEvent::SocketState(SocketState::Off));
                let _ = evt_tx.send(ApiEvent::Error(format!(
                    "Socket Mode connect error: {e}"
                )));
                if wait_or_cancel(&mut cancel_rx, Duration::from_secs(backoff_secs)).await {
                    break;
                }
                backoff_secs = (backoff_secs * 2).min(30);
                continue;
            }
        };

        let (mut write, mut read) = ws_stream.split();
        let mut clean_disconnect = false;

        loop {
            tokio::select! {
                _ = cancel_rx.changed() => {
                    if *cancel_rx.borrow() {
                        let _ = write.close().await;
                        let _ = evt_tx.send(ApiEvent::SocketState(SocketState::Off));
                        return;
                    }
                }
                frame = read.next() => {
                    match frame {
                        Some(Ok(WsMessage::Text(text))) => {
                            traffic.add_in(text.len() as u64);
                            let Ok(json) = serde_json::from_str::<Value>(&text) else {
                                continue;
                            };

                            // Acknowledge every Socket Mode envelope immediately
                            if let Some(env_id) = json["envelope_id"].as_str() {
                                let ack = serde_json::json!({ "envelope_id": env_id }).to_string();
                                traffic.add_out(ack.len() as u64);
                                let _ = write.send(WsMessage::Text(ack.into())).await;
                            }

                            match json["type"].as_str().unwrap_or("") {
                                "hello" => {
                                    backoff_secs = 2;
                                    let _ = evt_tx.send(ApiEvent::SocketState(SocketState::Connected));
                                }
                                "disconnect" => {
                                    // Slack periodically rotates Socket Mode connections
                                    clean_disconnect = true;
                                    break;
                                }
                                "events_api" => {
                                    handle_events_api(&json["payload"]["event"], &evt_tx);
                                }
                                _ => {}
                            }
                        }
                        Some(Ok(WsMessage::Ping(data))) => {
                            let _ = write.send(WsMessage::Pong(data)).await;
                        }
                        Some(Ok(WsMessage::Close(_))) | None => {
                            break;
                        }
                        Some(Err(_)) => {
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }

        let _ = evt_tx.send(ApiEvent::SocketState(SocketState::Connecting));
        let delay = if clean_disconnect {
            Duration::from_secs(1)
        } else {
            let d = Duration::from_secs(backoff_secs);
            backoff_secs = (backoff_secs * 2).min(30);
            d
        };
        if wait_or_cancel(&mut cancel_rx, delay).await {
            break;
        }
    }

    let _ = evt_tx.send(ApiEvent::SocketState(SocketState::Off));
}

async fn wait_or_cancel(cancel_rx: &mut watch::Receiver<bool>, dur: Duration) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(dur) => *cancel_rx.borrow(),
        _ = cancel_rx.changed() => *cancel_rx.borrow(),
    }
}

fn handle_events_api(event: &Value, evt_tx: &mpsc::UnboundedSender<ApiEvent>) {
    let ev_type = event["type"].as_str().unwrap_or("");
    match ev_type {
        "message" => {
            let Some(channel_id) = event["channel"].as_str() else {
                return;
            };
            let subtype = event["subtype"].as_str();
            match subtype {
                None
                | Some("bot_message")
                | Some("file_share")
                | Some("me_message")
                | Some("thread_broadcast") => {
                    if let Some(message) = parse_message(event) {
                        let _ = evt_tx.send(ApiEvent::LiveMessage {
                            channel_id: channel_id.to_string(),
                            message,
                        });
                    }
                }
                Some("message_changed") => {
                    if let Some(message) = parse_message(&event["message"]) {
                        let _ = evt_tx.send(ApiEvent::LiveMessage {
                            channel_id: channel_id.to_string(),
                            message,
                        });
                    }
                }
                Some("message_deleted") => {
                    if let Some(ts) = event["deleted_ts"].as_str() {
                        let _ = evt_tx.send(ApiEvent::MessageDeleted {
                            channel_id: channel_id.to_string(),
                            ts: ts.to_string(),
                        });
                    }
                }
                _ => {}
            }
        }
        "reaction_added" => {
            let item = &event["item"];
            if item["type"].as_str() == Some("message") {
                if let (Some(ch), Some(ts), Some(name)) = (
                    item["channel"].as_str(),
                    item["ts"].as_str(),
                    event["reaction"].as_str(),
                ) {
                    let _ = evt_tx.send(ApiEvent::LiveReaction {
                        channel_id: ch.to_string(),
                        ts: ts.to_string(),
                        name: sanitize_single_line(name),
                    });
                }
            }
        }
        _ => {}
    }
}
