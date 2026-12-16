use crate::config::{sanitize_single_line, sanitize_terminal_text};
use chrono::{DateTime, Local, TimeZone};
use std::collections::HashMap;

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct WorkspaceInfo {
    pub team: String,
    pub team_id: String,
    pub user: String,
    pub user_id: String,
    pub url: String,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct User {
    pub id: String,
    pub name: String,
    pub display_name: String,
    pub real_name: String,
    pub is_bot: bool,
    pub deleted: bool,
}

impl User {
    pub fn best_name(&self) -> &str {
        if !self.display_name.is_empty() {
            &self.display_name
        } else if !self.real_name.is_empty() {
            &self.real_name
        } else {
            &self.name
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChannelKind {
    Public,
    Private,
    Mpim,
    Direct,
}

impl ChannelKind {
    pub fn prefix(self) -> &'static str {
        match self {
            ChannelKind::Public => "#",
            ChannelKind::Private => "🔒",
            ChannelKind::Mpim => "◉",
            ChannelKind::Direct => "@",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ChannelKind::Public => "Public Channel",
            ChannelKind::Private => "Private Channel",
            ChannelKind::Mpim => "Group DM",
            ChannelKind::Direct => "Direct Message",
        }
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct Channel {
    pub id: String,
    pub name: String,
    pub kind: ChannelKind,
    pub topic: String,
    pub purpose: String,
    pub num_members: usize,
    pub is_member: bool,
    pub dm_user_id: Option<String>,
    pub unread_count: usize,
    pub unread_thread_count: usize,
    pub latest_ts: Option<String>,
}

impl Channel {
    pub fn display_label(&self, users: &HashMap<String, User>) -> String {
        self.display_label_for(users, None)
    }

    pub fn display_label_for(
        &self,
        users: &HashMap<String, User>,
        self_username: Option<&str>,
    ) -> String {
        if self.kind == ChannelKind::Direct {
            if let Some(uid) = &self.dm_user_id {
                if let Some(u) = users.get(uid) {
                    return sanitize_single_line(u.best_name());
                }
            }
        } else if self.kind == ChannelKind::Mpim {
            if let Some(pretty) = format_mpim_name(&self.name, users, self_username) {
                return sanitize_single_line(&pretty);
            }
        }
        sanitize_single_line(&self.name)
    }
}

/// Converts raw Slack Group DM slugs like `mpdm-alice--bob--charlie-1` into
/// clean participant lists like `Alice, Charlie` (omitting `self_username` when possible).
pub fn format_mpim_name(
    raw: &str,
    users: &HashMap<String, User>,
    self_username: Option<&str>,
) -> Option<String> {
    let rest = raw.strip_prefix("mpdm-")?;
    // Strip trailing `-<digits>` suffix if present (e.g., `-1`)
    let body = match rest.rsplit_once('-') {
        Some((head, tail)) if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) => head,
        _ => rest,
    };
    let handles: Vec<&str> = body.split("--").filter(|s| !s.is_empty()).collect();
    if handles.is_empty() {
        return None;
    }

    let self_lower = self_username.map(|s| s.to_ascii_lowercase());
    let mut names: Vec<String> = Vec::new();
    for handle in &handles {
        if let Some(ref me) = self_lower {
            if handle.eq_ignore_ascii_case(me) {
                continue;
            }
        }
        let resolved = users
            .values()
            .find(|u| u.name.eq_ignore_ascii_case(handle))
            .map(|u| u.best_name().to_string())
            .unwrap_or_else(|| handle.to_string());
        names.push(resolved);
    }
    if names.is_empty() {
        names = handles.into_iter().map(|s| s.to_string()).collect();
    }
    Some(names.join(", "))
}

#[derive(Debug, Clone)]
pub struct Reaction {
    pub name: String,
    pub count: usize,
}

#[derive(Debug, Clone)]
pub struct FileAttachment {
    pub id: String,
    pub name: String,
    pub mimetype: String,
    pub size: u64,
    pub url_private: String,
}

impl FileAttachment {
    pub fn is_image(&self) -> bool {
        self.mimetype.starts_with("image/")
    }

    pub fn icon(&self) -> &'static str {
        if self.is_image() {
            "🖼"
        } else {
            "📎"
        }
    }

    pub fn size_label(&self) -> String {
        format_bytes(self.size)
    }
}

#[derive(Debug, Clone)]
pub struct SearchHit {
    pub channel_id: String,
    pub channel_name: String,
    pub ts: String,
    pub author: String,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct Message {
    pub ts: String,
    pub thread_ts: Option<String>,
    pub is_thread_broadcast: bool,
    pub user_id: Option<String>,
    pub username_override: Option<String>,
    pub text: String,
    pub reply_count: usize,
    pub has_unread_replies: bool,
    pub reactions: Vec<Reaction>,
    pub edited: bool,
    pub files: Vec<FileAttachment>,
}

impl Message {
    pub fn author_name(&self, users: &HashMap<String, User>) -> String {
        if let Some(uid) = &self.user_id {
            if let Some(u) = users.get(uid) {
                return sanitize_single_line(u.best_name());
            }
        }
        if let Some(name) = &self.username_override {
            if !name.is_empty() {
                return sanitize_single_line(name);
            }
        }
        self.user_id
            .clone()
            .unwrap_or_else(|| "Slack".to_string())
    }

    pub fn formatted_time(&self) -> String {
        format_slack_ts(&self.ts)
    }

    pub fn formatted_text(&self, users: &HashMap<String, User>) -> String {
        format_slack_mrkdwn(&self.text, users)
    }
}

pub fn format_slack_ts(ts: &str) -> String {
    let secs_str = ts.split('.').next().unwrap_or("0");
    let Ok(secs) = secs_str.parse::<i64>() else {
        return "--:--".to_string();
    };
    let Some(dt): Option<DateTime<Local>> = Local.timestamp_opt(secs, 0).single() else {
        return "--:--".to_string();
    };
    let now = Local::now();
    if dt.date_naive() == now.date_naive() {
        dt.format("%H:%M").to_string()
    } else if (now.date_naive() - dt.date_naive()).num_days() < 7 {
        dt.format("%a %H:%M").to_string()
    } else {
        dt.format("%b %d %H:%M").to_string()
    }
}

/// Resolves Slack mrkdwn tokens (`<@U...>`, `<#C...|name>`, `<url|label>`, `<!here>`)
/// and decodes HTML entities, then sanitizes control/escape characters.
pub fn format_slack_mrkdwn(raw: &str, users: &HashMap<String, User>) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;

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

        if let Some(uid_part) = token.strip_prefix('@') {
            let (uid, fallback) = match uid_part.split_once('|') {
                Some((u, f)) => (u, Some(f)),
                None => (uid_part, None),
            };
            if let Some(user) = users.get(uid) {
                out.push('@');
                out.push_str(user.best_name());
            } else if let Some(fb) = fallback {
                out.push('@');
                out.push_str(fb);
            } else {
                out.push('@');
                out.push_str(uid);
            }
        } else if let Some(chan_part) = token.strip_prefix('#') {
            if let Some((_, name)) = chan_part.split_once('|') {
                out.push('#');
                out.push_str(name);
            } else {
                out.push('#');
                out.push_str(chan_part);
            }
        } else if let Some(special) = token.strip_prefix('!') {
            let label = special
                .split_once('|')
                .map(|(_, l)| l)
                .unwrap_or(special);
            out.push('@');
            out.push_str(label);
        } else if let Some((url, label)) = token.split_once('|') {
            if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:") {
                out.push_str(label);
                if label != url {
                    out.push_str(" (");
                    out.push_str(url);
                    out.push(')');
                }
            } else {
                out.push_str(label);
            }
        } else {
            out.push_str(token);
        }
    }
    out.push_str(rest);

    let decoded = out
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">");
    let with_emoji = replace_emoji_shortcodes(&decoded);
    sanitize_terminal_text(&with_emoji)
}

