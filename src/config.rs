use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    /// Official Slack User OAuth Token (`xoxp-...`) or Bot Token (`xoxb-...`)
    OAuthToken,
    /// Browser session token (`xoxc-...`) paired with Slack `d` cookie (`xoxd-...`)
    SessionToken,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthConfig {
    pub mode: AuthMode,
    pub token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cookie: Option<String>,
    /// Optional Slack App-Level Token (`xapp-...`) for real-time Socket Mode WebSocket push
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_token: Option<String>,
}

impl AuthConfig {
    pub fn oauth(token: String, app_token: Option<String>) -> Self {
        let clean_app = app_token
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Self {
            mode: AuthMode::OAuthToken,
            token: token.trim().to_string(),
            cookie: None,
            app_token: clean_app,
        }
    }

    pub fn session(token: String, cookie: String) -> Self {
        let mut clean_cookie = cookie.trim().to_string();
        if let Some(stripped) = clean_cookie.strip_prefix("d=") {
            clean_cookie = stripped.to_string();
        }
        Self {
            mode: AuthMode::SessionToken,
            token: token.trim().to_string(),
            cookie: Some(clean_cookie),
            app_token: None,
        }
    }

    pub fn is_valid(&self) -> bool {
        if self.token.trim().is_empty() {
            return false;
        }
        match self.mode {
            AuthMode::OAuthToken => true,
            AuthMode::SessionToken => self
                .cookie
                .as_deref()
                .map(|c| !c.trim().is_empty())
                .unwrap_or(false),
        }
    }

    pub fn mode_label(&self) -> &'static str {
        match self.mode {
            AuthMode::OAuthToken => "OAuth",
            AuthMode::SessionToken => "Session",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<AuthConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_channel_id: Option<String>,
    #[serde(default = "default_poll_secs")]
    pub poll_interval_secs: u64,
    #[serde(default = "default_true")]
    pub notifications_enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub favorites: Vec<String>,
}

impl Default for SavedConfig {
    fn default() -> Self {
        Self {
            auth: None,
            last_channel_id: None,
            poll_interval_secs: default_poll_secs(),
            notifications_enabled: true,
            favorites: Vec::new(),
        }
    }
}

fn default_poll_secs() -> u64 {
    4
}

fn default_true() -> bool {
    true
}

pub fn config_path() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("slackt").join("config.json")
}

pub fn load_config() -> SavedConfig {
    let path = config_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return SavedConfig::default();
    };
    let mut cfg: SavedConfig = serde_json::from_str(&raw).unwrap_or_default();
    cfg.poll_interval_secs = cfg.poll_interval_secs.clamp(2, 60);
    cfg
}

pub fn save_config(cfg: &SavedConfig) -> Result<(), String> {
    let path = config_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create config dir: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }

    let json = serde_json::to_string_pretty(cfg)
        .map_err(|e| format!("Failed to serialize config: {e}"))?;

    let tmp_path = path.with_extension("json.tmp");
    fs::write(&tmp_path, json).map_err(|e| format!("Failed to write temp config: {e}"))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600));
    }

    fs::rename(&tmp_path, &path).map_err(|e| format!("Failed to save config: {e}"))?;
    Ok(())
}

/// Strips C0/C1 control characters (preserving `\n` and `\t`), ANSI escape sequences,
/// and Unicode bidirectional override characters to prevent terminal injection.
pub fn sanitize_terminal_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // Skip CSI / OSC escape sequence if present
            if let Some(&next) = chars.peek() {
                if next == '[' {
                    chars.next();
                    while let Some(ch) = chars.next() {
                        if ('@'..='~').contains(&ch) {
                            break;
                        }
                    }
                    continue;
                } else if next == ']' {
                    chars.next();
                    while let Some(ch) = chars.next() {
                        if ch == '\x07' {
                            break;
                        }
                    }
                    continue;
                }
            }
            continue;
        }
        if is_bidi_override(c) {
            continue;
        }
        if c == '\n' {
            out.push('\n');
        } else if c == '\t' {
            out.push_str("    ");
        } else if c.is_control() {
            continue;
        } else {
            out.push(c);
        }
    }
    out
}

/// Same as `sanitize_terminal_text`, but flattens newlines to spaces for single-line labels.
pub fn sanitize_single_line(input: &str) -> String {
    sanitize_terminal_text(input)
        .replace('\n', " ")
        .trim()
        .to_string()
}

fn is_bidi_override(c: char) -> bool {
    matches!(
        c,
        '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sanitize_strips_ansi_and_bidi() {
        let dirty = "hello \x1b[31mred\x1b[0m \u{202E}world\nnext";
        assert_eq!(sanitize_terminal_text(dirty), "hello red world\nnext");
        assert_eq!(sanitize_single_line(dirty), "hello red world next");
    }

    #[test]
    fn test_session_cookie_strips_d_prefix() {
        let auth = AuthConfig::session("xoxc-123".into(), "d=xoxd-abc".into());
        assert_eq!(auth.cookie.as_deref(), Some("xoxd-abc"));
        assert!(auth.is_valid());
    }
}
