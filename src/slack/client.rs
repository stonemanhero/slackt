use crate::config::{sanitize_single_line, AuthConfig, AuthMode};
use crate::slack::models::{
    Channel, ChannelKind, FileAttachment, Message, Reaction, SearchHit, User, WorkspaceInfo,
};
use crate::slack::TrafficCounters;
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION, CONTENT_TYPE, COOKIE, USER_AGENT};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const SLACK_API_BASE: &str = "https://slack.com/api";

#[derive(Clone)]
pub struct SlackClient {
    http: reqwest::Client,
    auth: AuthConfig,
    traffic: Arc<TrafficCounters>,
}

impl SlackClient {
    pub fn new(auth: AuthConfig, traffic: Arc<TrafficCounters>) -> Result<Self, String> {
        let mut headers = HeaderMap::new();
        headers.insert(
            USER_AGENT,
            HeaderValue::from_static("slackt/0.1.0 (Rust TUI)"),
        );

        let bearer = format!("Bearer {}", auth.token.trim());
        let bearer_val =
            HeaderValue::from_str(&bearer).map_err(|_| "Invalid characters in Slack token".to_string())?;
        headers.insert(AUTHORIZATION, bearer_val);

        if auth.mode == AuthMode::SessionToken {
            let cookie = auth
                .cookie
                .as_deref()
                .ok_or_else(|| "Session token mode requires a Slack `d` cookie".to_string())?;
            let cookie_hdr = format!("d={}", cookie.trim());
            let cookie_val = HeaderValue::from_str(&cookie_hdr)
                .map_err(|_| "Invalid characters in Slack cookie".to_string())?;
            headers.insert(COOKIE, cookie_val);
        }

        let http = reqwest::Client::builder()
            .default_headers(headers)
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| format!("Failed to initialize HTTP client: {e}"))?;

