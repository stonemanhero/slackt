mod config;
mod slack;
mod tui;

use config::{load_config, AuthConfig};
use slack::client::SlackClient;
use slack::TrafficCounters;
use std::env;
use std::process;
use std::sync::Arc;

fn print_help() {
    let version = env!("CARGO_PKG_VERSION");
    println!(
        "Slackt v{version} — Pure Rust Terminal UI (TUI) Slack Client\n\n\
         USAGE:\n\
         \x20 slackt [OPTIONS]\n\n\
         OPTIONS:\n\
         \x20 --token <TOKEN>       Slack OAuth token (xoxp-...) or session token (xoxc-...)\n\
         \x20 --app-token <XAPP>    Optional App-Level Token (xapp-...) for real-time Socket Mode\n\
         \x20 --cookie <COOKIE>     Slack `d` cookie (xoxd-...) when using session token mode\n\
         \x20 --test                Test authentication (and Socket Mode if xapp set) and exit\n\
         \x20 -h, --help            Show this help message\n\
         \x20 -v, --version         Show version\n\n\
         ENVIRONMENT:\n\
         \x20 SLACKT_TOKEN          Default Slack token if --token is not passed\n\
         \x20 SLACKT_APP_TOKEN      Default App-Level Token (xapp-...) for Socket Mode\n\
         \x20 SLACKT_COOKIE         Default Slack `d` cookie if --cookie is not passed\n\
         \x20 SLACKT_NO_RESIZE=1    Disable automatic 132x40 terminal sizing on startup\n\n\
         CONFIG:\n\
         \x20 Stored securely (0600) at {}",
        config::config_path().display()
    );
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut token: Option<String> = env::var("SLACKT_TOKEN").ok().filter(|s| !s.trim().is_empty());
    let mut app_token: Option<String> = env::var("SLACKT_APP_TOKEN")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let mut cookie: Option<String> = env::var("SLACKT_COOKIE")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let mut test_only = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                print_help();
                return;
            }
            "-v" | "--version" => {
                println!("slackt {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--test" => {
                test_only = true;
            }
            "--token" => {
                if let Some(val) = args.get(i + 1) {
                    token = Some(val.clone());
                    i += 1;
                } else {
                    eprintln!("Error: --token requires a value");
                    process::exit(1);
                }
            }
            "--app-token" => {
                if let Some(val) = args.get(i + 1) {
                    app_token = Some(val.clone());
                    i += 1;
                } else {
                    eprintln!("Error: --app-token requires a value");
                    process::exit(1);
                }
            }
            "--cookie" => {
                if let Some(val) = args.get(i + 1) {
                    cookie = Some(val.clone());
                    i += 1;
                } else {
                    eprintln!("Error: --cookie requires a value");
                    process::exit(1);
                }
            }
            other => {
                eprintln!("Unknown argument: {other}\nRun `slackt --help` for usage.");
                process::exit(1);
            }
        }
        i += 1;
    }

    let cli_auth = match (token, cookie) {
        (Some(t), Some(c)) => Some(AuthConfig::session(t, c)),
        (Some(t), None) => Some(AuthConfig::oauth(t, app_token)),
        _ => None,
    };

    if test_only {
        let auth = cli_auth.or_else(|| load_config().auth);
        let Some(auth) = auth else {
            eprintln!("No Slack credentials found. Pass --token (and --cookie if xoxc) or configure in TUI.");
            process::exit(1);
        };
        let rt = tokio::runtime::Runtime::new().expect("failed to start async runtime");
        let res = rt.block_on(async move {
            let xapp = auth.app_token.clone();
            let client = SlackClient::new(auth, Arc::new(TrafficCounters::default()))?;
            let ws = client.auth_test().await?;
            let channels = client.list_channels().await?;
            let socket_ok = if let Some(tok) = xapp.filter(|s| !s.trim().is_empty()) {
                client.open_socket_connection(&tok).await.map(|_| true)
            } else {
                Ok(false)
            };
            Ok::<_, String>((ws, channels.len(), socket_ok))
        });
        match res {
            Ok((ws, ch_count, socket_res)) => {
                println!(
                    "✓ Connected to {} ({}) as @{} — {} accessible channels/DMs",
                    ws.team, ws.url, ws.user, ch_count
                );
                match socket_res {
                    Ok(true) => println!("✓ Socket Mode (⚡ Live push) verified"),
                    Ok(false) => println!("ℹ Socket Mode not configured (using polling)"),
                    Err(e) => println!("⚠ Socket Mode check failed (will fall back to polling): {e}"),
                }
            }
            Err(e) => {
                eprintln!("✕ Connection failed: {e}");
                process::exit(1);
            }
        }
        return;
    }

    if let Err(e) = tui::run_tui(cli_auth) {
        eprintln!("Slackt TUI error: {e}");
        process::exit(1);
    }
}
