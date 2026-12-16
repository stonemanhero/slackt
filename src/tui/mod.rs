pub mod app;
pub mod theme;
pub mod views;

use crate::config::AuthConfig;
use app::{App, LoopAction};
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyEventKind, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, size as terminal_size, EnterAlternateScreen,
    LeaveAlternateScreen, SetTitle,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io::{self, Write};
use std::time::{Duration, Instant};

const MIN_TARGET_COLS: u16 = 132;
const MIN_TARGET_ROWS: u16 = 40;

fn should_auto_resize() -> bool {
    if std::env::var_os("TMUX").is_some()
        || std::env::var_os("STY").is_some()
        || std::env::var_os("ZELLIJ").is_some()
    {
        return false;
    }
    if let Ok(v) = std::env::var("SLACKT_NO_RESIZE") {
        let lower = v.trim().to_ascii_lowercase();
        if lower == "1" || lower == "true" || lower == "yes" {
            return false;
        }
    }
    if let Ok(term) = std::env::var("TERM") {
        if term == "dumb" || term == "linux" {
            return false;
        }
    }
    true
}

fn request_window_size(cols: u16, rows: u16) {
    let mut stdout = io::stdout();
    let _ = write!(stdout, "\x1b[8;{rows};{cols}t");
    let _ = stdout.flush();
}

fn restore_window_size_if_unchanged(resized: Option<((u16, u16), (u16, u16))>) {
    if let Some(((orig_cols, orig_rows), (target_cols, target_rows))) = resized {
        if let Ok((cur_cols, cur_rows)) = terminal_size() {
            if cur_cols == target_cols && cur_rows == target_rows {
                request_window_size(orig_cols, orig_rows);
            }
        }
    }
}

fn restore_terminal() {
    let mut stdout = io::stdout();
    let _ = write!(stdout, "\x1b[>4;0m");
    let _ = stdout.flush();
    let _ = execute!(stdout, PopKeyboardEnhancementFlags);
    let _ = disable_raw_mode();
    let _ = execute!(
        stdout,
        LeaveAlternateScreen,
        DisableMouseCapture,
        DisableBracketedPaste
    );
}

pub fn run_tui(cli_auth: Option<AuthConfig>) -> io::Result<()> {
    let resized = if should_auto_resize() {
        if let Ok((orig_cols, orig_rows)) = terminal_size() {
            if orig_cols > 0 && orig_rows > 0 {
                let target_cols = orig_cols.max(MIN_TARGET_COLS);
                let target_rows = orig_rows.max(MIN_TARGET_ROWS);
                if target_cols > orig_cols || target_rows > orig_rows {
                    Some(((orig_cols, orig_rows), (target_cols, target_rows)))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        restore_window_size_if_unchanged(resized);
        prev_hook(info);
    }));

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste,
        SetTitle("Slackt")
    )?;
    // Enable Kitty keyboard enhancement (with REPORT_ALL_KEYS_AS_ESCAPE_CODES so
    // Shift+Enter is sent distinctly from Enter) + xterm modifyOtherKeys=2 fallback.
    // Both are harmlessly ignored by terminals that do not support them.
    let _ = execute!(
        stdout,
        PushKeyboardEnhancementFlags(
            KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                | KeyboardEnhancementFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES
        )
    );
    let _ = write!(stdout, "\x1b[>4;2m");
    let _ = stdout.flush();
    if let Some((_, (target_cols, target_rows))) = resized {
        request_window_size(target_cols, target_rows);
    }

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let mut app = App::new(cli_auth);
    let res = run_event_loop(&mut terminal, &mut app);

    restore_terminal();
    restore_window_size_if_unchanged(resized);
    terminal.show_cursor()?;
    res
}

fn run_event_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
) -> io::Result<()> {
    let tick_rate = Duration::from_millis(33); // ~30 FPS responsive UI
    let mut last_tick = Instant::now();

    loop {
        terminal.draw(|f| views::render(f, app))?;

        let timeout = tick_rate.saturating_sub(last_tick.elapsed());
        if event::poll(timeout)? {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    if app.handle_key(key) == LoopAction::Quit {
                        break;
                    }
                }
                Event::Mouse(mouse) => {
                    app.handle_mouse(mouse);
                }
                Event::Paste(text) => {
                    app.handle_paste(&text);
                }
                _ => {}
            }
        }

        if last_tick.elapsed() >= tick_rate {
            app.on_tick();
            last_tick = Instant::now();
        }
    }
    Ok(())
}
