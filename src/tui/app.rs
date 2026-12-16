use crate::config::{load_config, save_config, AuthConfig, AuthMode, SavedConfig};
use crate::slack::models::{
    extract_urls, Channel, ChannelKind, FileAttachment, Message, Reaction, SearchHit, User,
    WorkspaceInfo,
};
use crate::slack::{ApiCommand, ApiEvent, SlackBridge, SocketState};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::widgets::ListState;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopAction {
    Continue,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Sidebar,
    Messages,
    Composer,
    Thread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Connected,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub message: String,
    pub is_error: bool,
    pub expires_at: Instant,
}

#[derive(Debug, Clone)]
pub struct ConnectModal {
    pub mode: AuthMode,
    pub active_field: usize, // 0 = token, 1 = app_token (OAuth) or cookie (Session)
    pub token_input: String,
    pub app_token_input: String,
    pub cookie_input: String,
    pub token_cursor: usize,
    pub app_token_cursor: usize,
    pub cookie_cursor: usize,
}

impl ConnectModal {
    pub fn from_auth(existing: Option<&AuthConfig>) -> Self {
        match existing {
            Some(auth) => {
                let token_len = auth.token.chars().count();
                let app_tok = auth.app_token.clone().unwrap_or_default();
                let app_tok_len = app_tok.chars().count();
                let cookie = auth.cookie.clone().unwrap_or_default();
                let cookie_len = cookie.chars().count();
                Self {
                    mode: auth.mode.clone(),
                    active_field: 0,
                    token_input: auth.token.clone(),
                    app_token_input: app_tok,
                    cookie_input: cookie,
                    token_cursor: token_len,
                    app_token_cursor: app_tok_len,
                    cookie_cursor: cookie_len,
                }
            }
            None => Self {
                mode: AuthMode::OAuthToken,
                active_field: 0,
                token_input: String::new(),
                app_token_input: String::new(),
                cookie_input: String::new(),
                token_cursor: 0,
                app_token_cursor: 0,
                cookie_cursor: 0,
            },
        }
    }
}

#[derive(Debug, Clone)]
pub struct QuickSwitchModal {
    pub query: String,
    pub selected: usize,
}

#[derive(Debug, Clone)]
pub struct ReactionModal {
    pub channel_id: String,
    pub message_ts: String,
    pub input: String,
    pub selected_preset: usize,
}

pub const REACTION_PRESETS: &[(&str, &str)] = &[
    ("+1", "👍"),
    ("white_check_mark", "✅"),
    ("eyes", "👀"),
    ("rocket", "🚀"),
    ("heart", "❤️"),
    ("tada", "🎉"),
    ("fire", "🔥"),
    ("pray", "🙏"),
];

#[derive(Debug, Clone)]
pub enum AttachmentItem {
    Link(String),
    File(FileAttachment),
}

#[derive(Debug, Clone)]
pub struct AttachmentsModal {
    pub items: Vec<AttachmentItem>,
    pub selected: usize,
}

#[derive(Debug, Clone)]
pub struct UploadModal {
    pub channel_id: String,
    pub target_label: String,
    pub thread_ts: Option<String>,
    pub active_field: usize, // 0 = file path, 1 = optional comment
    pub path_input: String,
    pub path_cursor: usize,
    pub comment_input: String,
    pub comment_cursor: usize,
}

#[derive(Debug, Clone)]
pub struct EditMessageModal {
    pub channel_id: String,
    pub ts: String,
    pub input: String,
    pub cursor: usize,
}

#[derive(Debug, Clone)]
pub struct ConfirmDeleteModal {
    pub channel_id: String,
    pub ts: String,
    pub preview: String,
}