/// Maps common Slack `:shortcode:` names to Unicode emoji.
pub fn lookup_emoji(shortcode: &str) -> Option<&'static str> {
    // Strip skin-tone modifier suffix like `:+1::skin-tone-3:` -> `+1`
    let base = shortcode.split("::").next().unwrap_or(shortcode);
    match base {
        "+1" | "thumbsup" => Some("👍"),
        "-1" | "thumbsdown" => Some("👎"),
        "white_check_mark" | "check" => Some("✅"),
        "heavy_check_mark" => Some("✔️"),
        "x" | "cross_mark" => Some("❌"),
        "eyes" => Some("👀"),
        "rocket" => Some("🚀"),
        "heart" | "red_heart" => Some("❤️"),
        "orange_heart" => Some("🧡"),
        "yellow_heart" => Some("💛"),
        "green_heart" => Some("💚"),
        "blue_heart" => Some("💙"),
        "purple_heart" => Some("💜"),
        "tada" => Some("🎉"),
        "fire" => Some("🔥"),
        "pray" => Some("🙏"),
        "clap" => Some("👏"),
        "wave" => Some("👋"),
        "ok_hand" => Some("👌"),
        "raised_hands" => Some("🙌"),
        "muscle" => Some("💪"),
        "point_right" => Some("👉"),
        "point_left" => Some("👈"),
        "point_up" => Some("☝️"),
        "100" => Some("💯"),
        "smile" | "grinning" => Some("😄"),
        "grin" => Some("😁"),
        "joy" => Some("😂"),
        "rofl" => Some("🤣"),
        "slightly_smiling_face" => Some("🙂"),
        "wink" => Some("😉"),
        "blush" => Some("😊"),
        "heart_eyes" => Some("😍"),
        "sunglasses" => Some("😎"),
        "partying_face" => Some("🥳"),
        "thinking_face" => Some("🤔"),
        "sweat_smile" => Some("😅"),
        "sob" => Some("😭"),
        "cry" => Some("😢"),
        "disappointed" => Some("😞"),
        "angry" => Some("😠"),
        "scream" => Some("😱"),
        "exploding_head" => Some("🤯"),
        "saluting_face" => Some("🫡"),
        "melting_face" => Some("🫠"),
        "shrug" | "man-shrugging" | "woman-shrugging" => Some("🤷"),
        "facepalm" | "man-facepalming" | "woman-facepalming" => Some("🤦"),
        "warning" => Some("⚠️"),
        "rotating_light" => Some("🚨"),
        "bug" => Some("🐛"),
        "wrench" => Some("🔧"),
        "hammer" => Some("🔨"),
        "hammer_and_wrench" => Some("🛠️"),
        "gear" => Some("⚙️"),
        "sparkles" => Some("✨"),
        "star" => Some("⭐"),
        "zap" => Some("⚡"),
        "bulb" => Some("💡"),
        "memo" => Some("📝"),
        "link" => Some("🔗"),
        "paperclip" => Some("📎"),
        "lock" => Some("🔒"),
        "unlock" => Some("🔓"),
        "key" => Some("🔑"),
        "calendar" | "date" => Some("📅"),
        "clock" | "watch" => Some("🕒"),
        "hourglass" | "hourglass_flowing_sand" => Some("⏳"),
        "stopwatch" => Some("⏱️"),
        "red_circle" => Some("🔴"),
        "large_green_circle" | "green_circle" => Some("🟢"),
        "large_yellow_circle" | "yellow_circle" => Some("🟡"),
        "large_blue_circle" | "blue_circle" => Some("🔵"),
        "large_purple_circle" | "purple_circle" => Some("🟣"),
        "coffee" => Some("☕"),
        "beer" => Some("🍺"),
        "pizza" => Some("🍕"),
        "ship" => Some("🚢"),
        "package" => Some("📦"),
        "chart_with_upwards_trend" => Some("📈"),
        "chart_with_downwards_trend" => Some("📉"),
        "computer" => Some("💻"),
        "email" | "envelope" => Some("✉️"),
        "bell" => Some("🔔"),
        "mega" | "loudspeaker" => Some("📢"),
        "question" => Some("❓"),
        "exclamation" => Some("❗"),
        "arrow_right" => Some("➡️"),
        "arrow_left" => Some("⬅️"),
        "arrow_up" => Some("⬆️"),
        "arrow_down" => Some("⬇️"),
        "recycle" => Some("♻️"),
        "wastebasket" => Some("🗑️"),
        "mag" => Some("🔍"),
        "pin" | "pushpin" => Some("📌"),
        "bookmark" => Some("🔖"),
        "trophy" => Some("🏆"),
        "medal" => Some("🏅"),
        "skull" => Some("💀"),
        "ghost" => Some("👻"),
        "robot_face" => Some("🤖"),
        _ => None,
    }
}