        Ok(Self {
            http,
            auth,
            traffic,
        })
    }

    pub fn auth_mode_label(&self) -> &'static str {
        self.auth.mode_label()
    }

    pub fn is_session_mode(&self) -> bool {
        self.auth.mode == AuthMode::SessionToken
    }

    /// GET helper for background sync that backs off once on HTTP 429 instead of failing immediately.
    async fn get_polite(&self, method: &str, params: &[(&str, &str)]) -> Result<Value, String> {
        let url = format!("{SLACK_API_BASE}/{method}");
        let query_bytes: u64 = params
            .iter()
            .map(|(k, v)| (k.len() + v.len() + 2) as u64)
            .sum();

        for attempt in 0..2 {
            self.traffic.add_out(url.len() as u64 + query_bytes);
            let resp = self
                .http
                .get(&url)
                .query(params)
                .send()
                .await
                .map_err(|e| format!("Network error ({method}): {e}"))?;

            if resp.status().as_u16() == 429 {
                let retry_secs = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(3)
                    .clamp(1, 15);
                if attempt == 0 {
                    tokio::time::sleep(Duration::from_secs(retry_secs)).await;
                    continue;
                }
                return Err(format!(
                    "Slack rate limited ({method}); retry after {retry_secs}s"
                ));
            }

            let status = resp.status();
            let raw = resp
                .bytes()
                .await
                .map_err(|e| format!("Network read error ({method}, HTTP {status}): {e}"))?;
            self.traffic.add_in(raw.len() as u64);

            let json: Value = serde_json::from_slice(&raw)
                .map_err(|e| format!("Invalid JSON from Slack ({method}, HTTP {status}): {e}"))?;

            check_slack_ok(method, &json)?;
            return Ok(json);
        }
        Err(format!("Slack rate limited ({method})"))
    }

    async fn get(&self, method: &str, params: &[(&str, &str)]) -> Result<Value, String> {
        let url = format!("{SLACK_API_BASE}/{method}");
        let query_bytes: u64 = params
            .iter()
            .map(|(k, v)| (k.len() + v.len() + 2) as u64)
            .sum();
        self.traffic.add_out(url.len() as u64 + query_bytes);

        let resp = self
            .http
            .get(&url)
            .query(params)
            .send()
            .await
            .map_err(|e| format!("Network error ({method}): {e}"))?;

        if resp.status().as_u16() == 429 {
            let retry = resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("5");
            return Err(format!("Slack rate limited ({method}); retry after {retry}s"));
        }

        let status = resp.status();
        let raw = resp
            .bytes()
            .await
            .map_err(|e| format!("Network read error ({method}, HTTP {status}): {e}"))?;
        self.traffic.add_in(raw.len() as u64);

        let json: Value = serde_json::from_slice(&raw)
            .map_err(|e| format!("Invalid JSON from Slack ({method}, HTTP {status}): {e}"))?;

        check_slack_ok(method, &json)?;
        Ok(json)
    }

    async fn post_json(&self, method: &str, body: &Value) -> Result<Value, String> {
        let url = format!("{SLACK_API_BASE}/{method}");
        let body_bytes = serde_json::to_vec(body).unwrap_or_default();
        self.traffic
            .add_out(url.len() as u64 + body_bytes.len() as u64);

        let resp = self
            .http
            .post(&url)
            .header(CONTENT_TYPE, "application/json; charset=utf-8")
            .body(body_bytes)
            .send()
            .await
            .map_err(|e| format!("Network error ({method}): {e}"))?;

        if resp.status().as_u16() == 429 {
            let retry = resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("5");
            return Err(format!("Slack rate limited ({method}); retry after {retry}s"));
        }

        let status = resp.status();
        let raw = resp
            .bytes()
            .await
            .map_err(|e| format!("Network read error ({method}, HTTP {status}): {e}"))?;
        self.traffic.add_in(raw.len() as u64);

        let json: Value = serde_json::from_slice(&raw)
            .map_err(|e| format!("Invalid JSON from Slack ({method}, HTTP {status}): {e}"))?;

        check_slack_ok(method, &json)?;
        Ok(json)
    }

    pub async fn auth_test(&self) -> Result<WorkspaceInfo, String> {
        let json = self.post_json("auth.test", &serde_json::json!({})).await?;
        Ok(WorkspaceInfo {
            team: sanitize_single_line(json["team"].as_str().unwrap_or("Workspace")),
            team_id: json["team_id"].as_str().unwrap_or("").to_string(),
            user: sanitize_single_line(json["user"].as_str().unwrap_or("me")),
            user_id: json["user_id"].as_str().unwrap_or("").to_string(),
            url: json["url"].as_str().unwrap_or("").to_string(),
        })
    }

    /// Loads workspace users (up to 4 pages / 800 users to stay responsive on huge orgs).
    pub async fn list_users(&self) -> Result<HashMap<String, User>, String> {
        let mut users = HashMap::new();
        let mut cursor = String::new();

        for _ in 0..4 {
            let mut params = vec![("limit", "200")];
            if !cursor.is_empty() {
                params.push(("cursor", cursor.as_str()));
            }
            let json = self.get("users.list", &params).await?;
            if let Some(members) = json["members"].as_array() {
                for m in members {
                    if let Some(u) = parse_user(m) {
                        users.insert(u.id.clone(), u);
                    }
                }
            }
            let next = json["response_metadata"]["next_cursor"]
                .as_str()
                .unwrap_or("")
                .trim();
            if next.is_empty() {
                break;
            }
            cursor = next.to_string();
        }
        Ok(users)
    }

    /// Fetches channels & DMs the user belongs to via `users.conversations`
    /// (falling back to `conversations.list` if needed).
    pub async fn list_channels(&self) -> Result<Vec<Channel>, String> {
        let types = "public_channel,private_channel,mpim,im";

        let mut channels = match self.fetch_conversations("users.conversations", types).await {
            Ok(list) => list,
            Err(_) => {
                // Fallback to conversations.list (public + private + im)
                if let Ok(list) = self.fetch_conversations("conversations.list", types).await {
                    list
                } else {
                    // Minimal fallback: public channels only (in case limited OAuth scopes)
                    self.fetch_conversations("conversations.list", "public_channel")
                        .await?
                }
            }
        };

        // Sort: Public -> Private -> Mpim -> Direct, then alphabetically
        channels.sort_by(|a, b| {
            a.kind
                .cmp(&b.kind)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(channels)
    }

    async fn fetch_conversations(&self, method: &str, types: &str) -> Result<Vec<Channel>, String> {
        let assume_member = method == "users.conversations";
        let mut out = Vec::new();
        let mut cursor = String::new();

        for _ in 0..4 {
            let mut params = vec![
                ("types", types),
                ("exclude_archived", "true"),
                ("limit", "200"),
            ];
            if !cursor.is_empty() {
                params.push(("cursor", cursor.as_str()));
            }
            let json = self.get(method, &params).await?;
            if let Some(arr) = json["channels"].as_array() {
                for item in arr {
                    if let Some(ch) = parse_channel(item, assume_member) {
                        out.push(ch);
                    }
                }
            }
            let next = json["response_metadata"]["next_cursor"]
                .as_str()
                .unwrap_or("")
                .trim();
            if next.is_empty() {
                break;
            }
            cursor = next.to_string();
        }
        Ok(out)
    }

    pub async fn get_history(
        &self,
        channel_id: &str,
        limit: usize,
    ) -> Result<(Vec<Message>, bool), String> {
        let limit_str = limit.clamp(10, 100).to_string();
        let json = self
            .get(
                "conversations.history",
                &[("channel", channel_id), ("limit", &limit_str)],
            )
            .await?;

        let has_more = json["has_more"].as_bool().unwrap_or(false);
        let mut msgs = Vec::new();
        if let Some(arr) = json["messages"].as_array() {
            for item in arr {
                if let Some(m) = parse_message(item) {
                    msgs.push(m);
                }
            }
        }
        // Slack returns newest first; reverse to chronological (oldest -> newest)
        msgs.reverse();
        Ok((msgs, has_more))
    }

    pub async fn get_history_before(
        &self,
        channel_id: &str,
        before_ts: &str,
        limit: usize,
    ) -> Result<(Vec<Message>, bool), String> {
        let limit_str = limit.clamp(10, 100).to_string();
        let json = self
            .get(
                "conversations.history",
                &[
                    ("channel", channel_id),
                    ("latest", before_ts),
                    ("inclusive", "false"),
                    ("limit", &limit_str),
                ],
            )
            .await?;

        let has_more = json["has_more"].as_bool().unwrap_or(false);
        let mut msgs = Vec::new();
        if let Some(arr) = json["messages"].as_array() {
            for item in arr {
                if let Some(m) = parse_message(item) {
                    if m.ts != before_ts {
                        msgs.push(m);
                    }
                }
            }
        }
        msgs.reverse();
        Ok((msgs, has_more))
    }

    pub async fn update_message(
        &self,
        channel_id: &str,
        ts: &str,
        text: &str,
    ) -> Result<Message, String> {
        let body = serde_json::json!({
            "channel": channel_id,
            "ts": ts,
            "text": text,
        });
        let json = self.post_json("chat.update", &body).await?;
        if let Some(mut msg) = parse_message(&json["message"]) {
            msg.edited = true;
            return Ok(msg);
        }
        Ok(Message {
            ts: ts.to_string(),
            thread_ts: None,
            is_thread_broadcast: false,
            user_id: None,
            username_override: None,
            text: text.to_string(),
            reply_count: 0,
            has_unread_replies: false,
            reactions: Vec::new(),
            edited: true,
            files: Vec::new(),
        })
    }

    pub async fn delete_message(&self, channel_id: &str, ts: &str) -> Result<(), String> {
        let body = serde_json::json!({
            "channel": channel_id,
            "ts": ts,
        });
        let _ = self.post_json("chat.delete", &body).await?;
        Ok(())
    }

    pub async fn search_messages(&self, query: &str) -> Result<Vec<SearchHit>, String> {
        let json = self
            .get(
                "search.messages",
                &[
                    ("query", query),
                    ("sort", "timestamp"),
                    ("sort_dir", "desc"),
                    ("count", "30"),
                ],
            )
            .await?;
        let mut hits = Vec::new();
        if let Some(matches) = json["messages"]["matches"].as_array() {
            for m in matches {
                let channel_id = m["channel"]["id"].as_str().unwrap_or("").to_string();
                let channel_name =
                    sanitize_single_line(m["channel"]["name"].as_str().unwrap_or(&channel_id));
                let ts = m["ts"].as_str().unwrap_or("").to_string();
                let author = sanitize_single_line(
                    m["username"]
                        .as_str()
                        .or_else(|| m["user"].as_str())
                        .unwrap_or("Slack"),
                );
                let text = sanitize_single_line(m["text"].as_str().unwrap_or(""));
                if !channel_id.is_empty() && !ts.is_empty() {
                    hits.push(SearchHit {
                        channel_id,
                        channel_name,
                        ts,
                        author,
                        text,
                    });
                }
            }
        }
        Ok(hits)
    }

    pub async fn get_replies(&self, channel_id: &str, thread_ts: &str) -> Result<Vec<Message>, String> {
        let json = self
            .get(
                "conversations.replies",
                &[
                    ("channel", channel_id),
                    ("ts", thread_ts),
                    ("limit", "100"),
                ],
            )
            .await?;

        let mut msgs = Vec::new();
        if let Some(arr) = json["messages"].as_array() {
            for item in arr {
                if let Some(m) = parse_message(item) {
                    msgs.push(m);
                }
            }
        }
        Ok(msgs)
    }

    pub async fn send_message(
        &self,
        channel_id: &str,
        text: &str,
        thread_ts: Option<&str>,
    ) -> Result<Message, String> {
        let mut body = serde_json::json!({
            "channel": channel_id,
            "text": text,
        });
        if let Some(ts) = thread_ts {
            body["thread_ts"] = Value::String(ts.to_string());
        }
        let json = self.post_json("chat.postMessage", &body).await?;
        if let Some(msg) = parse_message(&json["message"]) {
            return Ok(msg);
        }
        Ok(Message {
            ts: json["ts"].as_str().unwrap_or("").to_string(),
            thread_ts: thread_ts.map(|s| s.to_string()),
            is_thread_broadcast: false,
            user_id: None,
            username_override: Some("me".to_string()),
            text: text.to_string(),
            reply_count: 0,
            has_unread_replies: false,
            reactions: Vec::new(),
            edited: false,
            files: Vec::new(),
        })
    }

    pub async fn add_reaction(
        &self,
        channel_id: &str,
        ts: &str,
        reaction_name: &str,
    ) -> Result<(), String> {
        let clean = reaction_name.trim().trim_matches(':');
        let body = serde_json::json!({
            "channel": channel_id,
            "timestamp": ts,
            "name": clean,
        });
        let _ = self.post_json("reactions.add", &body).await?;
        Ok(())
    }

    pub async fn mark_read(&self, channel_id: &str, ts: &str) -> Result<(), String> {
        let body = serde_json::json!({
            "channel": channel_id,
            "ts": ts,
        });
        let _ = self.post_json("conversations.mark", &body).await?;
        Ok(())
    }

    /// Fast single-request unread fetch available in Browser Session (`xoxc`) mode via `client.counts`.
    pub async fn fetch_client_counts(&self) -> Result<HashMap<String, usize>, String> {
        let json = self
            .post_json("client.counts", &serde_json::json!({}))
            .await?;
        Ok(parse_client_counts(&json))
    }

    /// Fetches a user's online presence (`active` = online, `away` = offline/away)
    /// using `users.getPresence` (covered by the standard `users:read` scope).
    pub async fn fetch_user_presence(&self, user_id: &str) -> Result<bool, String> {
        let json = self
            .get_polite("users.getPresence", &[("user", user_id)])
            .await?;
        let active = json["presence"].as_str() == Some("active")
            || json["online"].as_bool().unwrap_or(false);
        Ok(active)
    }

    /// Computes unread message count for a single channel/group/DM using `conversations.info`
    /// (which returns `unread_count_display` for DMs/MPIMs and `last_read` for channels/groups)
    /// plus `conversations.history` when Slack omits the unread count.
    pub async fn fetch_channel_unread(
        &self,
        channel_id: &str,
        self_user_id: Option<&str>,
    ) -> Result<usize, String> {
        let info = self
            .get_polite("conversations.info", &[("channel", channel_id)])
            .await?;
        let ch = &info["channel"];
        let is_im_or_mpim =
            ch["is_im"].as_bool().unwrap_or(false) || ch["is_mpim"].as_bool().unwrap_or(false);

        if let Some(cnt) = ch["unread_count_display"].as_u64() {
            if cnt > 0 || is_im_or_mpim {
                return Ok(cnt as usize);
            }
        }
        if let Some(cnt) = ch["unread_count"].as_u64() {
            if cnt > 0 || is_im_or_mpim {
                return Ok(cnt as usize);
            }
        }

        let last_read = ch["last_read"].as_str().unwrap_or("").trim();
        if last_read.is_empty() {
            return Ok(0);
        }

        // Fast path: if Slack included `latest.ts` and it is <= `last_read`, there are 0 unreads.
        if let Some(latest_ts) = ch["latest"]["ts"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if compare_slack_ts(latest_ts, last_read) != std::cmp::Ordering::Greater {
                return Ok(0);
            }
        }

        let mut params = vec![
            ("channel", channel_id),
            ("limit", "20"),
            ("inclusive", "false"),
        ];
        if last_read != "0000000000.000000" {
            params.push(("oldest", last_read));
        }

        let hist = self.get_polite("conversations.history", &params).await?;
        let Some(messages) = hist["messages"].as_array() else {
            return Ok(0);
        };

        let mut unread = 0usize;
        for m in messages {
            let ts = m["ts"].as_str().unwrap_or("");
            if last_read != "0000000000.000000"
                && compare_slack_ts(ts, last_read) != std::cmp::Ordering::Greater
            {
                continue;
            }
            if is_non_unread_subtype(m["subtype"].as_str()) {
                continue;
            }
            if let Some(me) = self_user_id {
                if m["user"].as_str() == Some(me) {
                    continue;
                }
            }
            unread += 1;
        }
        Ok(unread)
    }

    /// Calls `apps.connections.open` with the App-Level Token (`xapp-...`) to obtain
    /// a temporary Socket Mode WebSocket (`wss://...`) URL.
    pub async fn open_socket_connection(&self, app_token: &str) -> Result<String, String> {
        let url = format!("{SLACK_API_BASE}/apps.connections.open");
        self.traffic.add_out(url.len() as u64);
        let resp = self
            .http
            .post(&url)
            .header(AUTHORIZATION, format!("Bearer {}", app_token.trim()))
            .send()
            .await
            .map_err(|e| format!("Socket Mode network error: {e}"))?;

        let status = resp.status();
        let raw = resp
            .bytes()
            .await
            .map_err(|e| format!("Socket Mode read error (HTTP {status}): {e}"))?;
        self.traffic.add_in(raw.len() as u64);

        let json: Value = serde_json::from_slice(&raw)
            .map_err(|e| format!("Socket Mode invalid JSON (HTTP {status}): {e}"))?;

        check_slack_ok("apps.connections.open", &json)?;
        json["url"]
            .as_str()
            .map(|s| s.to_string())
            .ok_or_else(|| "Slack did not return a Socket Mode WebSocket URL".to_string())
    }

    /// Downloads a private Slack file (`url_private`) using the authenticated client.
    pub async fn download_file(&self, url: &str, dest: &Path) -> Result<PathBuf, String> {
        self.traffic.add_out(url.len() as u64);
        let resp = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|e| format!("Failed to download file: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!(
                "Download failed (HTTP {}). Make sure `files:read` User Token Scope is enabled.",
                resp.status()
            ));
        }

        // Slack redirects unauthenticated/missing-scope private file requests to an HTML login page
        let is_html = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|ct| ct.to_ascii_lowercase().starts_with("text/html"))
            .unwrap_or(false);
        let expects_html = dest
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"))
            .unwrap_or(false);
        if is_html && !expects_html {
            return Err(
                "Slack returned a login page instead of the file. Add `files:read` under User Token Scopes and reinstall the app."
                    .to_string(),
            );
        }

        let bytes = resp
            .bytes()
            .await
            .map_err(|e| format!("Failed reading file bytes: {e}"))?;
        self.traffic.add_in(bytes.len() as u64);

        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create directory: {e}"))?;
        }
        std::fs::write(dest, &bytes).map_err(|e| format!("Failed to save file: {e}"))?;
        Ok(dest.to_path_buf())
    }

    /// Uploads a local file to a Slack channel (or thread) using Slack's 3-step external upload API:
    /// 1. `files.getUploadURLExternal` (form-urlencoded)
    /// 2. Raw binary `POST` to `upload_url` (without Slack Authorization header)
    /// 3. `files.completeUploadExternal` (JSON)
    pub async fn upload_file(
        &self,
        channel_id: &str,
        path: &Path,
        comment: Option<&str>,
        thread_ts: Option<&str>,
    ) -> Result<String, String> {
        let bytes = std::fs::read(path)
            .map_err(|e| format!("Cannot read file {}: {e}", path.display()))?;
        if bytes.is_empty() {
            return Err("Cannot upload an empty file (0 bytes).".to_string());
        }
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(sanitize_single_line)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "upload.bin".to_string());
        let len_str = bytes.len().to_string();

        // Step 1: files.getUploadURLExternal (application/x-www-form-urlencoded)
        let step1_url = format!("{SLACK_API_BASE}/files.getUploadURLExternal");
        self.traffic
            .add_out((step1_url.len() + filename.len() + len_str.len() + 20) as u64);
        let resp1 = self
            .http
            .post(&step1_url)
            .form(&[("filename", filename.as_str()), ("length", len_str.as_str())])
            .send()
            .await
            .map_err(|e| format!("Network error (files.getUploadURLExternal): {e}"))?;
        let status1 = resp1.status();
        let raw1 = resp1
            .bytes()
            .await
            .map_err(|e| format!("Read error (files.getUploadURLExternal, HTTP {status1}): {e}"))?;
        self.traffic.add_in(raw1.len() as u64);
        let json1: Value = serde_json::from_slice(&raw1)
            .map_err(|e| format!("Invalid JSON (files.getUploadURLExternal): {e}"))?;
        check_slack_ok("files.getUploadURLExternal", &json1)?;

        let upload_url = json1["upload_url"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Slack did not return an upload_url".to_string())?;
        let file_id = json1["file_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Slack did not return a file_id".to_string())?;

        // Step 2: Raw binary POST to upload_url without Slack Bearer token
        let upload_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|e| format!("Failed to initialize upload client: {e}"))?;
        self.traffic.add_out(bytes.len() as u64);
        let resp2 = upload_client
            .post(upload_url)
            .header(CONTENT_TYPE, "application/octet-stream")
            .body(bytes)
            .send()
            .await
            .map_err(|e| format!("File upload transfer failed: {e}"))?;
        if !resp2.status().is_success() {
            return Err(format!("File upload rejected (HTTP {})", resp2.status()));
        }
        let raw2 = resp2.bytes().await.unwrap_or_default();
        self.traffic.add_in(raw2.len() as u64);

        // Step 3: files.completeUploadExternal (application/json)
        let mut body = serde_json::json!({
            "files": [{ "id": file_id, "title": filename }],
            "channel_id": channel_id,
        });
        if let Some(c) = comment.map(str::trim).filter(|s| !s.is_empty()) {
            body["initial_comment"] = Value::String(c.to_string());
        }
        if let Some(tts) = thread_ts.map(str::trim).filter(|s| !s.is_empty()) {
            body["thread_ts"] = Value::String(tts.to_string());
        }
        let _ = self
            .post_json("files.completeUploadExternal", &body)
            .await?;

        Ok(filename)
    }
}