#[derive(Debug, Clone)]
pub struct SearchModal {
    pub query: String,
    pub cursor: usize,
    pub workspace_mode: bool,
    pub selected: usize,
    pub remote_hits: Vec<SearchHit>,
    pub loading: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarRow {
    Spacer,
    Header(&'static str),
    Channel(usize),
}

#[derive(Debug, Clone)]
pub enum Overlay {
    None,
    Connect(ConnectModal),
    QuickSwitch(QuickSwitchModal),
    Reaction(ReactionModal),
    Attachments(AttachmentsModal),
    Upload(UploadModal),
    EditMessage(EditMessageModal),
    ConfirmDelete(ConfirmDeleteModal),
    Search(SearchModal),
    ChannelInfo,
    ConfirmQuit,
    Help { scroll: u16 },
}

pub struct ThreadView {
    pub channel_id: String,
    pub thread_ts: String,
    pub messages: Vec<Message>,
    pub selected_message: Option<usize>,
    pub scroll_line: usize,
    pub pin_bottom: bool,
    pub message_line_ranges: Vec<(usize, usize, usize)>,
    pub input: String,
    pub cursor: usize,
    pub loading: bool,
}

pub struct App {
    pub config: SavedConfig,
    pub bridge: SlackBridge,
    pub connection: ConnectionState,
    pub socket_state: SocketState,
    pub auth_mode_label: String,
    pub workspace: Option<WorkspaceInfo>,

    pub users: HashMap<String, User>,
    pub user_presence: HashMap<String, bool>,
    pub channels: Vec<Channel>,
    pub pending_unreads: HashMap<String, usize>,
    pub unread_thread_parents: HashMap<String, Vec<String>>,
    pub sidebar_filter: String,
    pub sidebar_filtering: bool,
    pub sidebar_selected: usize,
    pub sidebar_list_state: ListState,
    pub sort_unreads_first: bool,

    pub active_channel_id: Option<String>,
    pub messages_by_channel: HashMap<String, Vec<Message>>,
    pub has_more_history: HashMap<String, bool>,
    pub loading_older_history: bool,
    pub pending_jump_ts: Option<String>,
    pub selected_message: Option<usize>,
    pub messages_scroll_line: usize,
    pub messages_pin_bottom: bool,
    pub loading_history: bool,

    pub composer: String,
    pub composer_cursor: usize,

    pub thread: Option<ThreadView>,
    pub focus: Focus,
    pub overlay: Overlay,
    pub toast: Option<Toast>,

    pub last_poll: Instant,
    pub last_channel_refresh: Instant,
    pub last_unread_sync: Instant,
    pub unread_sync_done_once: bool,
    pub last_presence_sync: Instant,
    pub presence_sync_done_once: bool,
    pub tick_count: u64,

    // Clickable layout rects populated during render()
    pub sidebar_area: Rect,
    pub sidebar_list_area: Rect,
    pub messages_area: Rect,
    pub messages_inner_area: Rect,
    pub message_line_ranges: Vec<(usize, usize, usize)>,
    pub composer_area: Rect,
    pub thread_area: Rect,
    pub thread_messages_area: Rect,
}

impl App {
    pub fn new(cli_auth: Option<AuthConfig>) -> Self {
        let mut config = load_config();
        let bridge = SlackBridge::spawn();

        let effective_auth = cli_auth.or_else(|| config.auth.clone());
        let mut connection = ConnectionState::Disconnected;
        let mut overlay = Overlay::None;
        let mut auth_mode_label = String::new();

        if let Some(auth) = effective_auth {
            if auth.is_valid() {
                auth_mode_label = auth.mode_label().to_string();
                config.auth = Some(auth.clone());
                bridge.send(ApiCommand::Connect(auth));
                connection = ConnectionState::Connecting;
            } else {
                overlay = Overlay::Connect(ConnectModal::from_auth(config.auth.as_ref()));
            }
        } else {
            overlay = Overlay::Connect(ConnectModal::from_auth(None));
        }

        Self {
            config,
            bridge,
            connection,
            socket_state: SocketState::Off,
            auth_mode_label,
            workspace: None,
            users: HashMap::new(),
            user_presence: HashMap::new(),
            channels: Vec::new(),
            pending_unreads: HashMap::new(),
            unread_thread_parents: HashMap::new(),
            sidebar_filter: String::new(),
            sidebar_filtering: false,
            sidebar_selected: 0,
            sidebar_list_state: ListState::default(),
            sort_unreads_first: false,
            active_channel_id: None,
            messages_by_channel: HashMap::new(),
            has_more_history: HashMap::new(),
            loading_older_history: false,
            pending_jump_ts: None,
            selected_message: None,
            messages_scroll_line: 0,
            messages_pin_bottom: true,
            loading_history: false,
            composer: String::new(),
            composer_cursor: 0,
            thread: None,
            focus: Focus::Sidebar,
            overlay,
            toast: None,
            last_poll: Instant::now(),
            last_channel_refresh: Instant::now(),
            last_unread_sync: Instant::now(),
            unread_sync_done_once: false,
            last_presence_sync: Instant::now(),
            presence_sync_done_once: false,
            tick_count: 0,
            sidebar_area: Rect::default(),
            sidebar_list_area: Rect::default(),
            messages_area: Rect::default(),
            messages_inner_area: Rect::default(),
            message_line_ranges: Vec::new(),
            composer_area: Rect::default(),
            thread_area: Rect::default(),
            thread_messages_area: Rect::default(),
        }
    }

    pub fn set_toast(&mut self, message: impl Into<String>, is_error: bool) {
        self.toast = Some(Toast {
            message: message.into(),
            is_error,
            expires_at: Instant::now() + Duration::from_secs(if is_error { 7 } else { 4 }),
        });
    }

    pub fn active_toast(&self) -> Option<&Toast> {
        self.toast
            .as_ref()
            .filter(|t| Instant::now() < t.expires_at)
    }

    pub fn self_username(&self) -> Option<&str> {
        self.workspace.as_ref().map(|w| w.user.as_str())
    }

    pub fn channel_label(&self, ch: &Channel) -> String {
        ch.display_label_for(&self.users, self.self_username())
    }

    pub fn is_favorite(&self, channel_id: &str) -> bool {
        self.config.favorites.iter().any(|id| id == channel_id)
    }

    pub fn is_dm_online(&self, ch: &Channel) -> Option<bool> {
        if ch.kind != ChannelKind::Direct {
            return None;
        }
        let uid = ch.dm_user_id.as_deref()?;
        self.user_presence.get(uid).copied()
    }

    pub fn sort_channels(&mut self) {
        let users_ref = &self.users;
        let self_user = self.workspace.as_ref().map(|w| w.user.clone());
        let favs = &self.config.favorites;
        self.channels.sort_by(|a, b| {
            let sec_a = match a.kind {
                ChannelKind::Public | ChannelKind::Private => 0u8,
                ChannelKind::Direct => 1u8,
                ChannelKind::Mpim => 2u8,
            };
            let sec_b = match b.kind {
                ChannelKind::Public | ChannelKind::Private => 0u8,
                ChannelKind::Direct => 1u8,
                ChannelKind::Mpim => 2u8,
            };
            let fav_a = favs.iter().any(|id| id == &a.id);
            let fav_b = favs.iter().any(|id| id == &b.id);
            sec_a
                .cmp(&sec_b)
                .then_with(|| fav_b.cmp(&fav_a))
                .then_with(|| a.kind.cmp(&b.kind))
                .then_with(|| {
                    a.display_label_for(users_ref, self_user.as_deref())
                        .to_lowercase()
                        .cmp(
                            &b.display_label_for(users_ref, self_user.as_deref())
                                .to_lowercase(),
                        )
                })
        });
    }

    pub fn toggle_favorite(&mut self, channel_id: String) {
        let label = self
            .channels
            .iter()
            .find(|c| c.id == channel_id)
            .map(|c| format!("{} {}", c.kind.prefix(), self.channel_label(c)))
            .unwrap_or_else(|| channel_id.clone());

        let added = if let Some(pos) = self.config.favorites.iter().position(|id| id == &channel_id) {
            self.config.favorites.remove(pos);
            false
        } else {
            self.config.favorites.push(channel_id.clone());
            true
        };
        let _ = save_config(&self.config);
        self.sort_channels();

        // Keep sidebar selection on the toggled channel
        let filtered = self.filtered_channel_indices();
        if let Some(pos) = filtered
            .iter()
            .position(|&idx| self.channels[idx].id == channel_id)
        {
            self.sidebar_selected = pos;
        }

        if added {
            self.set_toast(format!("★ Added {label} to favorites"), false);
        } else {
            self.set_toast(format!("Removed {label} from favorites"), false);
        }
    }

    pub fn filtered_channel_indices(&self) -> Vec<usize> {
        let q = self.sidebar_filter.trim().to_lowercase();
        let self_user = self.self_username();
        let mut indices: Vec<usize> = self
            .channels
            .iter()
            .enumerate()
            .filter(|(_, ch)| {
                if q.is_empty() {
                    true
                } else {
                    ch.display_label_for(&self.users, self_user)
                        .to_lowercase()
                        .contains(&q)
                        || ch.name.to_lowercase().contains(&q)
                }
            })
            .map(|(idx, _)| idx)
            .collect();

        if self.sort_unreads_first {
            let active_id = self.active_channel_id.as_deref();
            indices.sort_by_key(|&idx| {
                let ch = &self.channels[idx];
                let has_unread = (ch.unread_count > 0 && Some(ch.id.as_str()) != active_id)
                    || ch.unread_thread_count > 0;
                if has_unread { 0u8 } else { 1u8 }
            });
        }
        indices
    }

    /// Builds visual sidebar rows including subtle section headers while preserving
    /// exact index mapping back to `filtered_channel_indices()`.
    pub fn sidebar_rows(&self) -> Vec<SidebarRow> {
        let filtered = self.filtered_channel_indices();
        if filtered.is_empty() {
            return Vec::new();
        }
        if !self.sidebar_filter.trim().is_empty() {
            return filtered.into_iter().map(SidebarRow::Channel).collect();
        }

        let mut rows = Vec::with_capacity(filtered.len() + 4);
        let active_id = self.active_channel_id.as_deref();
        let mut last_section: Option<&'static str> = None;

        for idx in filtered {
            let ch = &self.channels[idx];
            let section = if self.sort_unreads_first
                && ((ch.unread_count > 0 && Some(ch.id.as_str()) != active_id)
                    || ch.unread_thread_count > 0)
            {
                "Unread"
            } else {
                match ch.kind {
                    ChannelKind::Public | ChannelKind::Private => "Channels",
                    ChannelKind::Mpim => "Group DMs",
                    ChannelKind::Direct => "Direct Messages",
                }
            };
            if last_section != Some(section) {
                if last_section.is_some() {
                    rows.push(SidebarRow::Spacer);
                }
                rows.push(SidebarRow::Header(section));
                last_section = Some(section);
            }
            rows.push(SidebarRow::Channel(idx));
        }
        rows
    }

    pub fn jump_to_next_unread(&mut self) {
        if self.channels.is_empty() {
            return;
        }
        let active_id = self.active_channel_id.as_deref();
        let start = active_id
            .and_then(|aid| self.channels.iter().position(|c| c.id == aid))
            .map(|i| (i + 1) % self.channels.len())
            .unwrap_or(0);

        for offset in 0..self.channels.len() {
            let idx = (start + offset) % self.channels.len();
            let ch = &self.channels[idx];
            let has_unread = (ch.unread_count > 0 && Some(ch.id.as_str()) != active_id)
                || ch.unread_thread_count > 0;
            if has_unread {
                let id = ch.id.clone();
                if let Some(pos) = self
                    .filtered_channel_indices()
                    .iter()
                    .position(|&fi| fi == idx)
                {
                    self.sidebar_selected = pos;
                }
                self.select_channel(id, false);
                self.focus = Focus::Messages;
                return;
            }
        }
        self.set_toast("All caught up — no unread channels or DMs.", false);
    }

    pub fn maybe_load_older_history(&mut self) {
        if self.loading_older_history {
            return;
        }
        let Some(ch_id) = self.active_channel_id.clone() else {
            return;
        };
        if !self.has_more_history.get(&ch_id).copied().unwrap_or(false) {
            return;
        }
        let Some(oldest_ts) = self
            .messages_by_channel
            .get(&ch_id)
            .and_then(|list| list.first())
            .map(|m| m.ts.clone())
        else {
            return;
        };
        self.loading_older_history = true;
        self.bridge.send(ApiCommand::LoadOlderHistory {
            channel_id: ch_id,
            before_ts: oldest_ts,
        });
    }

    pub fn copy_selected_message(&mut self) {
        let Some(idx) = self.selected_message else {
            self.set_toast("No message selected.", true);
            return;
        };
        let Some(msg) = self.active_messages().get(idx) else {
            return;
        };
        let text = msg.formatted_text(&self.users);
        match copy_text_to_clipboard(&text) {
            Ok(()) => self.set_toast("Copied message to clipboard", false),
            Err(e) => self.set_toast(e, true),
        }
    }

    pub fn open_edit_selected_message(&mut self) {
        let Some(ch_id) = self.active_channel_id.clone() else {
            return;
        };
        let Some(idx) = self.selected_message else {
            self.set_toast("No message selected.", true);
            return;
        };
        let Some(msg) = self.active_messages().get(idx).cloned() else {
            return;
        };
        let is_mine = self
            .workspace
            .as_ref()
            .zip(msg.user_id.as_deref())
            .map(|(w, uid)| w.user_id == uid)
            .unwrap_or(false);
        if !is_mine {
            self.set_toast("You can only edit your own messages.", true);
            return;
        }
        let cursor = msg.text.chars().count();
        self.overlay = Overlay::EditMessage(EditMessageModal {
            channel_id: ch_id,
            ts: msg.ts,
            input: msg.text,
            cursor,
        });
    }

    pub fn open_delete_selected_message(&mut self) {
        let Some(ch_id) = self.active_channel_id.clone() else {
            return;
        };
        let Some(idx) = self.selected_message else {
            self.set_toast("No message selected.", true);
            return;
        };
        let Some(msg) = self.active_messages().get(idx).cloned() else {
            return;
        };
        let is_mine = self
            .workspace
            .as_ref()
            .zip(msg.user_id.as_deref())
            .map(|(w, uid)| w.user_id == uid)
            .unwrap_or(false);
        if !is_mine {
            self.set_toast("You can only delete your own messages.", true);
            return;
        }
        let preview: String = msg
            .formatted_text(&self.users)
            .replace('\n', " ")
            .chars()
            .take(64)
            .collect();
        self.overlay = Overlay::ConfirmDelete(ConfirmDeleteModal {
            channel_id: ch_id,
            ts: msg.ts,
            preview,
        });
    }

    pub fn open_search_modal(&mut self) {
        self.overlay = Overlay::Search(SearchModal {
            query: String::new(),
            cursor: 0,
            workspace_mode: false,
            selected: 0,
            remote_hits: Vec::new(),
            loading: false,
        });
    }

    pub fn search_local_hits(&self, query: &str) -> Vec<SearchHit> {
        let q = query.trim().to_lowercase();
        let Some(ch) = self.active_channel() else {
            return Vec::new();
        };
        let ch_name = self.channel_label(ch);
        let msgs = self.active_messages();
        msgs.iter()
            .rev()
            .filter(|m| {
                if q.is_empty() {
                    true
                } else {
                    let body = m.formatted_text(&self.users).to_lowercase();
                    let author = m.author_name(&self.users).to_lowercase();
                    body.contains(&q) || author.contains(&q)
                }
            })
            .take(40)
            .map(|m| SearchHit {
                channel_id: ch.id.clone(),
                channel_name: ch_name.clone(),
                ts: m.ts.clone(),
                author: m.author_name(&self.users),
                text: m.formatted_text(&self.users).replace('\n', " "),
            })
            .collect()
    }

    fn send_desktop_notification(&self, channel_id: &str, msg: &Message) {
        if !self.config.notifications_enabled {
            return;
        }
        let ch = self.channels.iter().find(|c| c.id == channel_id);
        let is_dm_or_mpim = ch
            .map(|c| matches!(c.kind, ChannelKind::Direct | ChannelKind::Mpim))
            .unwrap_or(false);
        let my_uid = self.workspace.as_ref().map(|w| w.user_id.as_str());
        let mentions_me = my_uid
            .map(|uid| msg.text.contains(&format!("<@{uid}")))
            .unwrap_or(false)
            || msg.text.contains("<!here")
            || msg.text.contains("<!channel");

        if !is_dm_or_mpim && !mentions_me {
            return;
        }

        let author = msg.author_name(&self.users);
        let title = if let Some(c) = ch {
            if c.kind == ChannelKind::Direct {
                format!("Slackt — {author}")
            } else {
                format!("Slackt — {author} in {} {}", c.kind.prefix(), self.channel_label(c))
            }
        } else {
            format!("Slackt — {author}")
        };
        let body: String = msg
            .formatted_text(&self.users)
            .replace('\n', " ")
            .chars()
            .take(160)
            .collect();
        let _ = Command::new("notify-send")
            .args(["-a", "Slackt", "-i", "slackt", &title, &body])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }

    pub fn active_channel(&self) -> Option<&Channel> {
        let id = self.active_channel_id.as_deref()?;
        self.channels.iter().find(|c| c.id == id)
    }

    pub fn active_messages(&self) -> &[Message] {
        self.active_channel_id
            .as_deref()
            .and_then(|id| self.messages_by_channel.get(id))
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    pub fn channel_counts(&self) -> (usize, usize) {
        let mut chans = 0usize;
        let mut dms = 0usize;
        for c in &self.channels {
            match c.kind {
                ChannelKind::Public | ChannelKind::Private => chans += 1,
                ChannelKind::Direct | ChannelKind::Mpim => dms += 1,
            }
        }
        (chans, dms)
    }

    pub fn on_tick(&mut self) {
        self.tick_count = self.tick_count.wrapping_add(1);

        // Drain incoming Slack API events
        while let Some(evt) = self.bridge.try_recv() {
            self.handle_api_event(evt);
        }

        // Periodic live polling of active channel & thread
        // (slows down to a gentle 30s safety-net sync when Socket Mode push is connected)
        if self.connection == ConnectionState::Connected {
            let poll_secs = if self.socket_state == SocketState::Connected {
                30
            } else {
                self.config.poll_interval_secs.clamp(2, 60)
            };
            if self.last_poll.elapsed() >= Duration::from_secs(poll_secs) {
                self.last_poll = Instant::now();
                if let Some(ch_id) = self.active_channel_id.clone() {
                    self.bridge.send(ApiCommand::LoadHistory {
                        channel_id: ch_id,
                        silent: true,
                    });
                }
                if let Some(thread) = &self.thread {
                    self.bridge.send(ApiCommand::LoadReplies {
                        channel_id: thread.channel_id.clone(),
                        thread_ts: thread.thread_ts.clone(),
                        silent: true,
                    });
                }
            }

            if self.last_channel_refresh.elapsed() >= Duration::from_secs(45) {
                self.last_channel_refresh = Instant::now();
                self.bridge.send(ApiCommand::RefreshChannels);
            }

            let is_live = self.socket_state == SocketState::Connected;
            let unread_sync_secs = if is_live { 180 } else { 60 };
            if self.unread_sync_done_once
                && !self.channels.is_empty()
                && self.last_unread_sync.elapsed() >= Duration::from_secs(unread_sync_secs)
            {
                // While Socket Mode is live, only re-check channels that currently have unreads
                // (clears stale badges if read on phone/web, 0 API calls when all caught up).
                self.trigger_unread_sync(is_live);
            }

            if self.presence_sync_done_once
                && !self.channels.is_empty()
                && self.last_presence_sync.elapsed() >= Duration::from_secs(150)
            {
                self.trigger_presence_sync();
            }
        }
    }

    pub fn trigger_presence_sync(&mut self) {
        self.last_presence_sync = Instant::now();
        self.presence_sync_done_once = true;
        let mut user_ids = Vec::new();
        for ch in &self.channels {
            if ch.kind == ChannelKind::Direct {
                if let Some(uid) = &ch.dm_user_id {
                    let is_bot = self.users.get(uid).map(|u| u.is_bot).unwrap_or(false);
                    if !is_bot && !user_ids.contains(uid) {
                        user_ids.push(uid.clone());
                    }
                }
            }
        }
        if !user_ids.is_empty() {
            self.bridge.send(ApiCommand::SyncPresence { user_ids });
        }
    }

    pub fn trigger_unread_sync(&mut self, only_unread: bool) {
        if self.channels.is_empty() {
            return;
        }
        self.last_unread_sync = Instant::now();
        self.unread_sync_done_once = true;
        let active_id = self.active_channel_id.as_deref();
        let channel_ids: Vec<String> = self
            .channels
            .iter()
            .filter(|ch| {
                ch.is_member
                    && Some(ch.id.as_str()) != active_id
                    && (!only_unread || ch.unread_count > 0)
            })
            .map(|ch| ch.id.clone())
            .collect();
        if channel_ids.is_empty() {
            return;
        }
        let self_user_id = self.workspace.as_ref().map(|w| w.user_id.clone());
        self.bridge.send(ApiCommand::SyncUnreads {
            channel_ids,
            self_user_id,
        });
    }

    fn handle_api_event(&mut self, evt: ApiEvent) {
        match evt {
            ApiEvent::Connecting => {
                self.connection = ConnectionState::Connecting;
                self.unread_sync_done_once = false;
                self.presence_sync_done_once = false;
            }
            ApiEvent::Connected {
                workspace,
                mode_label,
            } => {
                self.connection = ConnectionState::Connected;
                self.auth_mode_label = mode_label;
                let msg = format!("Connected to {} as @{}", workspace.team, workspace.user);
                self.workspace = Some(workspace);
                if matches!(self.overlay, Overlay::Connect(_)) {
                    self.overlay = Overlay::None;
                }
                self.set_toast(msg, false);
            }
            ApiEvent::UsersLoaded(users) => {
                self.users = users;
                // Re-sort channels now that DM/Group DM display names can be resolved
                self.sort_channels();
            }
            ApiEvent::ChannelsLoaded(mut channels) => {
                // Preserve locally tracked unread & thread-unread counts across periodic channel refreshes
                let prev_unreads: HashMap<String, usize> = self
                    .channels
                    .iter()
                    .filter(|c| c.unread_count > 0)
                    .map(|c| (c.id.clone(), c.unread_count))
                    .collect();
                let prev_thread_unreads: HashMap<String, usize> = self
                    .channels
                    .iter()
                    .filter(|c| c.unread_thread_count > 0)
                    .map(|c| (c.id.clone(), c.unread_thread_count))
                    .collect();

                for ch in &mut channels {
                    let is_active = self.active_channel_id.as_deref() == Some(ch.id.as_str());
                    if is_active {
                        ch.unread_count = 0;
                    } else {
                        if let Some(&prev) = prev_unreads.get(&ch.id) {
                            ch.unread_count = ch.unread_count.max(prev);
                        }
                        if let Some(pending) = self.pending_unreads.remove(&ch.id) {
                            ch.unread_count = ch.unread_count.saturating_add(pending);
                        }
                    }
                    let tracked_parents = self
                        .unread_thread_parents
                        .get(&ch.id)
                        .map(|v| v.len())
                        .unwrap_or(0);
                    let prev_t = prev_thread_unreads.get(&ch.id).copied().unwrap_or(0);
                    ch.unread_thread_count = prev_t.max(tracked_parents);
                }

                self.channels = channels;
                self.sort_channels();

                // Auto-select last channel or first available channel on initial load
                if self.active_channel_id.is_none() && !self.channels.is_empty() {
                    let target_idx = self
                        .config
                        .last_channel_id
                        .as_deref()
                        .and_then(|last_id| self.channels.iter().position(|c| c.id == last_id))
                        .unwrap_or(0);
                    self.sidebar_selected = target_idx;
                    let id = self.channels[target_idx].id.clone();
                    self.select_channel(id, false);
                }

                // Trigger initial unread & presence scans now that channels are loaded
                if !self.unread_sync_done_once && !self.channels.is_empty() {
                    self.trigger_unread_sync(false);
                }
                if !self.presence_sync_done_once && !self.channels.is_empty() {
                    self.trigger_presence_sync();
                }
            }
            ApiEvent::PresenceUpdated { user_id, online } => {
                self.user_presence.insert(user_id, online);
            }
            ApiEvent::ChannelUnreadUpdated {
                channel_id,
                unread_count,
            } => {
                let is_active = self.active_channel_id.as_deref() == Some(channel_id.as_str());
                if let Some(ch) = self.channels.iter_mut().find(|c| c.id == channel_id) {
                    ch.unread_count = if is_active { 0 } else { unread_count };
                }
            }
            ApiEvent::UnreadsBatchUpdated(counts) => {
                for ch in &mut self.channels {
                    let is_active = self.active_channel_id.as_deref() == Some(ch.id.as_str());
                    if is_active {
                        ch.unread_count = 0;
                    } else if let Some(&cnt) = counts.get(&ch.id) {
                        ch.unread_count = cnt;
                    }
                }
            }
            ApiEvent::HistoryLoaded {
                channel_id,
                mut messages,
                has_more,
                silent,
            } => {
                let is_active = self.active_channel_id.as_deref() == Some(channel_id.as_str());
                let prev_len = self
                    .messages_by_channel
                    .get(&channel_id)
                    .map(|v| v.len())
                    .unwrap_or(0);
                let was_at_bottom = self
                    .selected_message
                    .map(|sel| prev_len == 0 || sel + 1 >= prev_len)
                    .unwrap_or(true);

                // Preserve & apply `has_unread_replies` flags across refreshes and deferred loads
                if let Some(prev_list) = self.messages_by_channel.get(&channel_id) {
                    for prev_m in prev_list.iter().filter(|m| m.has_unread_replies) {
                        if let Some(m) = messages.iter_mut().find(|m| m.ts == prev_m.ts) {
                            m.has_unread_replies = true;
                        }
                    }
                }
                if let Some(parents) = self.unread_thread_parents.get(&channel_id) {
                    for tts in parents {
                        if let Some(m) = messages.iter_mut().find(|m| m.ts == *tts) {
                            m.has_unread_replies = true;
                        }
                    }
                }

                if let Some(latest) = messages.last() {
                    if is_active {
                        self.bridge.send(ApiCommand::MarkRead {
                            channel_id: channel_id.clone(),
                            ts: latest.ts.clone(),
                        });
                    }
                }

                self.has_more_history.insert(channel_id.clone(), has_more);
                let new_len = messages.len();
                self.messages_by_channel.insert(channel_id.clone(), messages);
                if is_active {
                    self.loading_history = false;
                    if let Some(jump_ts) = self.pending_jump_ts.take() {
                        if let Some(pos) = self
                            .messages_by_channel
                            .get(&channel_id)
                            .and_then(|v| v.iter().position(|m| m.ts == jump_ts))
                        {
                            self.selected_message = Some(pos);
                            self.messages_pin_bottom = false;
                        } else if new_len > 0 {
                            self.selected_message = Some(new_len - 1);
                            self.messages_pin_bottom = true;
                        }
                    } else if new_len == 0 {
                        self.selected_message = None;
                    } else if !silent || was_at_bottom {
                        self.selected_message = Some(new_len - 1);
                        self.messages_pin_bottom = true;
                    } else if let Some(sel) = self.selected_message {
                        self.selected_message = Some(sel.min(new_len - 1));
                    }
                }
                if let Some(ch) = self.channels.iter_mut().find(|c| c.id == channel_id) {
                    if is_active {
                        ch.unread_count = 0;
                    }
                }
            }
            ApiEvent::OlderHistoryLoaded {
                channel_id,
                messages,
                has_more,
            } => {
                self.loading_older_history = false;
                self.has_more_history.insert(channel_id.clone(), has_more);
                let entry = self.messages_by_channel.entry(channel_id.clone()).or_default();
                let mut added = 0usize;
                let mut to_prepend = Vec::new();
                for m in messages {
                    if !entry.iter().any(|existing| existing.ts == m.ts) {
                        to_prepend.push(m);
                        added += 1;
                    }
                }
                if added > 0 {
                    to_prepend.append(entry);
                    *entry = to_prepend;
                    if self.active_channel_id.as_deref() == Some(channel_id.as_str()) {
                        if let Some(sel) = self.selected_message {
                            self.selected_message = Some(sel + added);
                        }
                    }
                    self.set_toast(format!("Loaded {added} older messages"), false);
                }
            }
            ApiEvent::RepliesLoaded {
                channel_id,
                thread_ts,
                messages,
                ..
            } => {
                if let Some(thread) = &mut self.thread {
                    if thread.channel_id == channel_id && thread.thread_ts == thread_ts {
                        let prev_len = thread.messages.len();
                        let was_at_bottom = thread
                            .selected_message
                            .map(|s| prev_len == 0 || s + 1 >= prev_len)
                            .unwrap_or(true);
                        let new_len = messages.len();
                        thread.messages = messages;
                        thread.loading = false;
                        if new_len == 0 {
                            thread.selected_message = None;
                        } else if was_at_bottom {
                            thread.selected_message = Some(new_len - 1);
                            thread.pin_bottom = true;
                        } else if let Some(sel) = thread.selected_message {
                            thread.selected_message = Some(sel.min(new_len - 1));
                        }
                    }
                }
            }
            ApiEvent::MessageSent {
                channel_id,
                thread_ts,
                message,
            } => {
                if let Some(tts) = thread_ts {
                    if let Some(thread) = &mut self.thread {
                        if thread.channel_id == channel_id && thread.thread_ts == tts {
                            thread.messages.push(message.clone());
                            thread.selected_message = Some(thread.messages.len().saturating_sub(1));
                            thread.pin_bottom = true;
                        }
                    }
                    self.bridge.send(ApiCommand::LoadReplies {
                        channel_id: channel_id.clone(),
                        thread_ts: tts,
                        silent: true,
                    });
                } else {
                    let entry = self.messages_by_channel.entry(channel_id.clone()).or_default();
                    entry.push(message);
                    if self.active_channel_id.as_deref() == Some(channel_id.as_str()) {
                        self.selected_message = Some(entry.len().saturating_sub(1));
                    }
                }
                self.set_toast("Message sent", false);
            }
            ApiEvent::MessageUpdated {
                channel_id,
                message,
            } => {
                if let Some(list) = self.messages_by_channel.get_mut(&channel_id) {
                    upsert_message(list, message.clone());
                }
                if let Some(thread) = &mut self.thread {
                    if thread.channel_id == channel_id {
                        if let Some(m) = thread.messages.iter_mut().find(|m| m.ts == message.ts) {
                            *m = message;
                        }
                    }
                }
                self.set_toast("Message updated", false);
            }
            ApiEvent::MessageDeleted { channel_id, ts } => {
                if let Some(list) = self.messages_by_channel.get_mut(&channel_id) {
                    list.retain(|m| m.ts != ts);
                    if self.active_channel_id.as_deref() == Some(channel_id.as_str()) {
                        if list.is_empty() {
                            self.selected_message = None;
                        } else if let Some(sel) = self.selected_message {
                            self.selected_message = Some(sel.min(list.len() - 1));
                        }
                    }
                }
                if let Some(thread) = &mut self.thread {
                    if thread.channel_id == channel_id {
                        thread.messages.retain(|m| m.ts != ts);
                    }
                }
                self.set_toast("Message deleted", false);
            }
            ApiEvent::SearchResults { query, hits } => {
                if let Overlay::Search(modal) = &mut self.overlay {
                    if modal.query.trim() == query.trim() {
                        modal.remote_hits = hits;
                        modal.loading = false;
                        modal.selected = 0;
                    }
                }
            }
            ApiEvent::ReactionAdded {
                channel_id,
                name,
            } => {
                self.set_toast(format!("Added :{name}:"), false);
                self.bridge.send(ApiCommand::LoadHistory {
                    channel_id,
                    silent: true,
                });
            }
            ApiEvent::SocketState(state) => {
                let prev = self.socket_state;
                self.socket_state = state;
                if state == SocketState::Connected && prev != SocketState::Connected {
                    self.set_toast("Socket Mode live push connected ◉", false);
                    // On reconnect, do a full unread scan to catch anything missed while offline
                    if self.unread_sync_done_once && !self.channels.is_empty() {
                        self.trigger_unread_sync(false);
                    }
                }
            }
            ApiEvent::LiveMessage {
                channel_id,
                message,
            } => {
                let is_active = self.active_channel_id.as_deref() == Some(channel_id.as_str());

                // Check if this is a reply to an open thread (thread_broadcast also posts to channel)
                let is_thread_reply = !message.is_thread_broadcast
                    && message
                        .thread_ts
                        .as_deref()
                        .map(|tts| tts != message.ts)
                        .unwrap_or(false);

                if is_thread_reply {
                    let from_self = self
                        .workspace
                        .as_ref()
                        .zip(message.user_id.as_deref())
                        .map(|(w, uid)| w.user_id == uid)
                        .unwrap_or(false);
                    if let Some(tts) = message.thread_ts.as_deref() {
                        let thread_is_open = self
                            .thread
                            .as_ref()
                            .map(|t| t.channel_id == channel_id && t.thread_ts == tts)
                            .unwrap_or(false);
                        if let Some(thread) = &mut self.thread {
                            if thread.channel_id == channel_id && thread.thread_ts == tts {
                                upsert_message(&mut thread.messages, message.clone());
                            }
                        }
                        // Bump reply_count & mark unread replies on parent + sidebar if thread isn't open
                        if let Some(list) = self.messages_by_channel.get_mut(&channel_id) {
                            if let Some(parent) = list.iter_mut().find(|m| m.ts == tts) {
                                parent.reply_count = parent.reply_count.saturating_add(1);
                                if !thread_is_open && !from_self {
                                    parent.has_unread_replies = true;
                                }
                            }
                        }
                        if !thread_is_open && !from_self {
                            let parents = self
                                .unread_thread_parents
                                .entry(channel_id.clone())
                                .or_default();
                            if !parents.iter().any(|p| p == tts) {
                                parents.push(tts.to_string());
                            }
                            if let Some(ch) = self.channels.iter_mut().find(|c| c.id == channel_id) {
                                ch.unread_thread_count = ch.unread_thread_count.saturating_add(1);
                            } else {
                                self.bridge.send(ApiCommand::RefreshChannels);
                            }
                        }
                        if !from_self {
                            self.send_desktop_notification(&channel_id, &message);
                        }
                    }
                    return;
                }

                // Regular channel/DM message
                let prev_len = self
                    .messages_by_channel
                    .get(&channel_id)
                    .map(|v| v.len())
                    .unwrap_or(0);
                let was_at_bottom = self
                    .selected_message
                    .map(|sel| prev_len == 0 || sel + 1 >= prev_len)
                    .unwrap_or(true);

                let list = self
                    .messages_by_channel
                    .entry(channel_id.clone())
                    .or_default();
                let is_new = upsert_message(list, message.clone());

                if is_active {
                    if was_at_bottom {
                        self.selected_message = Some(list.len().saturating_sub(1));
                        self.messages_pin_bottom = true;
                    }
                    if is_new {
                        self.bridge.send(ApiCommand::MarkRead {
                            channel_id,
                            ts: message.ts,
                        });
                    }
                } else if is_new {
                    let from_self = self
                        .workspace
                        .as_ref()
                        .zip(message.user_id.as_deref())
                        .map(|(w, uid)| w.user_id == uid)
                        .unwrap_or(false);
                    if !from_self {
                        self.send_desktop_notification(&channel_id, &message);
                        if let Some(ch) = self.channels.iter_mut().find(|c| c.id == channel_id) {
                            ch.unread_count = ch.unread_count.saturating_add(1);
                        } else {
                            // Brand-new DM or channel not in sidebar yet: track & refresh list
                            *self.pending_unreads.entry(channel_id).or_insert(0) += 1;
                            self.bridge.send(ApiCommand::RefreshChannels);
                        }
                    }
                }
            }
            ApiEvent::LiveReaction {
                channel_id,
                ts,
                name,
            } => {
                if let Some(list) = self.messages_by_channel.get_mut(&channel_id) {
                    if let Some(msg) = list.iter_mut().find(|m| m.ts == ts) {
                        if let Some(r) = msg.reactions.iter_mut().find(|r| r.name == name) {
                            r.count += 1;
                        } else {
                            msg.reactions.push(Reaction { name, count: 1 });
                        }
                    }
                }
            }
            ApiEvent::FileDownloaded { path, open_after } => {
                if open_after {
                    match open_external(&path.to_string_lossy()) {
                        Ok(()) => self.set_toast(format!("Opened {}", path.display()), false),
                        Err(e) => self.set_toast(e, true),
                    }
                } else {
                    self.set_toast(format!("Saved to {}", path.display()), false);
                }
            }
            ApiEvent::FileUploaded {
                channel_id,
                thread_ts,
                filename,
            } => {
                self.set_toast(format!("Uploaded {filename}"), false);
                if let Some(tts) = thread_ts {
                    self.bridge.send(ApiCommand::LoadReplies {
                        channel_id,
                        thread_ts: tts,
                        silent: true,
                    });
                } else {
                    self.bridge.send(ApiCommand::LoadHistory {
                        channel_id,
                        silent: true,
                    });
                }
            }
            ApiEvent::Error(err) => {
                if self.connection == ConnectionState::Connecting {
                    self.connection = ConnectionState::Disconnected;
                }
                self.loading_history = false;
                self.loading_older_history = false;
                if let Overlay::Search(modal) = &mut self.overlay {
                    modal.loading = false;
                }
                if let Some(t) = &mut self.thread {
                    t.loading = false;
                }
                self.set_toast(err, true);
            }
        }
    }

    pub fn select_channel(&mut self, channel_id: String, focus_composer: bool) {
        self.active_channel_id = Some(channel_id.clone());
        if let Some(ch) = self.channels.iter_mut().find(|c| c.id == channel_id) {
            ch.unread_count = 0;
        }
        self.pending_unreads.remove(&channel_id);
        self.config.last_channel_id = Some(channel_id.clone());
        let _ = save_config(&self.config);

        self.loading_history = !self.messages_by_channel.contains_key(&channel_id);
        let len = self
            .messages_by_channel
            .get(&channel_id)
            .map(|m| m.len())
            .unwrap_or(0);
        self.selected_message = if len > 0 { Some(len - 1) } else { None };
        self.messages_scroll_line = 0;
        self.messages_pin_bottom = true;
        self.thread = None;
        if focus_composer {
            self.focus = Focus::Composer;
        }
        self.bridge.send(ApiCommand::LoadHistory {
            channel_id,
            silent: false,
        });
    }

    pub fn open_thread_for_selected(&mut self) {
        let Some(ch_id) = self.active_channel_id.clone() else {
            return;
        };
        let Some(idx) = self.selected_message else {
            return;
        };
        let Some(msg) = self.active_messages().get(idx).cloned() else {
            return;
        };
        let thread_ts = msg.thread_ts.clone().unwrap_or_else(|| msg.ts.clone());
        if let Some(list) = self.messages_by_channel.get_mut(&ch_id) {
            if let Some(parent) = list.iter_mut().find(|m| m.ts == thread_ts) {
                parent.has_unread_replies = false;
            }
        }
        let remaining_threads = if let Some(parents) = self.unread_thread_parents.get_mut(&ch_id) {
            parents.retain(|p| p != &thread_ts);
            let rem = parents.len();
            if rem == 0 {
                self.unread_thread_parents.remove(&ch_id);
            }
            rem
        } else {
            0
        };
        if let Some(ch) = self.channels.iter_mut().find(|c| c.id == ch_id) {
            ch.unread_thread_count = remaining_threads;
        }
        self.thread = Some(ThreadView {
            channel_id: ch_id.clone(),
            thread_ts: thread_ts.clone(),
            messages: vec![msg],
            selected_message: Some(0),
            scroll_line: 0,
            pin_bottom: true,
            message_line_ranges: Vec::new(),
            input: String::new(),
            cursor: 0,
            loading: true,
        });
        self.focus = Focus::Thread;
        self.bridge.send(ApiCommand::LoadReplies {
            channel_id: ch_id,
            thread_ts,
            silent: false,
        });
    }

    pub fn open_attachments_for_selected(&mut self) {
        let Some(idx) = self.selected_message else {
            self.set_toast("No message selected.", true);
            return;
        };
        let Some(msg) = self.active_messages().get(idx).cloned() else {
            return;
        };

        let mut items = Vec::new();
        for f in msg.files {
            if !f.url_private.is_empty() {
                items.push(AttachmentItem::File(f));
            }
        }
        for url in extract_urls(&msg.text) {
            items.push(AttachmentItem::Link(url));
        }

        if items.is_empty() {
            self.set_toast("No links, images, or files in the selected message.", false);
            return;
        }
        self.overlay = Overlay::Attachments(AttachmentsModal { items, selected: 0 });
    }

    pub fn open_attachments_for_thread(&mut self) {
        let Some(thread) = &self.thread else {
            return;
        };
        let mut items = Vec::new();
        let mut seen_urls = Vec::new();

        // First check the currently highlighted thread message; if it has attachments/links,
        // show those immediately. Otherwise collect from all messages in the thread (newest first).
        let collect_msg =
            |msg: &Message, items: &mut Vec<AttachmentItem>, seen_urls: &mut Vec<String>| {
                for f in &msg.files {
                    if !f.url_private.is_empty() && !seen_urls.contains(&f.url_private) {
                        seen_urls.push(f.url_private.clone());
                        items.push(AttachmentItem::File(f.clone()));
                    }
                }
                for url in extract_urls(&msg.text) {
                    if !seen_urls.contains(&url) {
                        seen_urls.push(url.clone());
                        items.push(AttachmentItem::Link(url));
                    }
                }
            };

        if let Some(sel_idx) = thread.selected_message {
            if let Some(sel_msg) = thread.messages.get(sel_idx) {
                collect_msg(sel_msg, &mut items, &mut seen_urls);
            }
        }
        if items.is_empty() {
            for msg in thread.messages.iter().rev() {
                collect_msg(msg, &mut items, &mut seen_urls);
            }
        }
        if items.is_empty() {
            self.set_toast("No links, images, or files in this thread.", false);
            return;
        }
        self.overlay = Overlay::Attachments(AttachmentsModal { items, selected: 0 });
    }

    pub fn open_upload_modal(&mut self) {
        let Some(ch) = self.active_channel().cloned() else {
            self.set_toast("Select a channel or DM first to upload a file.", true);
            return;
        };
        let in_thread = self.focus == Focus::Thread && self.thread.is_some();
        let (channel_id, thread_ts, target_label) = if in_thread {
            let t = self.thread.as_ref().unwrap();
            (
                t.channel_id.clone(),
                Some(t.thread_ts.clone()),
                format!(
                    "{} {} (thread)",
                    ch.kind.prefix(),
                    ch.display_label(&self.users)
                ),
            )
        } else {
            (
                ch.id.clone(),
                None,
                format!("{} {}", ch.kind.prefix(), ch.display_label(&self.users)),
            )
        };
        self.overlay = Overlay::Upload(UploadModal {
            channel_id,
            target_label,
            thread_ts,
            active_field: 0,
            path_input: String::new(),
            path_cursor: 0,
            comment_input: String::new(),
            comment_cursor: 0,
        });
    }

    fn activate_attachment(&mut self, item: AttachmentItem, open_after: bool) {
        match item {
            AttachmentItem::Link(url) => match open_external(&url) {
                Ok(()) => self.set_toast(format!("Opened {url}"), false),
                Err(e) => self.set_toast(e, true),
            },
            AttachmentItem::File(file) => {
                let safe_name = sanitize_filename(&file.name);
                let dest = if open_after {
                    let base = dirs::cache_dir().unwrap_or_else(|| PathBuf::from("/tmp"));
                    let prefix = if file.id.is_empty() {
                        String::new()
                    } else {
                        format!("{}_", sanitize_filename(&file.id))
                    };
                    base.join("slackt")
                        .join("files")
                        .join(format!("{prefix}{safe_name}"))
                } else {
                    let dl = dirs::download_dir()
                        .or_else(dirs::home_dir)
                        .unwrap_or_else(|| PathBuf::from("."));
                    dl.join(&safe_name)
                };

                self.set_toast(
                    format!(
                        "{} {}…",
                        if open_after { "Opening" } else { "Downloading" },
                        file.name
                    ),
                    false,
                );
                self.bridge.send(ApiCommand::DownloadFile {
                    url: file.url_private,
                    dest,
                    open_after,
                });
            }
        }
    }

    pub fn handle_paste(&mut self, text: &str) {
        let clean = text.replace("\r\n", "\n").replace('\r', "\n");
        match &mut self.overlay {
            Overlay::Connect(modal) => {
                let single = clean.trim().replace('\n', "");
                match (modal.mode.clone(), modal.active_field) {
                    (_, 0) => insert_str_at(&mut modal.token_input, &mut modal.token_cursor, &single),
                    (AuthMode::OAuthToken, _) => {
                        insert_str_at(&mut modal.app_token_input, &mut modal.app_token_cursor, &single)
                    }
                    (AuthMode::SessionToken, _) => {
                        insert_str_at(&mut modal.cookie_input, &mut modal.cookie_cursor, &single)
                    }
                }
                return;
            }
            Overlay::QuickSwitch(modal) => {
                modal.query.push_str(clean.trim());
                modal.selected = 0;
                return;
            }
            Overlay::Reaction(modal) => {
                modal.input.push_str(clean.trim());
                return;
            }
            Overlay::Upload(modal) => {
                let single = clean.trim().replace('\n', "");
                if modal.active_field == 0 {
                    let cleaned = clean_pasted_path(&single);
                    insert_str_at(&mut modal.path_input, &mut modal.path_cursor, &cleaned);
                } else {
                    insert_str_at(&mut modal.comment_input, &mut modal.comment_cursor, &single);
                }
                return;
            }
            Overlay::EditMessage(modal) => {
                insert_str_at(&mut modal.input, &mut modal.cursor, &clean);
                return;
            }
            Overlay::Search(modal) => {
                let single = clean.trim().replace('\n', " ");
                insert_str_at(&mut modal.query, &mut modal.cursor, &single);
                modal.selected = 0;
                return;
            }
            Overlay::None => {}
            _ => return,
        }

        match self.focus {
            Focus::Composer => {
                insert_str_at(&mut self.composer, &mut self.composer_cursor, &clean);
            }
            Focus::Thread => {
                if let Some(thread) = &mut self.thread {
                    insert_str_at(&mut thread.input, &mut thread.cursor, &clean);
                }
            }
            Focus::Sidebar if self.sidebar_filtering => {
                self.sidebar_filter.push_str(clean.trim());
                self.sidebar_selected = 0;
            }
            _ => {}
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> LoopAction {
        // Global Ctrl+C opens quit confirmation (or confirms if already open)
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            if matches!(self.overlay, Overlay::ConfirmQuit) {
                let _ = save_config(&self.config);
                return LoopAction::Quit;
            }
            self.overlay = Overlay::ConfirmQuit;
            return LoopAction::Continue;
        }

        // Overlay modals consume all keys
        if !matches!(self.overlay, Overlay::None) {
            return self.handle_overlay_key(key);
        }

        // Global Ctrl+K quick channel switcher
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('k') {
            self.overlay = Overlay::QuickSwitch(QuickSwitchModal {
                query: String::new(),
                selected: 0,
            });
            return LoopAction::Continue;
        }

        // Global Ctrl+U file upload modal
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('u') {
            self.open_upload_modal();
            return LoopAction::Continue;
        }

        // Global Ctrl+F search messages modal
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('f') {
            self.open_search_modal();
            return LoopAction::Continue;
        }

        // Global Ctrl+N jump to next unread channel/DM
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('n') {
            self.jump_to_next_unread();
            return LoopAction::Continue;
        }

        // Global Ctrl+O open links/images/files (works in Thread, Composer, Messages, Sidebar)
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('o') {
            if self.focus == Focus::Thread && self.thread.is_some() {
                self.open_attachments_for_thread();
            } else {
                self.open_attachments_for_selected();
            }
            return LoopAction::Continue;
        }

        // Global Tab / BackTab focus cycling
        if key.code == KeyCode::Tab {
            self.cycle_focus(true);
            return LoopAction::Continue;
        }
        if key.code == KeyCode::BackTab {
            self.cycle_focus(false);
            return LoopAction::Continue;
        }

        match self.focus {
            Focus::Composer => self.handle_composer_key(key),
            Focus::Thread => self.handle_thread_key(key),
            Focus::Sidebar => self.handle_sidebar_key(key),
            Focus::Messages => self.handle_messages_key(key),
        }
    }

    fn cycle_focus(&mut self, forward: bool) {
        let has_thread = self.thread.is_some();
        self.focus = match (self.focus, forward, has_thread) {
            (Focus::Sidebar, true, _) => Focus::Messages,
            (Focus::Messages, true, _) => Focus::Composer,
            (Focus::Composer, true, true) => Focus::Thread,
            (Focus::Composer, true, false) => Focus::Sidebar,
            (Focus::Thread, true, _) => Focus::Sidebar,

            (Focus::Sidebar, false, true) => Focus::Thread,
            (Focus::Sidebar, false, false) => Focus::Composer,
            (Focus::Messages, false, _) => Focus::Sidebar,
            (Focus::Composer, false, _) => Focus::Messages,
            (Focus::Thread, false, _) => Focus::Composer,
        };
    }

    fn handle_sidebar_key(&mut self, key: KeyEvent) -> LoopAction {
        if self.sidebar_filtering {
            match key.code {
                KeyCode::Esc => {
                    self.sidebar_filter.clear();
                    self.sidebar_filtering = false;
                    self.sidebar_selected = 0;
                }
                KeyCode::Enter => {
                    self.sidebar_filtering = false;
                    self.open_selected_sidebar_channel();
                }
                KeyCode::Backspace => {
                    self.sidebar_filter.pop();
                    self.sidebar_selected = 0;
                }
                KeyCode::Char(c) => {
                    self.sidebar_filter.push(c);
                    self.sidebar_selected = 0;
                }
                _ => {}
            }
            return LoopAction::Continue;
        }

        let filtered = self.filtered_channel_indices();
        let len = filtered.len();

        match key.code {
            KeyCode::Char('q') => {
                self.overlay = Overlay::ConfirmQuit;
                return LoopAction::Continue;
            }
            KeyCode::Char('h') | KeyCode::Char('?') => {
                self.overlay = Overlay::Help { scroll: 0 };
            }
            KeyCode::Char('c') => {
                self.overlay = Overlay::Connect(ConnectModal::from_auth(self.config.auth.as_ref()));
            }
            KeyCode::Char('i') => {
                if self.active_channel().is_some() {
                    self.overlay = Overlay::ChannelInfo;
                }
            }
            KeyCode::Char('/') => {
                self.sidebar_filtering = true;
            }
            KeyCode::Char('o') => {
                self.open_attachments_for_selected();
            }
            KeyCode::Char('u') => {
                self.open_upload_modal();
            }
            KeyCode::Char('r') => {
                self.bridge.send(ApiCommand::RefreshChannels);
                self.trigger_unread_sync(false);
                self.trigger_presence_sync();
                self.set_toast("Refreshing channels, unreads & presence…", false);
            }
            KeyCode::Char('f') => {
                if let Some(&real_idx) = filtered.get(self.sidebar_selected) {
                    let id = self.channels[real_idx].id.clone();
                    self.toggle_favorite(id);
                }
            }
            KeyCode::Char('n') => {
                self.jump_to_next_unread();
            }
            KeyCode::Char('S') => {
                self.sort_unreads_first = !self.sort_unreads_first;
                self.sidebar_selected = 0;
                self.set_toast(
                    if self.sort_unreads_first {
                        "Sidebar sort: Unreads first"
                    } else {
                        "Sidebar sort: Default (by type)"
                    },
                    false,
                );
            }
            KeyCode::Char('N') => {
                self.config.notifications_enabled = !self.config.notifications_enabled;
                let _ = save_config(&self.config);
                self.set_toast(
                    if self.config.notifications_enabled {
                        "Desktop notifications: ON"
                    } else {
                        "Desktop notifications: OFF"
                    },
                    false,
                );
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if len > 0 {
                    self.sidebar_selected = (self.sidebar_selected + 1).min(len - 1);
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.sidebar_selected = self.sidebar_selected.saturating_sub(1);
            }
            KeyCode::PageDown => {
                if len > 0 {
                    self.sidebar_selected = (self.sidebar_selected + 10).min(len - 1);
                }
            }
            KeyCode::PageUp => {
                self.sidebar_selected = self.sidebar_selected.saturating_sub(10);
            }
            KeyCode::Home | KeyCode::Char('g') => {
                self.sidebar_selected = 0;
            }
            KeyCode::End | KeyCode::Char('G') => {
                if len > 0 {
                    self.sidebar_selected = len - 1;
                }
            }
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => {
                self.open_selected_sidebar_channel();
            }
            KeyCode::Esc => {
                if !self.sidebar_filter.is_empty() {
                    self.sidebar_filter.clear();
                    self.sidebar_selected = 0;
                }
            }
            _ => {}
        }
        LoopAction::Continue
    }

    fn open_selected_sidebar_channel(&mut self) {
        let filtered = self.filtered_channel_indices();
        if let Some(&real_idx) = filtered.get(self.sidebar_selected) {
            let id = self.channels[real_idx].id.clone();
            self.select_channel(id, true);
        }
    }

    fn handle_messages_key(&mut self, key: KeyEvent) -> LoopAction {
        let len = self.active_messages().len();
        match key.code {
            KeyCode::Char('q') => {
                self.overlay = Overlay::ConfirmQuit;
                return LoopAction::Continue;
            }
            KeyCode::Char('h') | KeyCode::Char('?') => {
                self.overlay = Overlay::Help { scroll: 0 };
            }
            KeyCode::Char('c') => {
                self.overlay = Overlay::Connect(ConnectModal::from_auth(self.config.auth.as_ref()));
            }
            KeyCode::Char('i') => {
                if self.active_channel().is_some() {
                    self.overlay = Overlay::ChannelInfo;
                }
            }
            KeyCode::Char('a') | KeyCode::Char('m') => {
                self.focus = Focus::Composer;
            }
            KeyCode::Left => {
                self.focus = Focus::Sidebar;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if len > 0 {
                    let cur = self.selected_message.unwrap_or(len - 1);
                    self.selected_message = Some((cur + 1).min(len - 1));
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if len > 0 {
                    let cur = self.selected_message.unwrap_or(len - 1);
                    let next = cur.saturating_sub(1);
                    self.selected_message = Some(next);
                    if next == 0 {
                        self.maybe_load_older_history();
                    }
                }
            }
            KeyCode::PageDown => {
                if len > 0 {
                    let cur = self.selected_message.unwrap_or(len - 1);
                    self.selected_message = Some((cur + 8).min(len - 1));
                }
            }
            KeyCode::PageUp => {
                if len > 0 {
                    let cur = self.selected_message.unwrap_or(len - 1);
                    let next = cur.saturating_sub(8);
                    self.selected_message = Some(next);
                    if next == 0 {
                        self.maybe_load_older_history();
                    }
                }
            }
            KeyCode::Home | KeyCode::Char('g') => {
                if len > 0 {
                    self.selected_message = Some(0);
                    self.maybe_load_older_history();
                }
            }
            KeyCode::End | KeyCode::Char('G') => {
                if len > 0 {
                    self.selected_message = Some(len - 1);
                }
            }
            KeyCode::Char('t') | KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => {
                self.open_thread_for_selected();
            }
            KeyCode::Char('e') => {
                if let (Some(ch_id), Some(idx)) =
                    (self.active_channel_id.clone(), self.selected_message)
                {
                    if let Some(msg) = self.active_messages().get(idx) {
                        self.overlay = Overlay::Reaction(ReactionModal {
                            channel_id: ch_id,
                            message_ts: msg.ts.clone(),
                            input: String::new(),
                            selected_preset: 0,
                        });
                    }
                }
            }
            KeyCode::Char('o') => {
                self.open_attachments_for_selected();
            }
            KeyCode::Char('u') => {
                self.open_upload_modal();
            }
            KeyCode::Char('r') => {
                if let Some(ch_id) = self.active_channel_id.clone() {
                    self.loading_history = true;
                    self.bridge.send(ApiCommand::LoadHistory {
                        channel_id: ch_id,
                        silent: false,
                    });
                }
            }
            KeyCode::Char('n') => {
                self.jump_to_next_unread();
            }
            KeyCode::Char('f') => {
                if let Some(id) = self.active_channel_id.clone() {
                    self.toggle_favorite(id);
                }
            }
            KeyCode::Char('N') => {
                self.config.notifications_enabled = !self.config.notifications_enabled;
                let _ = save_config(&self.config);
                self.set_toast(
                    if self.config.notifications_enabled {
                        "Desktop notifications: ON"
                    } else {
                        "Desktop notifications: OFF"
                    },
                    false,
                );
            }
            KeyCode::Char('y') => {
                self.copy_selected_message();
            }
            KeyCode::Char('E') => {
                self.open_edit_selected_message();
            }
            KeyCode::Char('D') => {
                self.open_delete_selected_message();
            }
            _ => {}
        }
        LoopAction::Continue
    }

    fn handle_composer_key(&mut self, key: KeyEvent) -> LoopAction {
        match key.code {
            KeyCode::Esc => {
                self.focus = Focus::Messages;
            }
            KeyCode::Enter => {
                if key.modifiers.contains(KeyModifiers::SHIFT)
                    || key.modifiers.contains(KeyModifiers::ALT)
                {
                    insert_char_at(&mut self.composer, &mut self.composer_cursor, '\n');
                } else {
                    let text = self.composer.trim().to_string();
                    if !text.is_empty() {
                        if let Some(ch_id) = self.active_channel_id.clone() {
                            self.composer.clear();
                            self.composer_cursor = 0;
                            self.bridge.send(ApiCommand::SendMessage {
                                channel_id: ch_id,
                                text,
                                thread_ts: None,
                            });
                        } else {
                            self.set_toast("Select a channel first.", true);
                        }
                    }
                }
            }
            KeyCode::Backspace => {
                backspace_at(&mut self.composer, &mut self.composer_cursor);
            }
            KeyCode::Delete => {
                delete_at(&mut self.composer, self.composer_cursor);
            }
            KeyCode::Left => {
                self.composer_cursor = self.composer_cursor.saturating_sub(1);
            }
            KeyCode::Right => {
                let max = self.composer.chars().count();
                self.composer_cursor = (self.composer_cursor + 1).min(max);
            }
            KeyCode::Home => {
                self.composer_cursor = 0;
            }
            KeyCode::End => {
                self.composer_cursor = self.composer.chars().count();
            }
            KeyCode::Char('j') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                insert_char_at(&mut self.composer, &mut self.composer_cursor, '\n');
            }
            KeyCode::Char(c) => {
                if !key.modifiers.contains(KeyModifiers::CONTROL) {
                    insert_char_at(&mut self.composer, &mut self.composer_cursor, c);
                }
            }
            _ => {}
        }
        LoopAction::Continue
    }

    fn handle_thread_key(&mut self, key: KeyEvent) -> LoopAction {
        let Some(thread) = &mut self.thread else {
            self.focus = Focus::Messages;
            return LoopAction::Continue;
        };

        match key.code {
            KeyCode::Esc => {
                self.thread = None;
                self.focus = Focus::Messages;
            }
            KeyCode::Enter => {
                if key.modifiers.contains(KeyModifiers::SHIFT)
                    || key.modifiers.contains(KeyModifiers::ALT)
                {
                    insert_char_at(&mut thread.input, &mut thread.cursor, '\n');
                } else {
                    let text = thread.input.trim().to_string();
                    if !text.is_empty() {
                        let ch_id = thread.channel_id.clone();
                        let tts = thread.thread_ts.clone();
                        thread.input.clear();
                        thread.cursor = 0;
                        self.bridge.send(ApiCommand::SendMessage {
                            channel_id: ch_id,
                            text,
                            thread_ts: Some(tts),
                        });
                    }
                }
            }
            KeyCode::Up => {
                let len = thread.messages.len();
                if len > 0 {
                    let cur = thread.selected_message.unwrap_or(len - 1);
                    thread.selected_message = Some(cur.saturating_sub(1));
                }
            }
            KeyCode::Down => {
                let len = thread.messages.len();
                if len > 0 {
                    let cur = thread.selected_message.unwrap_or(len - 1);
                    thread.selected_message = Some((cur + 1).min(len - 1));
                }
            }
            KeyCode::PageUp => {
                let len = thread.messages.len();
                if len > 0 {
                    let cur = thread.selected_message.unwrap_or(len - 1);
                    thread.selected_message = Some(cur.saturating_sub(5));
                }
            }
            KeyCode::PageDown => {
                let len = thread.messages.len();
                if len > 0 {
                    let cur = thread.selected_message.unwrap_or(len - 1);
                    thread.selected_message = Some((cur + 5).min(len - 1));
                }
            }
            KeyCode::Char('y') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                let text = thread
                    .selected_message
                    .and_then(|i| thread.messages.get(i))
                    .map(|m| m.formatted_text(&self.users));
                if let Some(t) = text {
                    match copy_text_to_clipboard(&t) {
                        Ok(()) => self.set_toast("Copied thread message to clipboard", false),
                        Err(e) => self.set_toast(e, true),
                    }
                }
            }
            KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if let Some(msg) = thread
                    .selected_message
                    .and_then(|i| thread.messages.get(i))
                    .cloned()
                {
                    let ch_id = thread.channel_id.clone();
                    self.overlay = Overlay::Reaction(ReactionModal {
                        channel_id: ch_id,
                        message_ts: msg.ts,
                        input: String::new(),
                        selected_preset: 0,
                    });
                }
            }
            KeyCode::Backspace => {
                backspace_at(&mut thread.input, &mut thread.cursor);
            }
            KeyCode::Delete => {
                delete_at(&mut thread.input, thread.cursor);
            }
            KeyCode::Left => {
                thread.cursor = thread.cursor.saturating_sub(1);
            }
            KeyCode::Right => {
                let max = thread.input.chars().count();
                thread.cursor = (thread.cursor + 1).min(max);
            }
            KeyCode::Char('j') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                insert_char_at(&mut thread.input, &mut thread.cursor, '\n');
            }
            KeyCode::Char(c) => {
                if !key.modifiers.contains(KeyModifiers::CONTROL) {
                    insert_char_at(&mut thread.input, &mut thread.cursor, c);
                }
            }
            _ => {}
        }
        LoopAction::Continue
    }

    fn handle_overlay_key(&mut self, key: KeyEvent) -> LoopAction {
        match &mut self.overlay {
            Overlay::Help { scroll } => match key.code {
                KeyCode::Esc | KeyCode::Char('h') | KeyCode::Char('?') | KeyCode::Char('q') => {
                    self.overlay = Overlay::None;
                }
                KeyCode::Down | KeyCode::Char('j') => *scroll = scroll.saturating_add(1),
                KeyCode::Up | KeyCode::Char('k') => *scroll = scroll.saturating_sub(1),
                KeyCode::PageDown => *scroll = scroll.saturating_add(8),
                KeyCode::PageUp => *scroll = scroll.saturating_sub(8),
                _ => {}
            },
            Overlay::ChannelInfo => match key.code {
                KeyCode::Esc | KeyCode::Char('i') | KeyCode::Enter | KeyCode::Char('q') => {
                    self.overlay = Overlay::None;
                }
                _ => {}
            },
            Overlay::EditMessage(modal) => match key.code {
                KeyCode::Esc => {
                    self.overlay = Overlay::None;
                }
                KeyCode::Left => {
                    modal.cursor = modal.cursor.saturating_sub(1);
                }
                KeyCode::Right => {
                    modal.cursor = (modal.cursor + 1).min(modal.input.chars().count());
                }
                KeyCode::Home => {
                    modal.cursor = 0;
                }
                KeyCode::End => {
                    modal.cursor = modal.input.chars().count();
                }
                KeyCode::Backspace => {
                    backspace_at(&mut modal.input, &mut modal.cursor);
                }
                KeyCode::Delete => {
                    delete_at(&mut modal.input, modal.cursor);
                }
                KeyCode::Enter
                    if key.modifiers.contains(KeyModifiers::SHIFT)
                        || key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    insert_char_at(&mut modal.input, &mut modal.cursor, '\n');
                }
                KeyCode::Enter => {
                    let text = modal.input.trim().to_string();
                    if text.is_empty() {
                        self.set_toast("Message cannot be empty (press D to delete).", true);
                        return LoopAction::Continue;
                    }
                    let ch_id = modal.channel_id.clone();
                    let ts = modal.ts.clone();
                    self.overlay = Overlay::None;
                    self.bridge.send(ApiCommand::UpdateMessage {
                        channel_id: ch_id,
                        ts,
                        text,
                    });
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    insert_char_at(&mut modal.input, &mut modal.cursor, c);
                }
                _ => {}
            },
            Overlay::ConfirmDelete(modal) => match key.code {
                KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => {
                    self.overlay = Overlay::None;
                }
                KeyCode::Enter | KeyCode::Char('y') | KeyCode::Char('Y') => {
                    let ch_id = modal.channel_id.clone();
                    let ts = modal.ts.clone();
                    self.overlay = Overlay::None;
                    self.bridge.send(ApiCommand::DeleteMessage {
                        channel_id: ch_id,
                        ts,
                    });
                }
                _ => {}
            },
            Overlay::Search(_) => {
                let (query, workspace_mode, selected, remote_hits) =
                    if let Overlay::Search(m) = &self.overlay {
                        (
                            m.query.clone(),
                            m.workspace_mode,
                            m.selected,
                            m.remote_hits.clone(),
                        )
                    } else {
                        return LoopAction::Continue;
                    };
                let hits = if workspace_mode {
                    remote_hits
                } else {
                    self.search_local_hits(&query)
                };

                match key.code {
                    KeyCode::Esc => {
                        self.overlay = Overlay::None;
                    }
                    KeyCode::F(2) => {
                        if let Overlay::Search(m) = &mut self.overlay {
                            m.workspace_mode = !m.workspace_mode;
                            m.selected = 0;
                            m.loading = false;
                        }
                    }
                    KeyCode::Char('w') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        if let Overlay::Search(m) = &mut self.overlay {
                            m.workspace_mode = !m.workspace_mode;
                            m.selected = 0;
                            m.loading = false;
                        }
                    }
                    KeyCode::Down => {
                        if let Overlay::Search(m) = &mut self.overlay {
                            if !hits.is_empty() {
                                m.selected = (m.selected + 1).min(hits.len() - 1);
                            }
                        }
                    }
                    KeyCode::Up => {
                        if let Overlay::Search(m) = &mut self.overlay {
                            m.selected = m.selected.saturating_sub(1);
                        }
                    }
                    KeyCode::Left => {
                        if let Overlay::Search(m) = &mut self.overlay {
                            m.cursor = m.cursor.saturating_sub(1);
                        }
                    }
                    KeyCode::Right => {
                        if let Overlay::Search(m) = &mut self.overlay {
                            m.cursor = (m.cursor + 1).min(m.query.chars().count());
                        }
                    }
                    KeyCode::Backspace => {
                        if let Overlay::Search(m) = &mut self.overlay {
                            backspace_at(&mut m.query, &mut m.cursor);
                            m.selected = 0;
                        }
                    }
                    KeyCode::Enter => {
                        if workspace_mode && hits.is_empty() {
                            let q = query.trim().to_string();
                            if !q.is_empty() {
                                if let Overlay::Search(m) = &mut self.overlay {
                                    m.loading = true;
                                }
                                self.bridge.send(ApiCommand::SearchMessages { query: q });
                            }
                        } else if let Some(hit) = hits.get(selected).cloned() {
                            self.overlay = Overlay::None;
                            if self.active_channel_id.as_deref() == Some(hit.channel_id.as_str()) {
                                if let Some(pos) = self
                                    .active_messages()
                                    .iter()
                                    .position(|m| m.ts == hit.ts)
                                {
                                    self.selected_message = Some(pos);
                                    self.messages_pin_bottom = false;
                                }
                                self.focus = Focus::Messages;
                            } else {
                                self.pending_jump_ts = Some(hit.ts);
                                self.select_channel(hit.channel_id, false);
                                self.focus = Focus::Messages;
                            }
                        }
                    }
                    KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                        if let Overlay::Search(m) = &mut self.overlay {
                            insert_char_at(&mut m.query, &mut m.cursor, c);
                            m.selected = 0;
                            if m.workspace_mode {
                                m.remote_hits.clear();
                            }
                        }
                    }
                    _ => {}
                }
            }
            Overlay::ConfirmQuit => match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                    let _ = save_config(&self.config);
                    return LoopAction::Quit;
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc | KeyCode::Char('q') => {
                    self.overlay = Overlay::None;
                }
                _ => {}
            },
            Overlay::Attachments(modal) => {
                let len = modal.items.len();
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('o') => {
                        self.overlay = Overlay::None;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if len > 0 {
                            modal.selected = (modal.selected + 1).min(len - 1);
                        }
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        modal.selected = modal.selected.saturating_sub(1);
                    }
                    KeyCode::Enter => {
                        if let Some(item) = modal.items.get(modal.selected).cloned() {
                            self.overlay = Overlay::None;
                            self.activate_attachment(item, true);
                        }
                    }
                    KeyCode::Char('d') => {
                        if let Some(item) = modal.items.get(modal.selected).cloned() {
                            self.overlay = Overlay::None;
                            self.activate_attachment(item, false);
                        }
                    }
                    _ => {}
                }
            }
            Overlay::QuickSwitch(modal) => {
                let matches = quick_switch_matches(&self.channels, &self.users, &modal.query);
                match key.code {
                    KeyCode::Esc => {
                        self.overlay = Overlay::None;
                    }
                    KeyCode::Down => {
                        if !matches.is_empty() {
                            modal.selected = (modal.selected + 1).min(matches.len() - 1);
                        }
                    }
                    KeyCode::Up => {
                        modal.selected = modal.selected.saturating_sub(1);
                    }
                    KeyCode::Backspace => {
                        modal.query.pop();
                        modal.selected = 0;
                    }
                    KeyCode::Enter => {
                        if let Some(&real_idx) = matches.get(modal.selected) {
                            let id = self.channels[real_idx].id.clone();
                            self.overlay = Overlay::None;
                            self.select_channel(id, true);
                        }
                    }
                    KeyCode::Char(c) => {
                        if !key.modifiers.contains(KeyModifiers::CONTROL) {
                            modal.query.push(c);
                            modal.selected = 0;
                        }
                    }
                    _ => {}
                }
            }
            Overlay::Reaction(modal) => match key.code {
                KeyCode::Esc => {
                    self.overlay = Overlay::None;
                }
                KeyCode::Left => {
                    modal.selected_preset = modal.selected_preset.saturating_sub(1);
                }
                KeyCode::Right => {
                    modal.selected_preset =
                        (modal.selected_preset + 1).min(REACTION_PRESETS.len() - 1);
                }
                KeyCode::Backspace => {
                    modal.input.pop();
                }
                KeyCode::Enter => {
                    let name = if !modal.input.trim().is_empty() {
                        modal.input.trim().trim_matches(':').to_string()
                    } else {
                        REACTION_PRESETS[modal.selected_preset].0.to_string()
                    };
                    let ch_id = modal.channel_id.clone();
                    let ts = modal.message_ts.clone();
                    self.overlay = Overlay::None;
                    self.bridge.send(ApiCommand::AddReaction {
                        channel_id: ch_id,
                        ts,
                        name,
                    });
                }
                KeyCode::Char(c) => {
                    if !key.modifiers.contains(KeyModifiers::CONTROL) {
                        modal.input.push(c);
                    }
                }
                _ => {}
            },
            Overlay::Upload(modal) => match key.code {
                KeyCode::Esc => {
                    self.overlay = Overlay::None;
                }
                KeyCode::Tab | KeyCode::BackTab | KeyCode::Down | KeyCode::Up => {
                    modal.active_field = (modal.active_field + 1) % 2;
                }
                KeyCode::F(3) => match pick_file_native() {
                    Ok(Some(p)) => {
                        modal.path_input = p.to_string_lossy().to_string();
                        modal.path_cursor = modal.path_input.chars().count();
                        modal.active_field = 1;
                    }
                    Ok(None) => {}
                    Err(e) => {
                        self.set_toast(e, true);
                    }
                },
                KeyCode::F(4) => match grab_clipboard_image() {
                    Ok((p, msg)) => {
                        modal.path_input = p.to_string_lossy().to_string();
                        modal.path_cursor = modal.path_input.chars().count();
                        modal.active_field = 1;
                        self.set_toast(msg, false);
                    }
                    Err(e) => {
                        self.set_toast(e, true);
                    }
                },
                KeyCode::Char('b') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    match pick_file_native() {
                        Ok(Some(p)) => {
                            modal.path_input = p.to_string_lossy().to_string();
                            modal.path_cursor = modal.path_input.chars().count();
                            modal.active_field = 1;
                        }
                        Ok(None) => {}
                        Err(e) => {
                            self.set_toast(e, true);
                        }
                    }
                }
                KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    match grab_clipboard_image() {
                        Ok((p, msg)) => {
                            modal.path_input = p.to_string_lossy().to_string();
                            modal.path_cursor = modal.path_input.chars().count();
                            modal.active_field = 1;
                            self.set_toast(msg, false);
                        }
                        Err(e) => {
                            self.set_toast(e, true);
                        }
                    }
                }
                KeyCode::Left => {
                    if modal.active_field == 0 {
                        modal.path_cursor = modal.path_cursor.saturating_sub(1);
                    } else {
                        modal.comment_cursor = modal.comment_cursor.saturating_sub(1);
                    }
                }
                KeyCode::Right => {
                    if modal.active_field == 0 {
                        modal.path_cursor = (modal.path_cursor + 1).min(modal.path_input.chars().count());
                    } else {
                        modal.comment_cursor =
                            (modal.comment_cursor + 1).min(modal.comment_input.chars().count());
                    }
                }
                KeyCode::Home => {
                    if modal.active_field == 0 {
                        modal.path_cursor = 0;
                    } else {
                        modal.comment_cursor = 0;
                    }
                }
                KeyCode::End => {
                    if modal.active_field == 0 {
                        modal.path_cursor = modal.path_input.chars().count();
                    } else {
                        modal.comment_cursor = modal.comment_input.chars().count();
                    }
                }
                KeyCode::Backspace => {
                    if modal.active_field == 0 {
                        backspace_at(&mut modal.path_input, &mut modal.path_cursor);
                    } else {
                        backspace_at(&mut modal.comment_input, &mut modal.comment_cursor);
                    }
                }
                KeyCode::Delete => {
                    if modal.active_field == 0 {
                        delete_at(&mut modal.path_input, modal.path_cursor);
                    } else {
                        delete_at(&mut modal.comment_input, modal.comment_cursor);
                    }
                }
                KeyCode::Enter => {
                    let resolved = resolve_upload_path(&modal.path_input);
                    if !resolved.is_file() {
                        self.set_toast(
                            format!("File not found: {}", resolved.display()),
                            true,
                        );
                        return LoopAction::Continue;
                    }
                    let ch_id = modal.channel_id.clone();
                    let thread_ts = modal.thread_ts.clone();
                    let comment = {
                        let c = modal.comment_input.trim();
                        if c.is_empty() {
                            None
                        } else {
                            Some(c.to_string())
                        }
                    };
                    let name = resolved
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("file")
                        .to_string();
                    self.overlay = Overlay::None;
                    self.set_toast(format!("Uploading {name}…"), false);
                    self.bridge.send(ApiCommand::UploadFile {
                        channel_id: ch_id,
                        path: resolved,
                        comment,
                        thread_ts,
                    });
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    if modal.active_field == 0 {
                        insert_char_at(&mut modal.path_input, &mut modal.path_cursor, c);
                    } else {
                        insert_char_at(&mut modal.comment_input, &mut modal.comment_cursor, c);
                    }
                }
                _ => {}
            },
            Overlay::Connect(modal) => match key.code {
                KeyCode::Esc => {
                    self.overlay = Overlay::None;
                }
                KeyCode::F(2) => {
                    modal.mode = match modal.mode {
                        AuthMode::OAuthToken => AuthMode::SessionToken,
                        AuthMode::SessionToken => AuthMode::OAuthToken,
                    };
                    modal.active_field = 0;
                }
                KeyCode::Tab | KeyCode::Down => {
                    modal.active_field = (modal.active_field + 1) % 2;
                }
                KeyCode::BackTab | KeyCode::Up => {
                    modal.active_field = (modal.active_field + 1) % 2;
                }
                KeyCode::Left => match (modal.mode.clone(), modal.active_field) {
                    (_, 0) => modal.token_cursor = modal.token_cursor.saturating_sub(1),
                    (AuthMode::OAuthToken, _) => {
                        modal.app_token_cursor = modal.app_token_cursor.saturating_sub(1);
                    }
                    (AuthMode::SessionToken, _) => {
                        modal.cookie_cursor = modal.cookie_cursor.saturating_sub(1);
                    }
                },
                KeyCode::Right => match (modal.mode.clone(), modal.active_field) {
                    (_, 0) => {
                        let max = modal.token_input.chars().count();
                        modal.token_cursor = (modal.token_cursor + 1).min(max);
                    }
                    (AuthMode::OAuthToken, _) => {
                        let max = modal.app_token_input.chars().count();
                        modal.app_token_cursor = (modal.app_token_cursor + 1).min(max);
                    }
                    (AuthMode::SessionToken, _) => {
                        let max = modal.cookie_input.chars().count();
                        modal.cookie_cursor = (modal.cookie_cursor + 1).min(max);
                    }
                },
                KeyCode::Backspace => match (modal.mode.clone(), modal.active_field) {
                    (_, 0) => backspace_at(&mut modal.token_input, &mut modal.token_cursor),
                    (AuthMode::OAuthToken, _) => {
                        backspace_at(&mut modal.app_token_input, &mut modal.app_token_cursor);
                    }
                    (AuthMode::SessionToken, _) => {
                        backspace_at(&mut modal.cookie_input, &mut modal.cookie_cursor);
                    }
                },
                KeyCode::Enter => {
                    let auth = match modal.mode {
                        AuthMode::OAuthToken => AuthConfig::oauth(
                            modal.token_input.clone(),
                            Some(modal.app_token_input.clone()),
                        ),
                        AuthMode::SessionToken => {
                            AuthConfig::session(modal.token_input.clone(), modal.cookie_input.clone())
                        }
                    };
                    if !auth.is_valid() {
                        self.set_toast(
                            "Please fill in the required token (and `d` cookie for Session mode).",
                            true,
                        );
                    } else {
                        self.config.auth = Some(auth.clone());
                        let _ = save_config(&self.config);
                        self.auth_mode_label = auth.mode_label().to_string();
                        self.connection = ConnectionState::Connecting;
                        self.bridge.send(ApiCommand::Connect(auth));
                        self.set_toast("Connecting to Slack…", false);
                    }
                }
                KeyCode::Char(c) => {
                    if key.modifiers.contains(KeyModifiers::CONTROL) && c == 't' {
                        modal.mode = match modal.mode {
                            AuthMode::OAuthToken => AuthMode::SessionToken,
                            AuthMode::SessionToken => AuthMode::OAuthToken,
                        };
                        modal.active_field = 0;
                    } else if !key.modifiers.contains(KeyModifiers::CONTROL) {
                        match (modal.mode.clone(), modal.active_field) {
                            (_, 0) => {
                                insert_char_at(&mut modal.token_input, &mut modal.token_cursor, c);
                            }
                            (AuthMode::OAuthToken, _) => {
                                insert_char_at(
                                    &mut modal.app_token_input,
                                    &mut modal.app_token_cursor,
                                    c,
                                );
                            }
                            (AuthMode::SessionToken, _) => {
                                insert_char_at(
                                    &mut modal.cookie_input,
                                    &mut modal.cookie_cursor,
                                    c,
                                );
                            }
                        }
                    }
                }
                _ => {}
            },
            Overlay::None => {}
        }
        LoopAction::Continue
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent) {
        if !matches!(self.overlay, Overlay::None) {
            if let Overlay::Help { scroll } = &mut self.overlay {
                match mouse.kind {
                    MouseEventKind::ScrollDown => *scroll = scroll.saturating_add(3),
                    MouseEventKind::ScrollUp => *scroll = scroll.saturating_sub(3),
                    _ => {}
                }
            }
            return;
        }

        let col = mouse.column;
        let row = mouse.row;

        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if rect_contains(self.sidebar_list_area, col, row) {
                    self.focus = Focus::Sidebar;
                    let rel_row = (row - self.sidebar_list_area.y) as usize;
                    let visual_idx = self.sidebar_list_state.offset() + rel_row;
                    let rows = self.sidebar_rows();
                    if let Some(&SidebarRow::Channel(real_idx)) = rows.get(visual_idx) {
                        if let Some(pos) = self
                            .filtered_channel_indices()
                            .iter()
                            .position(|&fi| fi == real_idx)
                        {
                            self.sidebar_selected = pos;
                        }
                        let id = self.channels[real_idx].id.clone();
                        self.select_channel(id, false);
                    }
                } else if rect_contains(self.sidebar_area, col, row) {
                    self.focus = Focus::Sidebar;
                } else if rect_contains(self.composer_area, col, row) {
                    self.focus = Focus::Composer;
                } else if rect_contains(self.messages_area, col, row) {
                    self.focus = Focus::Messages;
                    if rect_contains(self.messages_inner_area, col, row) {
                        let clicked_line =
                            self.messages_scroll_line + (row - self.messages_inner_area.y) as usize;
                        if let Some(&(msg_idx, _, _)) = self
                            .message_line_ranges
                            .iter()
                            .find(|&&(_, start, end)| clicked_line >= start && clicked_line < end)
                        {
                            self.selected_message = Some(msg_idx);
                            if mouse.modifiers.contains(KeyModifiers::CONTROL) {
                                self.open_attachments_for_selected();
                            }
                        }
                    }
                } else if rect_contains(self.thread_area, col, row) && self.thread.is_some() {
                    self.focus = Focus::Thread;
                    if rect_contains(self.thread_messages_area, col, row) {
                        if let Some(t) = &mut self.thread {
                            let clicked_line =
                                t.scroll_line + (row - self.thread_messages_area.y) as usize;
                            if let Some(&(msg_idx, _, _)) = t
                                .message_line_ranges
                                .iter()
                                .find(|&&(_, start, end)| clicked_line >= start && clicked_line < end)
                            {
                                t.selected_message = Some(msg_idx);
                                if mouse.modifiers.contains(KeyModifiers::CONTROL) {
                                    self.open_attachments_for_thread();
                                }
                            }
                        }
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Right) => {
                if rect_contains(self.thread_area, col, row) && self.thread.is_some() {
                    self.focus = Focus::Thread;
                    if rect_contains(self.thread_messages_area, col, row) {
                        if let Some(t) = &mut self.thread {
                            let clicked_line =
                                t.scroll_line + (row - self.thread_messages_area.y) as usize;
                            if let Some(&(msg_idx, _, _)) = t
                                .message_line_ranges
                                .iter()
                                .find(|&&(_, start, end)| clicked_line >= start && clicked_line < end)
                            {
                                t.selected_message = Some(msg_idx);
                            }
                        }
                    }
                    self.open_attachments_for_thread();
                } else if rect_contains(self.messages_inner_area, col, row) {
                    self.focus = Focus::Messages;
                    let clicked_line =
                        self.messages_scroll_line + (row - self.messages_inner_area.y) as usize;
                    if let Some(&(msg_idx, _, _)) = self
                        .message_line_ranges
                        .iter()
                        .find(|&&(_, start, end)| clicked_line >= start && clicked_line < end)
                    {
                        self.selected_message = Some(msg_idx);
                        self.open_attachments_for_selected();
                    }
                }
            }
            MouseEventKind::ScrollUp => {
                if rect_contains(self.sidebar_area, col, row) {
                    self.sidebar_selected = self.sidebar_selected.saturating_sub(2);
                } else if rect_contains(self.messages_area, col, row) {
                    let len = self.active_messages().len();
                    if len > 0 {
                        let cur = self.selected_message.unwrap_or(len - 1);
                        let next = cur.saturating_sub(2);
                        self.selected_message = Some(next);
                        if next == 0 {
                            self.maybe_load_older_history();
                        }
                    }
                } else if rect_contains(self.thread_area, col, row) {
                    if let Some(t) = &mut self.thread {
                        let len = t.messages.len();
                        if len > 0 {
                            let cur = t.selected_message.unwrap_or(len - 1);
                            t.selected_message = Some(cur.saturating_sub(1));
                        }
                    }
                }
            }
            MouseEventKind::ScrollDown => {
                if rect_contains(self.sidebar_area, col, row) {
                    let len = self.filtered_channel_indices().len();
                    if len > 0 {
                        self.sidebar_selected = (self.sidebar_selected + 2).min(len - 1);
                    }
                } else if rect_contains(self.messages_area, col, row) {
                    let len = self.active_messages().len();
                    if len > 0 {
                        let cur = self.selected_message.unwrap_or(len - 1);
                        self.selected_message = Some((cur + 2).min(len - 1));
                    }
                } else if rect_contains(self.thread_area, col, row) {
                    if let Some(t) = &mut self.thread {
                        let len = t.messages.len();
                        if len > 0 {
                            let cur = t.selected_message.unwrap_or(len - 1);
                            t.selected_message = Some((cur + 1).min(len - 1));
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

pub fn quick_switch_matches(
    channels: &[Channel],
    users: &HashMap<String, User>,
    query: &str,
) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    channels
        .iter()
        .enumerate()
        .filter(|(_, ch)| {
            if q.is_empty() {
                true
            } else {
                ch.display_label(users).to_lowercase().contains(&q)
                    || ch.name.to_lowercase().contains(&q)
            }
        })
        .map(|(i, _)| i)
        .collect()
}

fn rect_contains(r: Rect, col: u16, row: u16) -> bool {
    r.width > 0
        && r.height > 0
        && col >= r.x
        && col < r.x.saturating_add(r.width)
        && row >= r.y
        && row < r.y.saturating_add(r.height)
}

fn byte_index_at_char(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}

fn insert_char_at(s: &mut String, cursor: &mut usize, c: char) {
    let b = byte_index_at_char(s, *cursor);
    s.insert(b, c);
    *cursor += 1;
}

fn insert_str_at(s: &mut String, cursor: &mut usize, text: &str) {
    let b = byte_index_at_char(s, *cursor);
    s.insert_str(b, text);
    *cursor += text.chars().count();
}

fn backspace_at(s: &mut String, cursor: &mut usize) {
    if *cursor == 0 {
        return;
    }
    let start = byte_index_at_char(s, *cursor - 1);
    let end = byte_index_at_char(s, *cursor);
    s.replace_range(start..end, "");
    *cursor -= 1;
}

fn delete_at(s: &mut String, cursor: usize) {
    let len = s.chars().count();
    if cursor >= len {
        return;
    }
    let start = byte_index_at_char(s, cursor);
    let end = byte_index_at_char(s, cursor + 1);
    s.replace_range(start..end, "");
}

/// Inserts a message if its `ts` is not already present, or updates it in-place if edited.
/// Returns `true` if a brand-new message was inserted.
fn upsert_message(list: &mut Vec<Message>, msg: Message) -> bool {
    if let Some(existing) = list.iter_mut().find(|m| m.ts == msg.ts) {
        *existing = msg;
        false
    } else {
        list.push(msg);
        true
    }
}

fn sanitize_filename(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = clean.trim_matches('.');
    if trimmed.is_empty() {
        "slack_file".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Copies UTF-8 text to the system clipboard (`wl-copy`, `xclip`, `xsel`, or `pbcopy`).
fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
    use std::io::Write;
    let candidates: &[(&str, &[&str])] = &[
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--input"]),
        ("pbcopy", &[]),
    ];
    for (bin, args) in candidates {
        if let Ok(mut child) = Command::new(bin)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            if let Ok(status) = child.wait() {
                if status.success() {
                    return Ok(());
                }
            }
        }
    }
    Err("Clipboard tool not found (install `wl-clipboard` or `xclip`).".to_string())
}

fn open_external(target: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let launcher = "open";
    #[cfg(not(target_os = "macos"))]
    let launcher = "xdg-open";

    Command::new(launcher)
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to launch `{launcher}`: {e}"))
}

/// Cleans pasted or drag-and-dropped paths (`'...'`, `"..."`, `file://...`, `%20`).
pub fn clean_pasted_path(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    if (s.starts_with('\'') && s.ends_with('\'')) || (s.starts_with('"') && s.ends_with('"')) {
        if s.len() >= 2 {
            s = s[1..s.len() - 1].to_string();
        }
    }
    if let Some(stripped) = s.strip_prefix("file://") {
        s = stripped.replace("%20", " ");
    }
    s
}

/// Expands leading `~/` and strips quotes/`file://` to produce a filesystem `PathBuf`.
pub fn resolve_upload_path(raw: &str) -> PathBuf {
    let cleaned = clean_pasted_path(raw);
    if let Some(rest) = cleaned.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(cleaned)
}

/// Opens a native OS file picker (`zenity` or `kdialog` on Linux; `osascript` on macOS).
fn pick_file_native() -> Result<Option<PathBuf>, String> {
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("osascript")
            .args(["-e", "POSIX path of (choose file)"])
            .output()
            .map_err(|e| format!("File picker failed: {e}"))?;
        if out.status.success() {
            let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok((!p.is_empty()).then(|| PathBuf::from(p)));
        }
        return Ok(None);
    }

    #[cfg(not(target_os = "macos"))]
    {
        for (bin, args) in [
            ("zenity", vec!["--file-selection", "--title=Select file to upload to Slack"]),
            ("kdialog", vec!["--getopenfilename", "."]),
        ] {
            if let Ok(out) = Command::new(bin).args(&args).output() {
                if out.status.success() {
                    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    return Ok((!p.is_empty()).then(|| PathBuf::from(p)));
                } else {
                    // User cancelled the dialog
                    return Ok(None);
                }
            }
        }
        Err("No native file picker found (install `zenity` or `kdialog`, or paste/drag a path).".to_string())
    }
}

/// Captures a PNG image from the system clipboard (`wl-paste`, `xclip`, or GTK4 via `python3`),
/// or falls back to the most recent Ubuntu/GNOME screenshot in `~/Pictures/Screenshots`.
fn grab_clipboard_image() -> Result<(PathBuf, String), String> {
    let mut png_bytes: Option<Vec<u8>> = None;

    for (bin, args) in [
        ("wl-paste", vec!["--no-newline", "--type", "image/png"]),
        ("xclip", vec!["-selection", "clipboard", "-t", "image/png", "-o"]),
    ] {
        if let Ok(out) = Command::new(bin).args(&args).output() {
            if out.status.success() && !out.stdout.is_empty() {
                png_bytes = Some(out.stdout);
                break;
            }
        }
    }

    if png_bytes.is_none() {
        png_bytes = grab_clipboard_image_gtk4();
    }

    if let Some(bytes) = png_bytes {
        let base = dirs::cache_dir().unwrap_or_else(|| PathBuf::from("/tmp"));
        let dir = base.join("slackt").join("uploads");
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("Failed to create upload cache dir: {e}"))?;
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let path = dir.join(format!("screenshot-{stamp}.png"));
        std::fs::write(&path, &bytes)
            .map_err(|e| format!("Failed to save clipboard image: {e}"))?;
        return Ok((path, "Grabbed clipboard image as PNG".to_string()));
    }

    // Fallback for Ubuntu GNOME Print Screen (which saves directly to ~/Pictures/Screenshots)
    if let Some(latest) = find_recent_screenshot(Duration::from_secs(600)) {
        let name = latest
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("screenshot")
            .to_string();
        return Ok((latest, format!("Grabbed recent screenshot: {name}")));
    }

    Err(
        "No clipboard image or recent screenshot found. Install `wl-clipboard` (`sudo apt install wl-clipboard`) or use [Ctrl+B] Browse."
            .to_string(),
    )
}

fn grab_clipboard_image_gtk4() -> Option<Vec<u8>> {
    let script = r#"
import sys
import gi
gi.require_version('Gdk', '4.0')
from gi.repository import Gdk, GLib
display = Gdk.Display.get_default()
if not display:
    sys.exit(1)
cb = display.get_clipboard()
loop = GLib.MainLoop()
result = [None]
def on_read(src, res):
    try:
        tex = src.read_texture_finish(res)
        if tex:
            result[0] = tex.save_to_png_bytes().get_data()
    except Exception:
        pass
    loop.quit()
cb.read_texture_async(None, on_read)
GLib.timeout_add(450, loop.quit)
loop.run()
if result[0]:
    sys.stdout.buffer.write(result[0])
else:
    sys.exit(1)
"#;
    let out = Command::new("python3").args(["-c", script]).output().ok()?;
    if out.status.success() && !out.stdout.is_empty() {
        Some(out.stdout)
    } else {
        None
    }
}

fn find_recent_screenshot(max_age: Duration) -> Option<PathBuf> {
    let pics = dirs::picture_dir().or_else(|| dirs::home_dir().map(|h| h.join("Pictures")))?;
    let candidates = [pics.join("Screenshots"), pics];
    let now = std::time::SystemTime::now();
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;

    for (dir_idx, dir) in candidates.iter().enumerate() {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp") {
                continue;
            }
            // In top-level ~/Pictures, only match Screenshot* files
            if dir_idx == 1 {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if !name.contains("screenshot") {
                    continue;
                }
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let Ok(modified) = meta.modified() else {
                continue;
            };
            let Ok(age) = now.duration_since(modified) else {
                continue;
            };
            if age <= max_age {
                if best.as_ref().map(|(t, _)| modified > *t).unwrap_or(true) {
                    best = Some((modified, path));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clean_pasted_path() {
        assert_eq!(clean_pasted_path("'/tmp/my file.png'"), "/tmp/my file.png");
        assert_eq!(clean_pasted_path("\"/tmp/doc.pdf\""), "/tmp/doc.pdf");
        assert_eq!(
            clean_pasted_path("file:///home/user/my%20shot.png"),
            "/home/user/my shot.png"
        );
    }
}