/// Replaces known `:shortcode:` tokens with Unicode emojis while leaving URLs untouched.
pub fn replace_emoji_shortcodes(input: &str) -> String {
    if !input.contains(':') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b':' {
            // Avoid touching URL schemes like `http://` or `https://`
            if input[i..].starts_with("://") {
                out.push_str("://");
                i += 3;
                continue;
            }
            if let Some(rel_end) = input[i + 1..].find(':') {
                let end = i + 1 + rel_end;
                let code = &input[i + 1..end];
                if !code.is_empty()
                    && code.len() <= 32
                    && code
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+'))
                {
                    if let Some(emoji) = lookup_emoji(code) {
                        out.push_str(emoji);
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Extracts all unique `http://` and `https://` URLs from a raw Slack message text.
pub fn extract_urls(raw: &str) -> Vec<String> {
    let mut urls = Vec::new();
    let mut rest = raw;

    // 1. Extract Slack `<url|label>` or `<url>` tokens
    while let Some(start) = rest.find('<') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('>') else {
            break;
        };
        let token = &after[..end];
        rest = &after[end + 1..];
        let candidate = token.split('|').next().unwrap_or(token);
        if candidate.starts_with("http://") || candidate.starts_with("https://") {
            let clean = candidate.replace("&amp;", "&");
            if !urls.contains(&clean) {
                urls.push(clean);
            }
        }
    }

    // 2. Also scan for bare URLs outside angle brackets
    for word in raw.split_whitespace() {
        let trimmed = word.trim_matches(|c: char| matches!(c, '<' | '>' | '(' | ')' | ',' | '.' | '"' | '\''));
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            let clean = trimmed.split('|').next().unwrap_or(trimmed).replace("&amp;", "&");
            if !urls.contains(&clean) {
                urls.push(clean);
            }
        }
    }

    urls
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else if bytes > 0 {
        format!("{bytes} B")
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_slack_mrkdwn() {
        let mut users = HashMap::new();
        users.insert(
            "U123".to_string(),
            User {
                id: "U123".into(),
                name: "alice".into(),
                display_name: "Alice".into(),
                real_name: "Alice Smith".into(),
                is_bot: false,
                deleted: false,
            },
        );
        let input = "Hey <@U123>, check <#C999|engineering> &amp; <https://example.com|docs> <!here>";
        let got = format_slack_mrkdwn(input, &users);
        assert_eq!(
            got,
            "Hey @Alice, check #engineering & docs (https://example.com) @here"
        );
    }

    #[test]
    fn test_format_mpim_name() {
        let mut users = HashMap::new();
        users.insert(
            "U1".into(),
            User {
                id: "U1".into(),
                name: "alice".into(),
                display_name: "Alice".into(),
                real_name: "Alice Smith".into(),
                is_bot: false,
                deleted: false,
            },
        );
        users.insert(
            "U2".into(),
            User {
                id: "U2".into(),
                name: "charlie".into(),
                display_name: "Charlie".into(),
                real_name: "Charlie Brown".into(),
                is_bot: false,
                deleted: false,
            },
        );
        assert_eq!(
            format_mpim_name("mpdm-alice--bob--charlie-1", &users, Some("bob")),
            Some("Alice, Charlie".to_string())
        );
    }

    #[test]
    fn test_replace_emoji_shortcodes_preserves_urls() {
        let input = "Shipped :rocket: https://example.com:8080/ok :white_check_mark:";
        assert_eq!(
            replace_emoji_shortcodes(input),
            "Shipped 🚀 https://example.com:8080/ok ✅"
        );
    }
}