fn check_slack_ok(method: &str, json: &Value) -> Result<(), String> {
    if json["ok"].as_bool().unwrap_or(false) {
        return Ok(());
    }
    let err = json["error"].as_str().unwrap_or("unknown_error");
    let needed = json["needed"].as_str();
    let msg = match err {
        "invalid_auth" | "not_authed" | "token_revoked" | "token_expired" => {
            format!("Authentication failed ({err}). Check your token/cookie in [c] Connect.")
        }
        "missing_scope" => {
            if let Some(scope) = needed {
                format!("Missing Slack scope `{scope}` for {method}. Add it in api.slack.com/apps.")
            } else {
                format!("Missing Slack OAuth scope for {method}.")
            }
        }
        "not_in_channel" => "You are not a member of this channel.".to_string(),
        "already_reacted" => "You already reacted with that emoji.".to_string(),
        other => format!("Slack API error ({method}): {other}"),
    };
    Err(msg)
}

fn parse_user(v: &Value) -> Option<User> {
    let id = v["id"].as_str()?.to_string();
    let name = sanitize_single_line(v["name"].as_str().unwrap_or(""));
    let profile = &v["profile"];
    let display_name = sanitize_single_line(profile["display_name"].as_str().unwrap_or(""));
    let real_name = sanitize_single_line(
        profile["real_name"]
            .as_str()
            .or_else(|| v["real_name"].as_str())
            .unwrap_or(""),
    );
    Some(User {
        id,
        name,
        display_name,
        real_name,
        is_bot: v["is_bot"].as_bool().unwrap_or(false),
        deleted: v["deleted"].as_bool().unwrap_or(false),
    })
}

