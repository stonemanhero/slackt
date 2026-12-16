pub mod client;
pub mod models;
pub mod socket;

use crate::config::AuthConfig;
use client::SlackClient;
use models::{Channel, Message, SearchHit, User, WorkspaceInfo};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use tokio::sync::{mpsc, watch, Semaphore};

#[derive(Debug, Default)]
pub struct TrafficCounters {
    bytes_in: AtomicU64,
    bytes_out: AtomicU64,
}

impl TrafficCounters {
    pub fn add_in(&self, n: u64) {
        self.bytes_in.fetch_add(n, Ordering::Relaxed);
    }

    pub fn add_out(&self, n: u64) {
        self.bytes_out.fetch_add(n, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> (u64, u64) {
        (
            self.bytes_in.load(Ordering::Relaxed),
            self.bytes_out.load(Ordering::Relaxed),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocketState {
    Off,
    Connecting,
    Connected,
}

#[derive(Debug, Clone)]
pub enum ApiCommand {
    Connect(AuthConfig),
    RefreshChannels,
    SyncUnreads {
        channel_ids: Vec<String>,
        self_user_id: Option<String>,
    },
    SyncPresence {
        user_ids: Vec<String>,
    },
    LoadHistory {
        channel_id: String,
        silent: bool,
    },
    LoadOlderHistory {
        channel_id: String,
        before_ts: String,
    },
    LoadReplies {
        channel_id: String,
        thread_ts: String,
        silent: bool,
    },
    SendMessage {
        channel_id: String,
        text: String,
        thread_ts: Option<String>,
    },
    UpdateMessage {
        channel_id: String,
        ts: String,
        text: String,
    },
    DeleteMessage {
        channel_id: String,
        ts: String,
    },
    SearchMessages {
        query: String,
    },
    AddReaction {
        channel_id: String,
        ts: String,
        name: String,
    },
    MarkRead {
        channel_id: String,
        ts: String,
    },
    DownloadFile {
        url: String,
        dest: PathBuf,
        open_after: bool,
    },
    UploadFile {
        channel_id: String,
        path: PathBuf,
        comment: Option<String>,
        thread_ts: Option<String>,
    },
    Shutdown,
}

#[derive(Debug, Clone)]
pub enum ApiEvent {
    Connecting,
    Connected {
        workspace: WorkspaceInfo,
        mode_label: String,
    },
    UsersLoaded(HashMap<String, User>),
    ChannelsLoaded(Vec<Channel>),
    ChannelUnreadUpdated {
        channel_id: String,
        unread_count: usize,
    },
    UnreadsBatchUpdated(HashMap<String, usize>),
    PresenceUpdated {
        user_id: String,
        online: bool,
    },
    HistoryLoaded {
        channel_id: String,
        messages: Vec<Message>,
        has_more: bool,
        silent: bool,
    },
    OlderHistoryLoaded {
        channel_id: String,
        messages: Vec<Message>,
        has_more: bool,
    },
    RepliesLoaded {
        channel_id: String,
        thread_ts: String,
        messages: Vec<Message>,
    },
    MessageSent {
        channel_id: String,
        thread_ts: Option<String>,
        message: Message,
    },
    MessageUpdated {
        channel_id: String,
        message: Message,
    },
    MessageDeleted {
        channel_id: String,
        ts: String,
    },
    SearchResults {
        query: String,
        hits: Vec<SearchHit>,
    },
    ReactionAdded {
        channel_id: String,
        name: String,
    },
    SocketState(SocketState),
    LiveMessage {
        channel_id: String,
        message: Message,
    },
    LiveReaction {
        channel_id: String,
        ts: String,
        name: String,
    },
    FileDownloaded {
        path: PathBuf,
        open_after: bool,
    },
    FileUploaded {
        channel_id: String,
        thread_ts: Option<String>,
        filename: String,
    },
    Error(String),
}

pub struct SlackBridge {
    cmd_tx: mpsc::UnboundedSender<ApiCommand>,
    evt_rx: mpsc::UnboundedReceiver<ApiEvent>,
    pub traffic: Arc<TrafficCounters>,
    _handle: Option<thread::JoinHandle<()>>,
}

impl SlackBridge {
    pub fn spawn() -> Self {
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<ApiCommand>();
        let (evt_tx, evt_rx) = mpsc::unbounded_channel::<ApiEvent>();
        let traffic = Arc::new(TrafficCounters::default());
        let worker_traffic = Arc::clone(&traffic);

        let handle = thread::spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = evt_tx.send(ApiEvent::Error(format!("Async runtime error: {e}")));
                    return;
                }
            };

            rt.block_on(async move {
                let mut active_client: Option<SlackClient> = None;
                let mut socket_cancel: Option<watch::Sender<bool>> = None;
                let mut unread_cancel: Option<watch::Sender<bool>> = None;
                let mut presence_cancel: Option<watch::Sender<bool>> = None;

                while let Some(cmd) = cmd_rx.recv().await {
                    match cmd {
                        ApiCommand::Shutdown => {
                            if let Some(cancel) = socket_cancel.take() {
                                let _ = cancel.send(true);
                            }
                            if let Some(cancel) = unread_cancel.take() {
                                let _ = cancel.send(true);
                            }
                            if let Some(cancel) = presence_cancel.take() {
                                let _ = cancel.send(true);
                            }
                            break;
                        }
                        ApiCommand::Connect(auth) => {
                            if let Some(cancel) = socket_cancel.take() {
                                let _ = cancel.send(true);
                            }
                            if let Some(cancel) = unread_cancel.take() {
                                let _ = cancel.send(true);
                            }
                            if let Some(cancel) = presence_cancel.take() {
                                let _ = cancel.send(true);
                            }
                            let _ = evt_tx.send(ApiEvent::SocketState(SocketState::Off));
                            let _ = evt_tx.send(ApiEvent::Connecting);
                            let app_token = auth.app_token.clone();
                            match SlackClient::new(auth, Arc::clone(&worker_traffic)) {
                                Ok(client) => {
                                    active_client = Some(client.clone());
                                    if let Some(xapp) = app_token.filter(|s| !s.trim().is_empty()) {
                                        let (cancel_tx, cancel_rx) = watch::channel(false);
                                        socket_cancel = Some(cancel_tx);
                                        tokio::spawn(socket::run_socket_mode(
                                            client.clone(),
                                            xapp,
                                            evt_tx.clone(),
                                            cancel_rx,
                                            Arc::clone(&worker_traffic),
                                        ));
                                    }
                                    let tx = evt_tx.clone();
                                    tokio::spawn(async move {
                                        match client.auth_test().await {
                                            Ok(workspace) => {
                                                let _ = tx.send(ApiEvent::Connected {
                                                    workspace,
                                                    mode_label: client.auth_mode_label().to_string(),
                                                });

                                                // Load users & channels concurrently
                                                let c_users = client.clone();
                                                let tx_users = tx.clone();
                                                tokio::spawn(async move {
                                                    match c_users.list_users().await {
                                                        Ok(users) => {
                                                            let _ = tx_users
                                                                .send(ApiEvent::UsersLoaded(users));
                                                        }
                                                        Err(e) => {
                                                            // Non-fatal: workspace may omit users:read
                                                            let _ = tx_users.send(ApiEvent::Error(
                                                                format!("Users list: {e}"),
                                                            ));
                                                        }
                                                    }
                                                });

                                                match client.list_channels().await {
                                                    Ok(channels) => {
                                                        let _ = tx.send(ApiEvent::ChannelsLoaded(
                                                            channels,
                                                        ));
                                                    }
                                                    Err(e) => {
                                                        let _ = tx.send(ApiEvent::Error(e));
                                                    }
                                                }
                                            }
                                            Err(e) => {
                                                let _ = tx.send(ApiEvent::Error(e));
                                            }
                                        }
                                    });
                                }
                                Err(e) => {
                                    let _ = evt_tx.send(ApiEvent::Error(e));
                                }
                            }
                        }
                        ApiCommand::RefreshChannels => {
                            let Some(client) = active_client.clone() else {
                                continue;
                            };
                            let tx = evt_tx.clone();
                            tokio::spawn(async move {
                                match client.list_channels().await {
                                    Ok(channels) => {
                                        let _ = tx.send(ApiEvent::ChannelsLoaded(channels));
                                    }
                                    Err(e) => {
                                        let _ = tx.send(ApiEvent::Error(e));
                                    }
                                }
                            });
                        }
                        ApiCommand::SyncUnreads {
                            channel_ids,
                            self_user_id,
                        } => {
                            let Some(client) = active_client.clone() else {
                                continue;
                            };
                            if let Some(cancel) = unread_cancel.take() {
                                let _ = cancel.send(true);
                            }
                            let (cancel_tx, cancel_rx) = watch::channel(false);
                            unread_cancel = Some(cancel_tx);
                            let tx = evt_tx.clone();
                            tokio::spawn(async move {
                                // Fast single-request path for SessionToken (`xoxc`) mode
                                if client.is_session_mode() {
                                    if let Ok(counts) = client.fetch_client_counts().await {
                                        if !*cancel_rx.borrow() {
                                            let _ = tx.send(ApiEvent::UnreadsBatchUpdated(counts));
                                        }
                                        return;
                                    }
                                }

                                // Standard OAuth (`xoxp`) path: paced background scan with
                                // bounded concurrency to respect Slack Tier 3 rate limits.
                                let sem = Arc::new(Semaphore::new(3));
                                let self_uid = Arc::new(self_user_id);
                                for ch_id in channel_ids {
                                    if *cancel_rx.borrow() {
                                        break;
                                    }
                                    let Ok(permit) = sem.clone().acquire_owned().await else {
                                        break;
                                    };
                                    if *cancel_rx.borrow() {
                                        drop(permit);
                                        break;
                                    }
                                    let c = client.clone();
                                    let tx_ch = tx.clone();
                                    let rx_ch = cancel_rx.clone();
                                    let uid = Arc::clone(&self_uid);
                                    tokio::spawn(async move {
                                        let _permit = permit;
                                        if *rx_ch.borrow() {
                                            return;
                                        }
                                        if let Ok(unread_count) =
                                            c.fetch_channel_unread(&ch_id, uid.as_deref()).await
                                        {
                                            if !*rx_ch.borrow() {
                                                let _ = tx_ch.send(ApiEvent::ChannelUnreadUpdated {
                                                    channel_id: ch_id,
                                                    unread_count,
                                                });
                                            }
                                        }
                                        tokio::time::sleep(Duration::from_millis(120)).await;
                                    });
                                }
                            });
                        }
                        ApiCommand::SyncPresence { user_ids } => {
                            let Some(client) = active_client.clone() else {
                                continue;
                            };
                            if let Some(cancel) = presence_cancel.take() {
                                let _ = cancel.send(true);
                            }
                            let (cancel_tx, cancel_rx) = watch::channel(false);
                            presence_cancel = Some(cancel_tx);
                            let tx = evt_tx.clone();
                            tokio::spawn(async move {
                                let sem = Arc::new(Semaphore::new(3));
                                for uid in user_ids {
                                    if *cancel_rx.borrow() {
                                        break;
                                    }
                                    let Ok(permit) = sem.clone().acquire_owned().await else {
                                        break;
                                    };
                                    if *cancel_rx.borrow() {
                                        drop(permit);
                                        break;
                                    }
                                    let c = client.clone();
                                    let tx_u = tx.clone();
                                    let rx_u = cancel_rx.clone();
                                    tokio::spawn(async move {
                                        let _permit = permit;
                                        if *rx_u.borrow() {
                                            return;
                                        }
                                        if let Ok(online) = c.fetch_user_presence(&uid).await {
                                            if !*rx_u.borrow() {
                                                let _ = tx_u.send(ApiEvent::PresenceUpdated {
                                                    user_id: uid,
                                                    online,
                                                });
                                            }
                                        }
                                        tokio::time::sleep(Duration::from_millis(120)).await;
                                    });
                                }
                            });
                        }
                        ApiCommand::LoadHistory { channel_id, silent } => {
                            let Some(client) = active_client.clone() else {
                                continue;
                            };
                            let tx = evt_tx.clone();
                            tokio::spawn(async move {
                                match client.get_history(&channel_id, 60).await {
                                    Ok((messages, has_more)) => {
                                        let _ = tx.send(ApiEvent::HistoryLoaded {
                                            channel_id,
                                            messages,
                                            has_more,
                                            silent,
                                        });
                                    }
                                    Err(e) => {
                                        if !silent {
                                            let _ = tx.send(ApiEvent::Error(e));
                                        }
                                    }
                                }
                            });
                        }
                        ApiCommand::LoadOlderHistory {
                            channel_id,
                            before_ts,
                        } => {
                            let Some(client) = active_client.clone() else {
                                continue;
                            };
                            let tx = evt_tx.clone();
                            tokio::spawn(async move {
                                match client.get_history_before(&channel_id, &before_ts, 50).await {
                                    Ok((messages, has_more)) => {
                                        let _ = tx.send(ApiEvent::OlderHistoryLoaded {
                                            channel_id,
                                            messages,
                                            has_more,
                                        });
                                    }
                                    Err(e) => {
                                        let _ = tx.send(ApiEvent::Error(e));
                                    }
                                }
                            });
                        }
                        ApiCommand::LoadReplies {
                            channel_id,
                            thread_ts,
                            silent,
                        } => {
                            let Some(client) = active_client.clone() else {
                                continue;
                            };
                            let tx = evt_tx.clone();
                            tokio::spawn(async move {
                                match client.get_replies(&channel_id, &thread_ts).await {
                                    Ok(messages) => {
                                        let _ = tx.send(ApiEvent::RepliesLoaded {
                                            channel_id,
                                            thread_ts,
                                            messages,
                                        });
                                    }
                                    Err(e) => {
                                        if !silent {
                                            let _ = tx.send(ApiEvent::Error(e));
                                        }
                                    }
                                }
                            });
                        }
                        ApiCommand::SendMessage {
                            channel_id,
                            text,
                            thread_ts,
                        } => {
                            let Some(client) = active_client.clone() else {
                                let _ = evt_tx
                                    .send(ApiEvent::Error("Not connected to Slack.".to_string()));
                                continue;
                            };
                            let tx = evt_tx.clone();
                            tokio::spawn(async move {
                                match client
                                    .send_message(&channel_id, &text, thread_ts.as_deref())
                                    .await
                                {
                                    Ok(message) => {
                                        let _ = tx.send(ApiEvent::MessageSent {
                                            channel_id,
                                            thread_ts,
                                            message,
                                        });
                                    }
                                    Err(e) => {
                                        let _ = tx.send(ApiEvent::Error(e));
                                    }
                                }
                            });
                        }
                        ApiCommand::UpdateMessage {
                            channel_id,
                            ts,
                            text,
                        } => {
                            let Some(client) = active_client.clone() else {
                                continue;
                            };
                            let tx = evt_tx.clone();
                            tokio::spawn(async move {
                                match client.update_message(&channel_id, &ts, &text).await {
                                    Ok(message) => {
                                        let _ = tx.send(ApiEvent::MessageUpdated {
                                            channel_id,
                                            message,
                                        });
                                    }
                                    Err(e) => {
                                        let _ = tx.send(ApiEvent::Error(e));
                                    }
                                }
                            });
                        }
                        ApiCommand::DeleteMessage { channel_id, ts } => {
                            let Some(client) = active_client.clone() else {
                                continue;
                            };
                            let tx = evt_tx.clone();
                            tokio::spawn(async move {
                                match client.delete_message(&channel_id, &ts).await {
                                    Ok(()) => {
                                        let _ = tx.send(ApiEvent::MessageDeleted {
                                            channel_id,
                                            ts,
                                        });
                                    }
                                    Err(e) => {
                                        let _ = tx.send(ApiEvent::Error(e));
                                    }
                                }
                            });
                        }
                        ApiCommand::SearchMessages { query } => {
                            let Some(client) = active_client.clone() else {
                                continue;
                            };
                            let tx = evt_tx.clone();
                            tokio::spawn(async move {
                                match client.search_messages(&query).await {
                                    Ok(hits) => {
                                        let _ = tx.send(ApiEvent::SearchResults { query, hits });
                                    }
                                    Err(e) => {
                                        let _ = tx.send(ApiEvent::Error(e));
                                    }
                                }
                            });
                        }
                        ApiCommand::AddReaction {
                            channel_id,
                            ts,
                            name,
                        } => {
                            let Some(client) = active_client.clone() else {
                                continue;
                            };
                            let tx = evt_tx.clone();
                            tokio::spawn(async move {
                                match client.add_reaction(&channel_id, &ts, &name).await {
                                    Ok(()) => {
                                        let _ = tx.send(ApiEvent::ReactionAdded {
                                            channel_id,
                                            name,
                                        });
                                    }
                                    Err(e) => {
                                        let _ = tx.send(ApiEvent::Error(e));
                                    }
                                }
                            });
                        }
                        ApiCommand::MarkRead { channel_id, ts } => {
                            let Some(client) = active_client.clone() else {
                                continue;
                            };
                            tokio::spawn(async move {
                                let _ = client.mark_read(&channel_id, &ts).await;
                            });
                        }
                        ApiCommand::DownloadFile {
                            url,
                            dest,
                            open_after,
                        } => {
                            let Some(client) = active_client.clone() else {
                                let _ = evt_tx
                                    .send(ApiEvent::Error("Not connected to Slack.".to_string()));
                                continue;
                            };
                            let tx = evt_tx.clone();
                            tokio::spawn(async move {
                                match client.download_file(&url, &dest).await {
                                    Ok(path) => {
                                        let _ = tx.send(ApiEvent::FileDownloaded {
                                            path,
                                            open_after,
                                        });
                                    }
                                    Err(e) => {
                                        let _ = tx.send(ApiEvent::Error(e));
                                    }
                                }
                            });
                        }
                        ApiCommand::UploadFile {
                            channel_id,
                            path,
                            comment,
                            thread_ts,
                        } => {
                            let Some(client) = active_client.clone() else {
                                let _ = evt_tx
                                    .send(ApiEvent::Error("Not connected to Slack.".to_string()));
                                continue;
                            };
                            let tx = evt_tx.clone();
                            tokio::spawn(async move {
                                match client
                                    .upload_file(
                                        &channel_id,
                                        &path,
                                        comment.as_deref(),
                                        thread_ts.as_deref(),
                                    )
                                    .await
                                {
                                    Ok(filename) => {
                                        let _ = tx.send(ApiEvent::FileUploaded {
                                            channel_id,
                                            thread_ts,
                                            filename,
                                        });
                                    }
                                    Err(e) => {
                                        let _ = tx.send(ApiEvent::Error(e));
                                    }
                                }
                            });
                        }
                    }
                }
            });
        });

        Self {
            cmd_tx,
            evt_rx,
            traffic,
            _handle: Some(handle),
        }
    }

    pub fn send(&self, cmd: ApiCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn try_recv(&mut self) -> Option<ApiEvent> {
        self.evt_rx.try_recv().ok()
    }
}

impl Drop for SlackBridge {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(ApiCommand::Shutdown);
    }
}