fn parse_channel(v: &Value, assume_member: bool) -> Option<Channel> {
    let id = v["id"].as_str()?.to_string();
    let is_im = v["is_im"].as_bool().unwrap_or(false);
    let is_mpim = v["is_mpim"].as_bool().unwrap_or(false);
    let is_private = v["is_private"].as_bool().unwrap_or(false);

    let kind = if is_im {
        ChannelKind::Direct
    } else if is_mpim {
        ChannelKind::Mpim
    } else if is_private {
        ChannelKind::Private
    } else {
        ChannelKind::Public
    };

    let dm_user_id = v["user"].as_str().map(|s| s.to_string());
    let raw_name = v["name"]
        .as_str()
        .or_else(|| v["user"].as_str())
        .unwrap_or(&id);
    let name = sanitize_single_line(raw_name);

    let topic = sanitize_single_line(v["topic"]["value"].as_str().unwrap_or(""));
    let purpose = sanitize_single_line(v["purpose"]["value"].as_str().unwrap_or(""));
    let num_members = v["num_members"].as_u64().unwrap_or(0) as usize;
    let is_member = v["is_member"]
        .as_bool()
        .unwrap_or(assume_member || is_im || is_mpim);
    let unread_count = v["unread_count_display"]
        .as_u64()
        .or_else(|| v["unread_count"].as_u64())
        .unwrap_or(0) as usize;
    let latest_ts = v["latest"]["ts"].as_str().map(|s| s.to_string());

    Some(Channel {
        id,
        name,
        kind,
        topic,
        purpose,
        num_members,
        is_member,
        dm_user_id,
        unread_count,
        unread_thread_count: 0,
        latest_ts,
    })
}

pub(crate) fn parse_message(v: &Value) -> Option<Message> {
    let ts = v["ts"].as_str()?.to_string();
    let thread_ts = v["thread_ts"].as_str().map(|s| s.to_string());
    let user_id = v["user"]
        .as_str()
        .or_else(|| v["bot_id"].as_str())
        .map(|s| s.to_string());
    let username_override = v["username"]
        .as_str()
        .or_else(|| v["bot_profile"]["name"].as_str())
        .map(sanitize_single_line);

    let text = extract_message_text(v);

    let reply_count = v["reply_count"].as_u64().unwrap_or(0) as usize;
    let edited = v["edited"].is_object();

    let mut reactions = Vec::new();
    if let Some(arr) = v["reactions"].as_array() {
        for r in arr {
            if let Some(name) = r["name"].as_str() {
                let count = r["count"].as_u64().unwrap_or(1) as usize;
                reactions.push(Reaction {
                    name: sanitize_single_line(name),
                    count,
                });
            }
        }
    }

    let mut files = Vec::new();
    if let Some(arr) = v["files"].as_array() {
        for f in arr {
            let name = f["name"]
                .as_str()
                .or_else(|| f["title"].as_str())
                .map(sanitize_single_line)
                .unwrap_or_else(|| "file".to_string());
            let id = f["id"].as_str().unwrap_or("").to_string();
            let mimetype = f["mimetype"].as_str().unwrap_or("").to_string();
            let size = f["size"].as_u64().unwrap_or(0);
            let url_private = f["url_private_download"]
                .as_str()
                .or_else(|| f["url_private"].as_str())
                .or_else(|| f["permalink"].as_str())
                .unwrap_or("")
                .to_string();
            files.push(FileAttachment {
                id,
                name,
                mimetype,
                size,
                url_private,
            });
        }
    }

    let is_thread_broadcast = v["subtype"].as_str() == Some("thread_broadcast");

    Some(Message {
        ts,
        thread_ts,
        is_thread_broadcast,
        user_id,
        username_override,
        text,
        reply_count,
        has_unread_replies: false,
        reactions,
        edited,
        files,
    })
}

/// Builds the full Slack mrkdwn body for a message by combining `text`, `blocks`
/// (Block Kit: `section`, `header`, `context`, `actions`, `rich_text`), and
/// `attachments` (`blocks`, `pretext`, `title`/`title_link`, `text`, `fields`, `fallback`).
/// This preserves links and rich details that Slack apps (Jira, GitHub, etc.) omit
/// from the plain-text notification fallback in `v["text"]`.
fn extract_message_text(v: &Value) -> String {
    let raw_text = v["text"].as_str().unwrap_or("").trim().to_string();
    let raw_has_url = raw_text.contains("http://") || raw_text.contains("https://");

    let (blocks_text, has_app_blocks) = v["blocks"]
        .as_array()
        .map(|arr| render_blocks(arr))
        .unwrap_or_default();
    let blocks_has_url = blocks_text.contains("http://") || blocks_text.contains("https://");

    let mut base = if blocks_text.is_empty() {
        raw_text
    } else if raw_text.is_empty() || has_app_blocks || (blocks_has_url && !raw_has_url) {
        blocks_text
    } else {
        raw_text
    };

    if let Some(atts) = v["attachments"].as_array() {
        let att_text = render_attachments(atts, &base);
        if !att_text.is_empty() {
            if base.is_empty() {
                base = att_text;
            } else {
                let norm_base = normalize_for_dedup(&base);
                let norm_att = normalize_for_dedup(&att_text);
                let base_has_url = base.contains("http://") || base.contains("https://");
                let att_has_url = att_text.contains("http://") || att_text.contains("https://");
                if !norm_base.is_empty() && norm_att.contains(&norm_base) && (att_has_url || !base_has_url) {
                    // Attachment fully subsumes plain-text fallback (common for Jira/GitHub bots)
                    base = att_text;
                } else if !norm_att.is_empty() && !norm_base.contains(&norm_att) {
                    base.push('\n');
                    base.push_str(&att_text);
                }
            }
        }
    }

    base
}

fn render_blocks(blocks: &[Value]) -> (String, bool) {
    let mut parts: Vec<String> = Vec::new();
    let mut has_app_blocks = false;

    for block in blocks {
        let btype = block["type"].as_str().unwrap_or("");
        match btype {
            "section" => {
                has_app_blocks = true;
                let mut sec_parts = Vec::new();
                if let Some(t) = block["text"]["text"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    sec_parts.push(t.to_string());
                }
                if let Some(fields) = block["fields"].as_array() {
                    for f in fields {
                        if let Some(t) = f["text"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                            sec_parts.push(t.to_string());
                        }
                    }
                }
                if let Some(url) = block["accessory"]["url"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    let lbl = block["accessory"]["text"]["text"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Link");
                    sec_parts.push(format!("<{url}|{lbl}>"));
                }
                if !sec_parts.is_empty() {
                    parts.push(sec_parts.join("\n"));
                }
            }
            "header" => {
                has_app_blocks = true;
                if let Some(t) = block["text"]["text"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    parts.push(t.to_string());
                }
            }
            "context" => {
                has_app_blocks = true;
                if let Some(elems) = block["elements"].as_array() {
                    let ctx: Vec<&str> = elems
                        .iter()
                        .filter_map(|e| e["text"].as_str().map(str::trim))
                        .filter(|s| !s.is_empty())
                        .collect();
                    if !ctx.is_empty() {
                        parts.push(ctx.join(" · "));
                    }
                }
            }
            "actions" => {
                has_app_blocks = true;
                if let Some(elems) = block["elements"].as_array() {
                    let mut links = Vec::new();
                    for e in elems {
                        if let Some(url) = e["url"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                            let lbl = e["text"]["text"]
                                .as_str()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or("Open");
                            links.push(format!("<{url}|{lbl}>"));
                        }
                    }
                    if !links.is_empty() {
                        parts.push(links.join("  "));
                    }
                }
            }
            "rich_text" => {
                let rt = render_rich_text_block(block);
                if !rt.trim().is_empty() {
                    parts.push(rt);
                }
            }
            _ => {}
        }
    }

    (parts.join("\n"), has_app_blocks)
}

fn render_rich_text_block(block: &Value) -> String {
    let Some(elements) = block["elements"].as_array() else {
        return String::new();
    };
    let mut lines = Vec::new();
    for container in elements {
        let ctype = container["type"].as_str().unwrap_or("");
        match ctype {
            "rich_text_section" | "rich_text_quote" | "rich_text_preformatted" => {
                let s = render_rich_text_inlines(container["elements"].as_array());
                if !s.is_empty() {
                    if ctype == "rich_text_quote" {
                        lines.push(format!("> {s}"));
                    } else {
                        lines.push(s);
                    }
                }
            }
            "rich_text_list" => {
                if let Some(items) = container["elements"].as_array() {
                    for (i, item) in items.iter().enumerate() {
                        let s = render_rich_text_inlines(item["elements"].as_array());
                        if !s.is_empty() {
                            if container["style"].as_str() == Some("ordered") {
                                lines.push(format!("{}. {s}", i + 1));
                            } else {
                                lines.push(format!("• {s}"));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    lines.join("\n")
}

fn render_rich_text_inlines(elements: Option<&Vec<Value>>) -> String {
    let Some(elems) = elements else {
        return String::new();
    };
    let mut out = String::new();
    for el in elems {
        match el["type"].as_str().unwrap_or("") {
            "text" => {
                if let Some(t) = el["text"].as_str() {
                    out.push_str(t);
                }
            }
            "link" => {
                if let Some(url) = el["url"].as_str().filter(|s| !s.is_empty()) {
                    if let Some(label) = el["text"].as_str().filter(|s| !s.is_empty()) {
                        out.push_str(&format!("<{url}|{label}>"));
                    } else {
                        out.push_str(&format!("<{url}>"));
                    }
                }
            }
            "user" => {
                if let Some(uid) = el["user_id"].as_str() {
                    out.push_str(&format!("<@{uid}>"));
                }
            }
            "channel" => {
                if let Some(cid) = el["channel_id"].as_str() {
                    out.push_str(&format!("<#{cid}>"));
                }
            }
            "broadcast" => {
                if let Some(r) = el["range"].as_str() {
                    out.push_str(&format!("<!{r}>"));
                }
            }
            "emoji" => {
                if let Some(name) = el["name"].as_str() {
                    out.push_str(&format!(":{name}:"));
                }
            }
            _ => {}
        }
    }
    out
}

fn render_attachments(attachments: &[Value], existing_base: &str) -> String {
    let mut rendered = Vec::new();
    for att in attachments {
        // Skip pure link unfurls when the base message already contains the unfurled URL
        if let Some(from_url) = att["from_url"].as_str().filter(|s| !s.is_empty()) {
            let clean = from_url.replace("&amp;", "&");
            if existing_base.contains(&clean) || existing_base.contains(from_url) {
                continue;
            }
        }

        if let Some(blocks) = att["blocks"].as_array() {
            let (bt, _) = render_blocks(blocks);
            if !bt.is_empty() {
                rendered.push(bt);
                continue;
            }
        }

        let mut parts = Vec::new();
        if let Some(pre) = att["pretext"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            parts.push(pre.to_string());
        }
        let title = att["title"].as_str().map(str::trim).filter(|s| !s.is_empty());
        let title_link = att["title_link"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match (title, title_link) {
            (Some(t), Some(url)) => parts.push(format!("<{url}|{t}>")),
            (Some(t), None) => parts.push(t.to_string()),
            (None, Some(url)) => parts.push(format!("<{url}>")),
            (None, None) => {}
        }
        if let Some(txt) = att["text"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            parts.push(txt.to_string());
        }
        if let Some(fields) = att["fields"].as_array() {
            for f in fields {
                let ft = f["title"].as_str().map(str::trim).unwrap_or("");
                let fv = f["value"].as_str().map(str::trim).unwrap_or("");
                if !ft.is_empty() && !fv.is_empty() {
                    parts.push(format!("{ft}: {fv}"));
                } else if !fv.is_empty() {
                    parts.push(fv.to_string());
                }
            }
        }
        if parts.is_empty() {
            if let Some(fb) = att["fallback"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                parts.push(fb.to_string());
            }
        }
        if !parts.is_empty() {
            rendered.push(parts.join("\n"));
        }
    }
    rendered.join("\n")
}

/// Strips Slack `<url|label>` wrappers down to their visible text and normalizes
/// whitespace/case so we can detect when rich blocks/attachments subsume plain fallback text.
fn normalize_for_dedup(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('>') else {
            out.push('<');
            rest = after;
            break;
        };
        let token = &after[..end];
        rest = &after[end + 1..];
        if let Some((_, label)) = token.split_once('|') {
            out.push_str(label);
        } else {
            out.push_str(token);
        }
    }
    out.push_str(rest);
    out.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub(crate) fn compare_slack_ts(a: &str, b: &str) -> std::cmp::Ordering {
    fn parse(s: &str) -> (u64, u64) {
        let mut parts = s.trim().splitn(2, '.');
        let secs = parts.next().and_then(|p| p.parse::<u64>().ok()).unwrap_or(0);
        let frac_raw = parts.next().unwrap_or("0");
        // Pad/truncate fractional part to 6 digits (microseconds) for exact comparison
        let mut padded = [b'0'; 6];
        for (i, ch) in frac_raw.bytes().take(6).enumerate() {
            if ch.is_ascii_digit() {
                padded[i] = ch;
            }
        }
        let frac = std::str::from_utf8(&padded)
            .ok()
            .and_then(|p| p.parse::<u64>().ok())
            .unwrap_or(0);
        (secs, frac)
    }
    parse(a).cmp(&parse(b))
}

fn is_non_unread_subtype(subtype: Option<&str>) -> bool {
    matches!(
        subtype,
        Some(
            "channel_join"
                | "channel_leave"
                | "channel_topic"
                | "channel_purpose"
                | "channel_name"
                | "channel_archive"
                | "channel_unarchive"
                | "group_join"
                | "group_leave"
                | "group_topic"
                | "group_purpose"
                | "group_name"
                | "group_archive"
                | "group_unarchive"
                | "message_deleted"
        )
    )
}

fn parse_client_counts(json: &Value) -> HashMap<String, usize> {
    let mut map = HashMap::new();
    for key in ["channels", "mpims", "ims"] {
        if let Some(arr) = json[key].as_array() {
            for item in arr {
                let Some(id) = item["id"].as_str() else {
                    continue;
                };
                let has_unreads = item["has_unreads"].as_bool().unwrap_or(false);
                let mut count = item["unread_count_display"]
                    .as_u64()
                    .or_else(|| item["dm_count"].as_u64())
                    .or_else(|| item["mention_count"].as_u64())
                    .unwrap_or(0) as usize;
                if has_unreads && count == 0 {
                    count = 1;
                }
                map.insert(id.to_string(), count);
            }
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    #[test]
    fn test_compare_slack_ts() {
        assert_eq!(
            compare_slack_ts("1734300000.000100", "1734300000.000050"),
            Ordering::Greater
        );
        assert_eq!(
            compare_slack_ts("1734300000.000100", "1734300000.000100"),
            Ordering::Equal
        );
        assert_eq!(
            compare_slack_ts("1734299999.999999", "1734300000.000000"),
            Ordering::Less
        );
    }

    #[test]
    fn test_parse_client_counts() {
        let json = serde_json::json!({
            "ok": true,
            "channels": [
                { "id": "C1", "has_unreads": true, "mention_count": 0 },
                { "id": "C2", "has_unreads": false, "mention_count": 0 }
            ],
            "mpims": [
                { "id": "G1", "has_unreads": true, "unread_count_display": 4 }
            ],
            "ims": [
                { "id": "D1", "has_unreads": true, "dm_count": 2 }
            ]
        });
        let counts = parse_client_counts(&json);
        assert_eq!(counts.get("C1"), Some(&1));
        assert_eq!(counts.get("C2"), Some(&0));
        assert_eq!(counts.get("G1"), Some(&4));
        assert_eq!(counts.get("D1"), Some(&2));
    }

    #[test]
    fn test_parse_channel_assumes_member_for_users_conversations() {
        let item = serde_json::json!({
            "id": "C123",
            "name": "project-alpha",
            "is_private": true
        });
        let ch = parse_channel(&item, true).unwrap();
        assert!(ch.is_member);
        let ch_list = parse_channel(&item, false).unwrap();
        assert!(!ch_list.is_member);
    }

    #[test]
    fn test_extract_message_text_jira_blocks_and_attachments() {
        // 1. Jira Block Kit message: plain-text notification in `text`, link in `blocks`
        let jira_blocks = serde_json::json!({
            "text": "alice created a Change Request PROJ-123 Payment Gateway Timeout",
            "blocks": [
                {
                    "type": "section",
                    "text": {
                        "type": "mrkdwn",
                        "text": "alice created a Change Request <https://jira.example.com/browse/PROJ-123|PROJ-123 Payment Gateway Timeout>"
                    }
                }
            ]
        });
        let out = extract_message_text(&jira_blocks);
        assert!(out.contains("https://jira.example.com/browse/PROJ-123"));
        assert!(out.contains("PROJ-123 Payment Gateway Timeout"));

        // 2. Jira attachment message with `title_link` subsuming plain fallback `text`
        let jira_att = serde_json::json!({
            "text": "PROJ-124 Billing Sync Pending",
            "attachments": [
                {
                    "title": "PROJ-124 Billing Sync Pending",
                    "title_link": "https://jira.example.com/browse/PROJ-124"
                }
            ]
        });
        let out2 = extract_message_text(&jira_att);
        assert_eq!(
            out2,
            "<https://jira.example.com/browse/PROJ-124|PROJ-124 Billing Sync Pending>"
        );

        // 3. Regular human message with link unfurl attachment (no duplication)
        let human_unfurl = serde_json::json!({
            "text": "Check <https://example.com/doc|the doc>",
            "attachments": [
                {
                    "from_url": "https://example.com/doc",
                    "title": "Example Doc",
                    "text": "Summary"
                }
            ]
        });
        assert_eq!(
            extract_message_text(&human_unfurl),
            "Check <https://example.com/doc|the doc>"
        );
    }
}
