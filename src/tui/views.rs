use crate::config::AuthMode;
use crate::slack::models::{lookup_emoji, ChannelKind};
use crate::slack::SocketState;
use crate::tui::app::{
    quick_switch_matches, resolve_upload_path, App, AttachmentItem, AttachmentsModal,
    ConfirmDeleteModal, ConnectModal, ConnectionState, EditMessageModal, Focus, Overlay,
    QuickSwitchModal, ReactionModal, SearchModal, SidebarRow, UploadModal, REACTION_PRESETS,
};
use crate::tui::theme;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

pub fn render(f: &mut Frame, app: &mut App) {
    let area = f.area();
    app.sidebar_area = Rect::default();
    app.sidebar_list_area = Rect::default();
    app.messages_area = Rect::default();
    app.messages_inner_area = Rect::default();
    app.message_line_ranges.clear();
    app.composer_area = Rect::default();
    app.thread_area = Rect::default();
    app.thread_messages_area = Rect::default();

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // Header bar
            Constraint::Fill(1),   // Main workspace (Sidebar + Chat [+ Thread])
            Constraint::Length(1), // Toast or subtle shortcut hint bar
        ])
        .split(area);

    render_header(f, app, chunks[0]);
    render_body(f, app, chunks[1]);
    render_footer(f, app, chunks[2]);

    // Active overlay modal with dimmed backdrop (matching Linamp)
    if !matches!(app.overlay, Overlay::None) {
        dim_background(f, area);
    }
    match app.overlay.clone() {
        Overlay::None => {}
        Overlay::Connect(modal) => render_connect_modal(f, &modal, area),
        Overlay::QuickSwitch(modal) => render_quick_switch_modal(f, app, &modal, area),
        Overlay::Reaction(modal) => render_reaction_modal(f, &modal, area),
        Overlay::Attachments(modal) => render_attachments_modal(f, &modal, area),
        Overlay::Upload(modal) => render_upload_modal(f, &modal, area),
        Overlay::EditMessage(modal) => render_edit_message_modal(f, &modal, area),
        Overlay::ConfirmDelete(modal) => render_confirm_delete_modal(f, &modal, area),
        Overlay::Search(modal) => render_search_modal(f, app, &modal, area),
        Overlay::ChannelInfo => render_channel_info_modal(f, app, area),
        Overlay::ConfirmQuit => render_confirm_quit_modal(f, area),
        Overlay::Help { scroll } => render_help_modal(f, scroll, area),
    }
}

fn render_header(f: &mut Frame, app: &App, area: Rect) {
    let inner_w = area.width.saturating_sub(2) as usize;
    let (chans, dms) = app.channel_counts();

    let left_label = " Slackt ";
    let ws_name = app
        .workspace
        .as_ref()
        .map(|w| w.team.as_str())
        .unwrap_or("Not connected");
    let stats = format!(
        "│ {ws_name} · {chans} ch · {dms} DM{}",
        if dms == 1 { "" } else { "s" }
    );

    let spinner_frames = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    let spinner = spinner_frames[(app.tick_count as usize / 3) % spinner_frames.len()];

    let (status_txt, status_style) = match app.connection {
        ConnectionState::Connected => ("● Connected".to_string(), theme::running()),
        ConnectionState::Connecting => (format!("{spinner} Connecting"), theme::warn()),
        ConnectionState::Disconnected => ("■ Disconnected".to_string(), theme::muted()),
    };

    let user_txt = app
        .workspace
        .as_ref()
        .map(|w| format!("@{} ", w.user))
        .unwrap_or_else(|| "[c] Connect ".to_string());
    let user_style = if app.workspace.is_some() {
        theme::cyan()
    } else {
        theme::key_badge()
    };

    let mut mode_spans: Vec<Span> = Vec::new();
    let mut mode_len = 0usize;
    if app.connection == ConnectionState::Connected {
        let (bytes_in, bytes_out) = app.bridge.traffic.snapshot();
        let in_txt = format!("↓{}", format_traffic_kb(bytes_in));
        let out_txt = format!("↑{}", format_traffic_kb(bytes_out));

        match app.socket_state {
            SocketState::Connected => {
                // Smooth ~1.2s breathing heartbeat pulse
                const PULSE_FRAMES: [(&str, Color); 6] = [
                    ("◉", Color::Rgb(118, 245, 134)),
                    ("●", Color::Rgb(86, 211, 100)),
                    ("◎", Color::Rgb(68, 178, 128)),
                    ("○", Color::Rgb(62, 138, 108)),
                    ("◎", Color::Rgb(68, 178, 128)),
                    ("●", Color::Rgb(86, 211, 100)),
                ];
                let (dot, color) = PULSE_FRAMES[(app.tick_count as usize / 6) % PULSE_FRAMES.len()];
                let dot_style = Style::default().fg(color).add_modifier(Modifier::BOLD);
                mode_len += dot.chars().count() + 1 + 4 + 3; // "<dot> Live │ "
                mode_spans.push(Span::styled(dot, dot_style));
                mode_spans.push(Span::styled(" Live", theme::running()));
                mode_spans.push(Span::styled(" │ ", theme::muted()));
            }
            SocketState::Connecting => {
                let dot = if (app.tick_count / 8) % 2 == 0 {
                    "◎"
                } else {
                    "◌"
                };
                let txt = format!("{dot} Socket…");
                mode_len += txt.chars().count() + 3;
                mode_spans.push(Span::styled(txt, theme::warn()));
                mode_spans.push(Span::styled(" │ ", theme::muted()));
            }
            SocketState::Off => {
                let txt = "↻ Poll";
                mode_len += txt.chars().count() + 3;
                mode_spans.push(Span::styled(txt, theme::muted()));
                mode_spans.push(Span::styled(" │ ", theme::muted()));
            }
        }

        // Traffic IN / OUT in KB right next to Live/Poll
        mode_len += in_txt.chars().count() + 1 + out_txt.chars().count() + 3;
        mode_spans.push(Span::styled(in_txt, theme::cyan()));
        mode_spans.push(Span::raw(" "));
        mode_spans.push(Span::styled(out_txt, theme::accent()));
        mode_spans.push(Span::styled(" │ ", theme::muted()));

        if !app.auth_mode_label.is_empty() {
            let lbl = app.auth_mode_label.clone();
            mode_len += lbl.chars().count() + 3;
            mode_spans.push(Span::styled(lbl, theme::accent()));
            mode_spans.push(Span::styled(" │ ", theme::muted()));
        }
    }

    let left_len = left_label.chars().count() + stats.chars().count();
    let right_len = mode_len + status_txt.chars().count() + 3 + user_txt.chars().count();
    let pad = inner_w.saturating_sub(left_len + right_len);

    let mut spans = vec![
        Span::styled(left_label, theme::title()),
        Span::styled(stats, theme::muted()),
        Span::raw(" ".repeat(pad)),
    ];
    spans.extend(mode_spans);
    spans.push(Span::styled(status_txt, status_style));
    spans.push(Span::styled(" │ ", theme::muted()));
    spans.push(Span::styled(user_txt, user_style));

    let block = theme::rounded_block();
    f.render_widget(Paragraph::new(Line::from(spans)).block(block), area);
}

fn render_body(f: &mut Frame, app: &mut App, area: Rect) {
    let sidebar_w = if area.width >= 110 { 28 } else { 22 };
    let has_thread = app.thread.is_some();

    let cols = if has_thread && area.width >= 90 {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(sidebar_w),
                Constraint::Fill(3),
                Constraint::Fill(2),
            ])
            .split(area)
    } else {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(sidebar_w), Constraint::Fill(1)])
            .split(area)
    };

    app.sidebar_area = cols[0];
    render_sidebar(f, app, cols[0]);

    let composer_lines = app.composer.split('\n').count() as u16;
    let composer_h = (composer_lines + 2).clamp(4, 8);
    let chat_rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Fill(1), Constraint::Length(composer_h)])
        .split(cols[1]);

    app.messages_area = chat_rows[0];
    app.composer_area = chat_rows[1];

    render_messages(f, app, chat_rows[0]);
    render_composer(f, app, chat_rows[1]);

    if has_thread && cols.len() >= 3 {
        app.thread_area = cols[2];
        render_thread(f, app, cols[2]);
    }
}

fn render_sidebar(f: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focus == Focus::Sidebar;
    let total_unread: usize = app
        .channels
        .iter()
        .map(|c| c.unread_count + c.unread_thread_count)
        .sum();
    let title = if !app.sidebar_filter.is_empty() || app.sidebar_filtering {
        format!(" Conversations [/{}] ", app.sidebar_filter)
    } else if total_unread > 0 {
        format!(" Conversations ({total_unread} new) ")
    } else {
        " Conversations ".to_string()
    };

    let title_style = if total_unread > 0 {
        theme::warn()
    } else if focused {
        theme::accent()
    } else {
        theme::muted()
    };

    let block = if focused {
        theme::rounded_block_active().title(Span::styled(title, title_style))
    } else {
        theme::rounded_block().title(Span::styled(title, title_style))
    };
    let inner = block.inner(area);
    f.render_widget(block, area);

    if inner.height == 0 || inner.width < 4 {
        return;
    }

    let list_area = if app.sidebar_filtering {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Fill(1)])
            .split(inner);
        let filter_line = Line::from(vec![
            Span::styled(" / ", theme::accent()),
            Span::raw(app.sidebar_filter.as_str()),
            Span::styled("▌", theme::accent()),
        ]);
        f.render_widget(Paragraph::new(filter_line), rows[0]);
        rows[1]
    } else {
        inner
    };

    app.sidebar_list_area = list_area;

    let filtered = app.filtered_channel_indices();
    if filtered.is_empty() {
        let msg = if app.connection == ConnectionState::Connecting {
            "Loading channels…"
        } else if app.connection == ConnectionState::Disconnected {
            "Press [c] to connect"
        } else {
            "No matching channels"
        };
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(msg, theme::muted())))
                .alignment(Alignment::Center),
            list_area,
        );
        return;
    }

    let sel_filtered = app.sidebar_selected.min(filtered.len().saturating_sub(1));
    let selected_real_idx = filtered[sel_filtered];
    let rows = app.sidebar_rows();
    let mut selected_visual_row = 0usize;

    let items: Vec<ListItem> = rows
        .iter()
        .enumerate()
        .map(|(vis_idx, row)| match *row {
            SidebarRow::Spacer => ListItem::new(Line::from("")),
            SidebarRow::Header(section) => ListItem::new(Line::from(vec![
                Span::styled(format!(" ── {section} "), theme::muted()),
            ])),
            SidebarRow::Channel(idx) => {
                if idx == selected_real_idx {
                    selected_visual_row = vis_idx;
                }
                let ch = &app.channels[idx];
                let is_active = app.active_channel_id.as_deref() == Some(ch.id.as_str());
                let is_fav = app.is_favorite(&ch.id);
                let (prefix_str, prefix_style) = match ch.kind {
                    ChannelKind::Public => ("# ", theme::muted()),
                    ChannelKind::Private => ("🔒 ", theme::warn()),
                    ChannelKind::Mpim => ("◉ ", theme::accent()),
                    ChannelKind::Direct => match app.is_dm_online(ch) {
                        Some(true) => ("● ", theme::running()),
                        Some(false) => ("○ ", theme::muted()),
                        None => ("@ ", theme::muted()),
                    },
                };
                let has_msg_unread = ch.unread_count > 0 && !is_active;
                let has_thread_unread = ch.unread_thread_count > 0;
                let has_any_unread = has_msg_unread || has_thread_unread;
                let name_style = if is_active {
                    theme::cyan_bold()
                } else if has_any_unread {
                    theme::warn()
                } else {
                    Style::default()
                };

                let marker = if is_active {
                    Span::styled("▸ ", theme::accent())
                } else if has_msg_unread {
                    Span::styled("● ", theme::warn())
                } else if has_thread_unread {
                    Span::styled("↳ ", theme::accent())
                } else {
                    Span::raw("  ")
                };

                let badge = match (has_msg_unread, has_thread_unread) {
                    (true, true) => {
                        let m = if ch.unread_count >= 20 {
                            "20+".to_string()
                        } else {
                            ch.unread_count.to_string()
                        };
                        format!(" ({m} ↳{})", ch.unread_thread_count)
                    }
                    (true, false) => {
                        if ch.unread_count >= 20 {
                            " (20+)".to_string()
                        } else {
                            format!(" ({})", ch.unread_count)
                        }
                    }
                    (false, true) => format!(" (↳{})", ch.unread_thread_count),
                    (false, false) => String::new(),
                };
                let fav_cols: u16 = if is_fav { 2 } else { 0 };
                let prefix_cols: u16 = if ch.kind == ChannelKind::Private { 3 } else { 2 };
                let reserved = 2 + fav_cols + prefix_cols + badge.chars().count() as u16;
                let max_label_w = list_area.width.saturating_sub(reserved).max(4) as usize;
                let label = truncate_str(&app.channel_label(ch), max_label_w);
                let mut spans = vec![
                    marker,
                    Span::styled(prefix_str, prefix_style),
                    Span::styled(label, name_style),
                ];
                if is_fav {
                    spans.push(Span::styled(" ★", theme::warn()));
                }
                if has_any_unread {
                    spans.push(Span::styled(badge, theme::accent()));
                }
                ListItem::new(Line::from(spans))
            }
        })
        .collect();

    app.sidebar_list_state.select(Some(selected_visual_row));
    let list = List::new(items).highlight_style(theme::selected_row());
    f.render_stateful_widget(list, list_area, &mut app.sidebar_list_state);
}

fn render_messages(f: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focus == Focus::Messages;
    let title = if let Some(ch) = app.active_channel() {
        let fav_suffix = if app.is_favorite(&ch.id) { " ★" } else { "" };
        let status_suffix = match app.is_dm_online(ch) {
            Some(true) => " (online)",
            Some(false) => " (away)",
            None => "",
        };
        let name = format!(
            "{} {}{fav_suffix}{status_suffix}",
            ch.kind.prefix(),
            app.channel_label(ch)
        );
        if ch.topic.is_empty() {
            format!(" {name} ")
        } else {
            let max_topic = area.width.saturating_sub(name.len() as u16 + 12) as usize;
            format!(" {name} — {} ", truncate_str(&ch.topic, max_topic.max(10)))
        }
    } else {
        " Messages ".to_string()
    };

    let block = if focused {
        theme::rounded_block_active().title(Span::styled(title, theme::accent()))
    } else {
        theme::rounded_block().title(Span::styled(title, theme::muted()))
    };
    let inner = block.inner(area);
    f.render_widget(block, area);
    app.messages_inner_area = inner;

    if inner.height < 2 || inner.width < 10 {
        return;
    }

    if app.active_channel_id.is_none() {
        render_welcome(f, inner);
        return;
    }

    let msgs = app.active_messages();
    if app.loading_history && msgs.is_empty() {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Loading message history…",
                theme::muted(),
            )))
            .alignment(Alignment::Center),
            inner,
        );
        return;
    }

    if msgs.is_empty() {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "No messages in this channel yet. Press [a] or [Tab] to write one.",
                theme::muted(),
            )))
            .alignment(Alignment::Center),
            inner,
        );
        return;
    }

    let full_w = inner.width as usize;
    let wrap_w = inner.width.saturating_sub(4).max(16) as usize;
    let sel = app
        .selected_message
        .map(|s| s.min(msgs.len().saturating_sub(1)))
        .or_else(|| Some(msgs.len().saturating_sub(1)));

    let mut all_lines: Vec<Line> = Vec::new();
    let mut sel_range: Option<(usize, usize)> = None;
    let mut ranges: Vec<(usize, usize, usize)> = Vec::with_capacity(msgs.len());

    if app.loading_older_history {
        all_lines.push(Line::from(Span::styled(
            "   ↻ Loading older messages…",
            theme::warn(),
        )));
    } else if app
        .active_channel_id
        .as_deref()
        .and_then(|id| app.has_more_history.get(id))
        .copied()
        .unwrap_or(false)
    {
        all_lines.push(Line::from(Span::styled(
            "   ↑ Scroll to top to load older messages",
            theme::muted(),
        )));
    }

    for (idx, m) in msgs.iter().enumerate() {
        let start = all_lines.len();
        let is_sel = focused && sel == Some(idx);
        let msg_lines = build_message_lines(m, &app.users, wrap_w, full_w, is_sel);
        all_lines.extend(msg_lines);
        let end = all_lines.len(); // excludes trailing spacer below
        ranges.push((idx, start, end));
        if sel == Some(idx) {
            sel_range = Some((start, end));
        }
        // Subtle spacing between messages
        all_lines.push(Line::from(""));
    }
    app.message_line_ranges = ranges;

    let viewport_h = inner.height as usize;
    let total_lines = all_lines.len();
    let max_scroll = total_lines.saturating_sub(viewport_h);

    if app.messages_pin_bottom {
        app.messages_scroll_line = max_scroll;
        app.messages_pin_bottom = false;
    } else if let Some((sel_start, sel_end)) = sel_range {
        let mut scroll = app.messages_scroll_line.min(max_scroll);
        if sel_start < scroll {
            scroll = sel_start;
        } else if sel_end > scroll + viewport_h {
            if sel_end.saturating_sub(sel_start) >= viewport_h {
                scroll = sel_start;
            } else {
                scroll = sel_end.saturating_sub(viewport_h);
            }
        }
        app.messages_scroll_line = scroll.min(max_scroll);
    } else {
        app.messages_scroll_line = app.messages_scroll_line.min(max_scroll);
    }

    let start_idx = app.messages_scroll_line;
    let end_idx = (start_idx + viewport_h).min(total_lines);
    let visible_lines = all_lines[start_idx..end_idx].to_vec();

    f.render_widget(Paragraph::new(visible_lines), inner);
}

fn build_message_lines<'a>(
    m: &crate::slack::models::Message,
    users: &std::collections::HashMap<String, crate::slack::models::User>,
    wrap_w: usize,
    full_w: usize,
    highlight: bool,
) -> Vec<Line<'a>> {
    let mut lines: Vec<Line<'a>> = Vec::new();

    // Header line: timestamp + author + edited tag
    let mut hdr_spans = vec![
        Span::styled(format!(" {} ", m.formatted_time()), theme::muted()),
        Span::styled(m.author_name(users), theme::cyan_bold()),
    ];
    if m.edited {
        hdr_spans.push(Span::styled(" (edited)", theme::muted()));
    }
    lines.push(Line::from(hdr_spans));

    // Message body lines (skip when message is file/image-only with no text)
    let formatted = m.formatted_text(users);
    if !formatted.trim().is_empty() {
        let mut in_code_block = false;
        let code_style = Style::default().fg(theme::SUCCESS);
        for raw_line in formatted.split('\n') {
            if raw_line.trim_start().starts_with("```") {
                in_code_block = !in_code_block;
                let rest = raw_line.trim_start().trim_start_matches("```").trim();
                if !rest.is_empty() {
                    lines.push(Line::from(vec![
                        Span::styled("   │ ", theme::muted()),
                        Span::styled(rest.to_string(), code_style),
                    ]));
                }
                continue;
            }
            if in_code_block {
                lines.push(Line::from(vec![
                    Span::styled("   │ ", theme::muted()),
                    Span::styled(raw_line.to_string(), code_style),
                ]));
            } else {
                lines.extend(render_styled_message_lines(raw_line, wrap_w));
            }
        }
    }

    // Attachments / images / files
    if !m.files.is_empty() {
        let mut file_spans = vec![Span::raw("   ")];
        for f in &m.files {
            let size = f.size_label();
            let label = if size.is_empty() {
                format!("[{} {}] ", f.icon(), f.name)
            } else {
                format!("[{} {} ({size})] ", f.icon(), f.name)
            };
            let style = if f.is_image() {
                theme::cyan()
            } else {
                theme::warn()
            };
            file_spans.push(Span::styled(label, style));
        }
        file_spans.push(Span::styled("([o] open)", theme::muted()));
        lines.push(Line::from(file_spans));
    }

    // Links, reactions & thread reply indicator
    let link_count = crate::slack::models::extract_urls(&m.text).len();
    if link_count > 0 || !m.reactions.is_empty() || m.reply_count > 0 {
        let mut meta = vec![Span::raw("   ")];
        if link_count > 0 {
            meta.push(Span::styled(
                format!(
                    "🔗 {} link{} ",
                    link_count,
                    if link_count == 1 { "" } else { "s" }
                ),
                theme::cyan(),
            ));
            meta.push(Span::styled("([o] open)  ", theme::muted()));
        }
        if m.reply_count > 0 {
            let reply_label = format!(
                "↳ {} repl{}",
                m.reply_count,
                if m.reply_count == 1 { "y" } else { "ies" }
            );
            if m.has_unread_replies {
                meta.push(Span::styled(format!("{reply_label} ● new  "), theme::warn()));
            } else {
                meta.push(Span::styled(format!("{reply_label}  "), theme::accent()));
            }
        }
        for r in &m.reactions {
            let icon = lookup_emoji(&r.name)
                .map(|e| e.to_string())
                .unwrap_or_else(|| format!(":{}:", r.name));
            meta.push(Span::styled(
                format!("[{icon} {}] ", r.count),
                theme::muted(),
            ));
        }
        lines.push(Line::from(meta));
    }

    if highlight {
        let hl = theme::selected_row();
        for line in &mut lines {
            let cur_w = line.width();
            if cur_w < full_w {
                line.spans.push(Span::raw(" ".repeat(full_w - cur_w)));
            }
            *line = line.clone().style(hl);
        }
    }

    lines
}

fn render_composer(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.focus == Focus::Composer;
    let target = app
        .active_channel()
        .map(|c| format!("{} {}", c.kind.prefix(), app.channel_label(c)))
        .unwrap_or_else(|| "channel".to_string());
    let title = format!(" Message {target} ");

    let block = if focused {
        theme::rounded_block_active().title(Span::styled(title, theme::accent()))
    } else {
        theme::rounded_block().title(Span::styled(title, theme::muted()))
    };
    let inner = block.inner(area);
    f.render_widget(block, area);

    if app.composer.is_empty() && !focused {
        let placeholder = Line::from(vec![
            Span::styled(" Press ", theme::muted()),
            Span::styled("[a]", theme::key_badge()),
            Span::styled(" or ", theme::muted()),
            Span::styled("[Tab]", theme::key_badge()),
            Span::styled(format!(" to message {target}…"), theme::muted()),
        ]);
        f.render_widget(Paragraph::new(placeholder), inner);
        return;
    }

    let (lines, cursor_line) =
        build_multiline_input_lines(&app.composer, app.composer_cursor, focused, theme::accent());
    let visible_h = inner.height.max(1) as usize;
    let scroll_y = cursor_line.saturating_sub(visible_h.saturating_sub(1)) as u16;

    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll_y, 0)),
        inner,
    );
}

fn render_thread(f: &mut Frame, app: &mut App, area: Rect) {
    let Some(thread) = &app.thread else {
        return;
    };
    let focused = app.focus == Focus::Thread;
    let title = format!(
        " Thread ({} msg{}) ",
        thread.messages.len(),
        if thread.messages.len() == 1 { "" } else { "s" }
    );

    let block = if focused {
        theme::rounded_block_active().title(Span::styled(title, theme::accent()))
    } else {
        theme::rounded_block().title(Span::styled(title, theme::muted()))
    };
    let inner = block.inner(area);
    f.render_widget(block, area);

    if inner.height < 5 || inner.width < 12 {
        return;
    }

    let reply_lines = thread.input.split('\n').count() as u16;
    let reply_h = (reply_lines + 2).clamp(3, 6);
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Fill(1), Constraint::Length(reply_h)])
        .split(inner);

    app.thread_messages_area = rows[0];

    let full_w = rows[0].width as usize;
    let wrap_w = rows[0].width.saturating_sub(4).max(12) as usize;
    let msgs_len = thread.messages.len();
    let sel = thread
        .selected_message
        .map(|s| s.min(msgs_len.saturating_sub(1)))
        .or_else(|| (msgs_len > 0).then_some(msgs_len - 1));

    let mut all_lines: Vec<Line> = Vec::new();
    let mut sel_range: Option<(usize, usize)> = None;
    let mut ranges: Vec<(usize, usize, usize)> = Vec::with_capacity(msgs_len);

    for (idx, m) in thread.messages.iter().enumerate() {
        let start = all_lines.len();
        let is_sel = focused && sel == Some(idx);
        let msg_lines = build_message_lines(m, &app.users, wrap_w, full_w, is_sel);
        all_lines.extend(msg_lines);
        let end = all_lines.len();
        ranges.push((idx, start, end));
        if sel == Some(idx) {
            sel_range = Some((start, end));
        }
        all_lines.push(Line::from(""));
    }

    let viewport_h = rows[0].height as usize;
    let total_lines = all_lines.len();
    let max_scroll = total_lines.saturating_sub(viewport_h);

    let scroll_line = if let Some(t) = &mut app.thread {
        t.message_line_ranges = ranges;
        if t.pin_bottom {
            t.scroll_line = max_scroll;
            t.pin_bottom = false;
        } else if let Some((sel_start, sel_end)) = sel_range {
            let mut scroll = t.scroll_line.min(max_scroll);
            if sel_start < scroll {
                scroll = sel_start;
            } else if sel_end > scroll + viewport_h {
                if sel_end.saturating_sub(sel_start) >= viewport_h {
                    scroll = sel_start;
                } else {
                    scroll = sel_end.saturating_sub(viewport_h);
                }
            }
            t.scroll_line = scroll.min(max_scroll);
        } else {
            t.scroll_line = t.scroll_line.min(max_scroll);
        }
        t.scroll_line
    } else {
        0
    };

    let end_idx = (scroll_line + viewport_h).min(total_lines);
    let visible_lines = all_lines[scroll_line..end_idx].to_vec();
    f.render_widget(Paragraph::new(visible_lines), rows[0]);

    let Some(thread) = &app.thread else {
        return;
    };

    // Reply box
    let reply_block = if focused {
        theme::rounded_block_active().title(Span::styled(
            " Reply (↑↓ select, Ctrl+O open, Enter send) ",
            theme::cyan(),
        ))
    } else {
        theme::rounded_block().title(Span::styled(" Reply ", theme::muted()))
    };
    let (reply_text, cursor_line) =
        build_multiline_input_lines(&thread.input, thread.cursor, focused, theme::cyan());
    let visible_h = rows[1].height.saturating_sub(2).max(1) as usize;
    let scroll_y = cursor_line.saturating_sub(visible_h.saturating_sub(1)) as u16;
    f.render_widget(
        Paragraph::new(reply_text)
            .block(reply_block)
            .wrap(Wrap { trim: false })
            .scroll((scroll_y, 0)),
        rows[1],
    );
}

fn build_multiline_input_lines<'a>(
    text: &str,
    cursor: usize,
    focused: bool,
    prompt_style: Style,
) -> (Vec<Line<'a>>, usize) {
    let chars: Vec<char> = text.chars().collect();
    let cur = cursor.min(chars.len());
    let before: String = chars[..cur].iter().collect();
    let after: String = chars[cur..].iter().collect();

    let before_parts: Vec<&str> = before.split('\n').collect();
    let after_parts: Vec<&str> = after.split('\n').collect();
    let cursor_line = before_parts.len().saturating_sub(1);

    let mut lines: Vec<Line<'a>> = Vec::new();
    for (i, part) in before_parts.iter().enumerate() {
        let prefix = if i == 0 {
            Span::styled(" > ", prompt_style)
        } else {
            Span::styled(" · ", theme::muted())
        };
        if i + 1 < before_parts.len() {
            lines.push(Line::from(vec![prefix, Span::raw((*part).to_string())]));
        } else {
            // Cursor sits at the end of the last `before` segment, followed by first `after` segment
            let mut spans = vec![prefix, Span::raw((*part).to_string())];
            if focused {
                spans.push(Span::styled("▌", theme::accent()));
            }
            if let Some(first_after) = after_parts.first() {
                if !first_after.is_empty() {
                    spans.push(Span::raw((*first_after).to_string()));
                }
            }
            lines.push(Line::from(spans));
        }
    }

    for part in after_parts.iter().skip(1) {
        lines.push(Line::from(vec![
            Span::styled(" · ", theme::muted()),
            Span::raw((*part).to_string()),
        ]));
    }

    (lines, cursor_line)
}

fn render_welcome(f: &mut Frame, area: Rect) {
    let version = env!("CARGO_PKG_VERSION");
    let content = vec![
        Line::from(vec![
            Span::styled("Slackt", theme::title()),
            Span::styled(format!("  v{version}"), theme::cyan()),
            Span::styled("  —  Pure Rust Terminal Slack Client", theme::muted()),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("Press ", theme::muted()),
            Span::styled("[c]", theme::key_badge()),
            Span::styled(" to connect to your workspace   ·   ", theme::muted()),
            Span::styled("[h]", theme::key_badge()),
            Span::styled(" for shortcuts", theme::muted()),
        ]),
    ];

    let top_pad = area.height.saturating_sub(content.len() as u16) / 2;
    let mut lines = Vec::with_capacity(top_pad as usize + content.len());
    for _ in 0..top_pad {
        lines.push(Line::from(""));
    }
    lines.extend(content);

    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), area);
}

fn render_footer(f: &mut Frame, app: &App, area: Rect) {
    if let Some(toast) = app.active_toast() {
        let (prefix, style) = if toast.is_error {
            (" ✕ ", theme::danger())
        } else {
            (" ✓ ", theme::running())
        };
        let line = Line::from(vec![
            Span::styled(prefix, style),
            Span::styled(toast.message.as_str(), style),
        ]);
        f.render_widget(Paragraph::new(line), area);
        return;
    }

    let hints = Line::from(vec![
        Span::styled(" [Tab]", theme::key_badge()),
        Span::styled(" Switch pane  ", theme::muted()),
        Span::styled("[Ctrl+K]", theme::key_badge()),
        Span::styled(" Jump  ", theme::muted()),
        Span::styled("[t]", theme::key_badge()),
        Span::styled(" Thread  ", theme::muted()),
        Span::styled("[o]", theme::key_badge()),
        Span::styled(" Open  ", theme::muted()),
        Span::styled("[u]", theme::key_badge()),
        Span::styled(" Upload  ", theme::muted()),
        Span::styled("[e]", theme::key_badge()),
        Span::styled(" React  ", theme::muted()),
        Span::styled("[c]", theme::key_badge()),
        Span::styled(" Connect  ", theme::muted()),
        Span::styled("[h]", theme::key_badge()),
        Span::styled(" Help  ", theme::muted()),
        Span::styled("[q]", theme::key_badge()),
        Span::styled(" Quit", theme::muted()),
    ]);
    f.render_widget(Paragraph::new(hints), area);
}

fn render_connect_modal(f: &mut Frame, modal: &ConnectModal, area: Rect) {
    let popup = centered_rect(78, 66, area);
    f.render_widget(Clear, popup);

    let block = theme::rounded_block_active()
        .title(Span::styled(" Connect to Slack Workspace ", theme::accent()));
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let oauth_tab = if modal.mode == AuthMode::OAuthToken {
        Span::styled(" ● OAuth Token (xoxp-...) ", theme::selected_row().fg(theme::ACCENT))
    } else {
        Span::styled(" ○ OAuth Token (xoxp-...) ", theme::muted())
    };
    let session_tab = if modal.mode == AuthMode::SessionToken {
        Span::styled(
            " ● Browser Session (xoxc + d cookie) ",
            theme::selected_row().fg(theme::ACCENT),
        )
    } else {
        Span::styled(" ○ Browser Session (xoxc + d cookie) ", theme::muted())
    };

    let mut lines = vec![
        Line::from(vec![
            Span::styled(" Mode: ", theme::muted()),
            oauth_tab,
            Span::raw("  "),
            session_tab,
            Span::styled("   [Ctrl+T / F2 to switch]", theme::muted()),
        ]),
        Line::from(""),
    ];

    let tok_label = match modal.mode {
        AuthMode::OAuthToken => "User OAuth Token (xoxp-...):",
        AuthMode::SessionToken => "Session Token (xoxc-...):",
    };
    lines.push(Line::from(Span::styled(
        format!(" {tok_label}"),
        if modal.active_field == 0 {
            theme::cyan_bold()
        } else {
            theme::muted()
        },
    )));
    lines.push(render_input_line(
        &modal.token_input,
        modal.token_cursor,
        modal.active_field == 0,
    ));

    if modal.mode == AuthMode::OAuthToken {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            " App-Level Token (xapp-..., optional — enables ⚡ real-time Socket Mode push):",
            if modal.active_field == 1 {
                theme::cyan_bold()
            } else {
                theme::muted()
            },
        )));
        lines.push(render_input_line(
            &modal.app_token_input,
            modal.app_token_cursor,
            modal.active_field == 1,
        ));
    } else {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            " Slack `d` Cookie (xoxd-...):",
            if modal.active_field == 1 {
                theme::cyan_bold()
            } else {
                theme::muted()
            },
        )));
        lines.push(render_input_line(
            &modal.cookie_input,
            modal.cookie_cursor,
            modal.active_field == 1,
        ));
    }

    lines.push(Line::from(""));
    match modal.mode {
        AuthMode::OAuthToken => {
            lines.push(Line::from(Span::styled(
                " How to get an OAuth token (recommended for corporate workspaces):",
                theme::warn(),
            )));
            lines.push(Line::from(Span::styled(
                "  1. Open https://api.slack.com/apps → Create New App → From scratch",
                theme::muted(),
            )));
            lines.push(Line::from(Span::styled(
                "  2. OAuth & Permissions → User Token Scopes: channels:read, channels:history,",
                theme::muted(),
            )));
            lines.push(Line::from(Span::styled(
                "     groups:read, groups:history, im:read, im:history, chat:write, users:read, reactions:write",
                theme::muted(),
            )));
            lines.push(Line::from(Span::styled(
                "  3. Install to Workspace → paste the `xoxp-...` User OAuth Token above.",
                theme::muted(),
            )));
        }
        AuthMode::SessionToken => {
            lines.push(Line::from(Span::styled(
                " Browser Session mode (if admin approval blocks custom apps):",
                theme::warn(),
            )));
            lines.push(Line::from(Span::styled(
                "  1. Open Slack in your browser → DevTools → Network → copy `xoxc-...` token",
                theme::muted(),
            )));
            lines.push(Line::from(Span::styled(
                "  2. Application → Cookies → copy the `d` cookie value (`xoxd-...`)",
                theme::muted(),
            )));
            lines.push(Line::from(Span::styled(
                "  Note: Stored locally with 0600 permissions in ~/.config/slackt/config.json",
                theme::muted(),
            )));
        }
    }

    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled(" [Enter]", theme::key_badge()),
        Span::styled(" Save & Connect   ", theme::muted()),
        Span::styled("[Tab]", theme::key_badge()),
        Span::styled(" Next field   ", theme::muted()),
        Span::styled("[Ctrl+T]", theme::key_badge()),
        Span::styled(" Switch mode   ", theme::muted()),
        Span::styled("[Esc]", theme::key_badge()),
        Span::styled(" Cancel", theme::muted()),
    ]));

    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn render_input_line<'a>(value: &str, cursor: usize, active: bool) -> Line<'a> {
    let chars: Vec<char> = value.chars().collect();
    let cur = cursor.min(chars.len());
    // Mask middle of long tokens for shoulder-surfing safety while keeping prefix/suffix visible
    let display = if chars.len() > 24 && !active {
        let prefix: String = chars[..10].iter().collect();
        let suffix: String = chars[chars.len() - 6..].iter().collect();
        format!("{prefix}••••••••{suffix}")
    } else {
        value.to_string()
    };

    if !active {
        return Line::from(vec![
            Span::styled("  > ", theme::muted()),
            Span::styled(display, theme::muted()),
        ]);
    }

    let before: String = chars[..cur].iter().collect();
    let after: String = chars[cur..].iter().collect();
    Line::from(vec![
        Span::styled("  > ", theme::accent()),
        Span::raw(before),
        Span::styled("▌", theme::accent()),
        Span::raw(after),
    ])
}

fn render_quick_switch_modal(
    f: &mut Frame,
    app: &App,
    modal: &QuickSwitchModal,
    area: Rect,
) {
    let popup = centered_rect(58, 60, area);
    f.render_widget(Clear, popup);

    let block = theme::rounded_block_active()
        .title(Span::styled(" Jump to Channel or DM (Ctrl+K) ", theme::accent()));
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .split(inner);

    let input_line = Line::from(vec![
        Span::styled(" > ", theme::accent()),
        Span::raw(modal.query.as_str()),
        Span::styled("▌", theme::accent()),
    ]);
    f.render_widget(Paragraph::new(input_line), rows[0]);

    let matches = quick_switch_matches(&app.channels, &app.users, &modal.query);
    let items: Vec<ListItem> = matches
        .iter()
        .map(|&idx| {
            let ch = &app.channels[idx];
            let has_msg_unread =
                ch.unread_count > 0 && app.active_channel_id.as_deref() != Some(ch.id.as_str());
            let has_thread_unread = ch.unread_thread_count > 0;
            let has_unread = has_msg_unread || has_thread_unread;
            let is_fav = app.is_favorite(&ch.id);
            let (prefix_str, prefix_style) = if ch.kind == ChannelKind::Direct {
                match app.is_dm_online(ch) {
                    Some(true) => ("● ", theme::running()),
                    Some(false) => ("○ ", theme::muted()),
                    None => ("@ ", theme::cyan()),
                }
            } else {
                (
                    match ch.kind {
                        ChannelKind::Public => "# ",
                        ChannelKind::Private => "🔒 ",
                        ChannelKind::Mpim => "◉ ",
                        ChannelKind::Direct => "@ ",
                    },
                    theme::cyan(),
                )
            };
            let mut spans = vec![
                if has_msg_unread {
                    Span::styled("● ", theme::warn())
                } else if has_thread_unread {
                    Span::styled("↳ ", theme::accent())
                } else {
                    Span::raw("  ")
                },
                Span::styled(prefix_str, prefix_style),
                Span::styled(
                    app.channel_label(ch),
                    if has_unread {
                        theme::warn()
                    } else {
                        Style::default()
                    },
                ),
            ];
            if is_fav {
                spans.push(Span::styled(" ★", theme::warn()));
            }
            if has_unread {
                let badge = match (has_msg_unread, has_thread_unread) {
                    (true, true) => format!(" ({} ↳{})", ch.unread_count, ch.unread_thread_count),
                    (true, false) => {
                        if ch.unread_count >= 20 {
                            " (20+)".to_string()
                        } else {
                            format!(" ({})", ch.unread_count)
                        }
                    }
                    (false, true) => format!(" (↳{})", ch.unread_thread_count),
                    (false, false) => String::new(),
                };
                spans.push(Span::styled(badge, theme::accent()));
            }
            spans.push(Span::styled(format!("  ({})", ch.kind.label()), theme::muted()));
            ListItem::new(Line::from(spans))
        })
        .collect();

    let sel = if matches.is_empty() {
        None
    } else {
        Some(modal.selected.min(matches.len() - 1))
    };
    let mut state = ListState::default().with_selected(sel);
    f.render_stateful_widget(
        List::new(items).highlight_style(theme::selected_row()),
        rows[1],
        &mut state,
    );

    let hint = Line::from(vec![
        Span::styled(" [Enter]", theme::key_badge()),
        Span::styled(" Open   ", theme::muted()),
        Span::styled("[Esc]", theme::key_badge()),
        Span::styled(" Cancel", theme::muted()),
    ]);
    f.render_widget(Paragraph::new(hint), rows[2]);
}

fn render_reaction_modal(f: &mut Frame, modal: &ReactionModal, area: Rect) {
    let popup = centered_rect(58, 30, area);
    f.render_widget(Clear, popup);

    let block =
        theme::rounded_block_active().title(Span::styled(" Add Reaction ", theme::accent()));
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let mut preset_spans = vec![Span::raw(" ")];
    for (i, (name, emoji)) in REACTION_PRESETS.iter().enumerate() {
        let style = if i == modal.selected_preset && modal.input.is_empty() {
            theme::selected_row().fg(theme::ACCENT)
        } else {
            theme::muted()
        };
        preset_spans.push(Span::styled(format!(" {emoji} :{name}: "), style));
    }

    let lines = vec![
        Line::from(Span::styled(
            " Pick with ←/→ or type any Slack emoji name:",
            theme::muted(),
        )),
        Line::from(""),
        Line::from(preset_spans),
        Line::from(""),
        Line::from(vec![
            Span::styled(" : ", theme::accent()),
            Span::raw(modal.input.as_str()),
            Span::styled("▌", theme::accent()),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled(" [Enter]", theme::key_badge()),
            Span::styled(" React   ", theme::muted()),
            Span::styled("[Esc]", theme::key_badge()),
            Span::styled(" Cancel", theme::muted()),
        ]),
    ];
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn render_attachments_modal(f: &mut Frame, modal: &AttachmentsModal, area: Rect) {
    let popup = centered_rect(72, 52, area);
    f.render_widget(Clear, popup);

    let block = theme::rounded_block_active()
        .title(Span::styled(" Links, Images & Files ", theme::accent()));
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Fill(1), Constraint::Length(1)])
        .split(inner);

    let max_w = rows[0].width.saturating_sub(14) as usize;
    let items: Vec<ListItem> = modal
        .items
        .iter()
        .map(|item| match item {
            AttachmentItem::Link(url) => ListItem::new(Line::from(vec![
                Span::styled("  🔗 ", theme::cyan()),
                Span::styled(
                    truncate_str(url, max_w),
                    theme::cyan().add_modifier(Modifier::UNDERLINED),
                ),
            ])),
            AttachmentItem::File(file) => {
                let size = file.size_label();
                let meta = if size.is_empty() {
                    file.mimetype.clone()
                } else if file.mimetype.is_empty() {
                    size
                } else {
                    format!("{size} · {}", file.mimetype)
                };
                let style = if file.is_image() {
                    theme::cyan_bold()
                } else {
                    theme::warn()
                };
                ListItem::new(Line::from(vec![
                    Span::styled(format!("  {} ", file.icon()), style),
                    Span::styled(truncate_str(&file.name, max_w.saturating_sub(16)), style),
                    Span::styled(format!("  ({meta})"), theme::muted()),
                ]))
            }
        })
        .collect();

    let sel = if modal.items.is_empty() {
        None
    } else {
        Some(modal.selected.min(modal.items.len() - 1))
    };
    let mut state = ListState::default().with_selected(sel);
    f.render_stateful_widget(
        List::new(items).highlight_style(theme::selected_row()),
        rows[0],
        &mut state,
    );

    let hint = Line::from(vec![
        Span::styled(" [Enter]", theme::key_badge()),
        Span::styled(" Open   ", theme::muted()),
        Span::styled("[d]", theme::key_badge()),
        Span::styled(" Save to ~/Downloads   ", theme::muted()),
        Span::styled("[Esc]", theme::key_badge()),
        Span::styled(" Close", theme::muted()),
    ]);
    f.render_widget(Paragraph::new(hint), rows[1]);
}

/// Parses inline Slack `*bold*` spans, highlights URLs (cyan + underlined), `@mentions`
/// (neon purple), and `#channels` (cyan), and wraps to `wrap_w` while keeping URL
/// styling continuous across wrapped lines.
fn render_styled_message_lines<'a>(raw_line: &str, wrap_w: usize) -> Vec<Line<'a>> {
    if raw_line.is_empty() {
        return vec![Line::from(vec![Span::raw("   ")])];
    }

    let styled_segments = tokenize_styled_segments(raw_line);
    let max_w = wrap_w.max(8);

    let mut out_lines: Vec<Line<'a>> = Vec::new();
    let mut cur_spans: Vec<Span<'a>> = vec![Span::raw("   ")];
    let mut cur_len = 0usize;

    for (seg_text, seg_style) in styled_segments {
        let seg_len = seg_text.chars().count();
        if cur_len > 0 && cur_len + seg_len > max_w && seg_len <= max_w {
            // Trim trailing space on previous span before breaking line
            if let Some(last) = cur_spans.last_mut() {
                let trimmed = last.content.trim_end_matches(' ').to_string();
                last.content = trimmed.into();
            }
            out_lines.push(Line::from(cur_spans));
            cur_spans = vec![Span::raw("   ")];
            cur_len = 0;
            let trimmed_start = seg_text.trim_start_matches(' ');
            if !trimmed_start.is_empty() {
                cur_len += trimmed_start.chars().count();
                cur_spans.push(Span::styled(trimmed_start.to_string(), seg_style));
            }
            continue;
        }

        if seg_len > max_w {
            // Long token (e.g. a long URL): break across lines while keeping its exact style!
            let mut buf = String::new();
            let mut buf_len = 0usize;
            for ch in seg_text.chars() {
                if cur_len + buf_len >= max_w {
                    if !buf.is_empty() {
                        cur_spans.push(Span::styled(std::mem::take(&mut buf), seg_style));
                        buf_len = 0;
                    }
                    out_lines.push(Line::from(cur_spans));
                    cur_spans = vec![Span::raw("   ")];
                    cur_len = 0;
                }
                buf.push(ch);
                buf_len += 1;
            }
            if !buf.is_empty() {
                cur_len += buf_len;
                cur_spans.push(Span::styled(buf, seg_style));
            }
        } else {
            cur_len += seg_len;
            cur_spans.push(Span::styled(seg_text, seg_style));
        }
    }

    out_lines.push(Line::from(cur_spans));
    out_lines
}

/// Splits a single logical line into `(text, Style)` tokens with inline `` `code` ``,
/// `*bold*`, URLs, `@mentions`, and `#channels` styled before line-wrapping.
fn tokenize_styled_segments(raw_line: &str) -> Vec<(String, Style)> {
    let mut out: Vec<(String, Style)> = Vec::new();
    let code_style = Style::default().fg(theme::SUCCESS);

    for (code_chunk, is_code) in split_inline_code(raw_line) {
        if is_code {
            out.push((format!("`{code_chunk}`"), code_style));
            continue;
        }
        for (chunk, is_bold) in split_inline_bold(code_chunk) {
            let base_style = if is_bold {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let link_style = if is_bold {
                theme::cyan().add_modifier(Modifier::UNDERLINED | Modifier::BOLD)
            } else {
                theme::cyan().add_modifier(Modifier::UNDERLINED)
            };

            for token in chunk.split_inclusive(' ') {
                let (core, trailing_space) = match token.strip_suffix(' ') {
                    Some(c) => (c, " "),
                    None => (token, ""),
                };

                let leading = core
                    .chars()
                    .take_while(|c| matches!(c, '(' | '[' | '"' | '\''))
                    .collect::<String>();
                let after_lead = &core[leading.len()..];
                let trailing_punct: String = after_lead
                    .chars()
                    .rev()
                    .take_while(|c| {
                        matches!(c, ')' | ']' | ',' | '.' | ';' | '!' | '?' | '"' | '\'')
                    })
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect();
                let body_end = after_lead.len().saturating_sub(trailing_punct.len());
                let body = &after_lead[..body_end];

                if !leading.is_empty() {
                    out.push((leading, base_style));
                }
                if body.starts_with("http://") || body.starts_with("https://") {
                    out.push((body.to_string(), link_style));
                } else if body.starts_with('@') && body.len() > 1 {
                    out.push((body.to_string(), theme::accent()));
                } else if body.starts_with('#') && body.len() > 1 {
                    out.push((body.to_string(), theme::cyan()));
                } else if !body.is_empty() {
                    out.push((body.to_string(), base_style));
                }
                if !trailing_punct.is_empty() {
                    out.push((trailing_punct, base_style));
                }
                if !trailing_space.is_empty() {
                    out.push((trailing_space.to_string(), base_style));
                }
            }
        }
    }
    out
}

/// Splits paired inline `` `code` `` spans on a single line while leaving lone backticks untouched.
fn split_inline_code(line: &str) -> Vec<(&str, bool)> {
    let mut parts = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find('`') {
        let after = &rest[start + 1..];
        if let Some(end) = after.find('`') {
            if end > 0 {
                if start > 0 {
                    parts.push((&rest[..start], false));
                }
                parts.push((&after[..end], true));
                rest = &after[end + 1..];
                continue;
            }
        }
        parts.push((&rest[..start + 1], false));
        rest = after;
    }
    if !rest.is_empty() {
        parts.push((rest, false));
    }
    parts
}

/// Splits paired Slack `*bold*` markers on a single line while leaving lone `*` untouched.
fn split_inline_bold(line: &str) -> Vec<(&str, bool)> {
    let mut parts = Vec::new();
    let mut rest = line;

    while let Some(start) = rest.find('*') {
        let after_start = &rest[start + 1..];
        if let Some(end) = after_start.find('*') {
            if end > 0 && !after_start.starts_with(' ') && !after_start[..end].ends_with(' ') {
                if start > 0 {
                    parts.push((&rest[..start], false));
                }
                parts.push((&after_start[..end], true));
                rest = &after_start[end + 1..];
                continue;
            }
        }
        // Not a valid bold pair; emit up through this `*` as plain text
        parts.push((&rest[..start + 1], false));
        rest = after_start;
    }
    if !rest.is_empty() {
        parts.push((rest, false));
    }
    parts
}

fn render_channel_info_modal(f: &mut Frame, app: &App, area: Rect) {
    let Some(ch) = app.active_channel() else {
        return;
    };
    let popup = centered_rect(64, 42, area);
    f.render_widget(Clear, popup);

    let block =
        theme::rounded_block_active().title(Span::styled(" Channel Info ", theme::accent()));
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let lines = vec![
        Line::from(""),
        info_row("Name", &format!("{} {}", ch.kind.prefix(), ch.display_label(&app.users)), theme::heading()),
        info_row("Type", ch.kind.label(), theme::cyan()),
        info_row("Channel ID", &ch.id, theme::muted()),
        info_row("Members", &ch.num_members.to_string(), theme::cyan()),
        Line::from(""),
        info_row(
            "Topic",
            if ch.topic.is_empty() { "(none)" } else { &ch.topic },
            Style::default(),
        ),
        info_row(
            "Purpose",
            if ch.purpose.is_empty() { "(none)" } else { &ch.purpose },
            Style::default(),
        ),
        Line::from(""),
        Line::from(vec![
            Span::styled("  [Esc/i]", theme::key_badge()),
            Span::styled(" Close", theme::muted()),
        ]),
    ];

    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn render_upload_modal(f: &mut Frame, modal: &UploadModal, area: Rect) {
    let popup = centered_rect(74, 52, area);
    f.render_widget(Clear, popup);

    let title = format!(" Upload File → {} ", modal.target_label);
    let block = theme::rounded_block_active().title(Span::styled(title, theme::accent()));
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let mut lines: Vec<Line> = vec![
        Line::from(""),
        Line::from(Span::styled(
            " File Path (type, paste, drag-and-drop, or pick below):",
            if modal.active_field == 0 {
                theme::cyan_bold()
            } else {
                theme::muted()
            },
        )),
        render_plain_input_line(&modal.path_input, modal.path_cursor, modal.active_field == 0),
    ];

    // Live file existence & size status
    if !modal.path_input.trim().is_empty() {
        let resolved = resolve_upload_path(&modal.path_input);
        if let Ok(meta) = std::fs::metadata(&resolved) {
            if meta.is_file() {
                let sz = crate::slack::models::format_bytes(meta.len());
                let name = resolved
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("file");
                lines.push(Line::from(Span::styled(
                    format!("   ✓ Ready: {name} ({sz})"),
                    theme::running(),
                )));
            } else {
                lines.push(Line::from(Span::styled(
                    "   ✕ Path is a directory, not a file",
                    theme::danger(),
                )));
            }
        } else {
            lines.push(Line::from(Span::styled(
                format!("   ✕ File not found: {}", resolved.display()),
                theme::danger(),
            )));
        }
    } else {
        lines.push(Line::from(Span::styled(
            "   Tip: supports ~/paths, quoted paths, file:// URIs, or drag-and-drop",
            theme::muted(),
        )));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        " Comment / Caption (optional):",
        if modal.active_field == 1 {
            theme::cyan_bold()
        } else {
            theme::muted()
        },
    )));
    lines.push(render_plain_input_line(
        &modal.comment_input,
        modal.comment_cursor,
        modal.active_field == 1,
    ));

    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled(" [Enter]", theme::key_badge()),
        Span::styled(" Upload   ", theme::muted()),
        Span::styled("[Tab]", theme::key_badge()),
        Span::styled(" Next field   ", theme::muted()),
        Span::styled("[Ctrl+B/F3]", theme::key_badge()),
        Span::styled(" Browse   ", theme::muted()),
        Span::styled("[Ctrl+P/F4]", theme::key_badge()),
        Span::styled(" Clipboard PNG   ", theme::muted()),
        Span::styled("[Esc]", theme::key_badge()),
        Span::styled(" Cancel", theme::muted()),
    ]));

    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn render_plain_input_line<'a>(value: &str, cursor: usize, active: bool) -> Line<'a> {
    let chars: Vec<char> = value.chars().collect();
    let cur = cursor.min(chars.len());
    if !active {
        return Line::from(vec![
            Span::styled("  > ", theme::muted()),
            Span::styled(value.to_string(), theme::muted()),
        ]);
    }
    let before: String = chars[..cur].iter().collect();
    let after: String = chars[cur..].iter().collect();
    Line::from(vec![
        Span::styled("  > ", theme::accent()),
        Span::raw(before),
        Span::styled("▌", theme::accent()),
        Span::raw(after),
    ])
}

fn render_edit_message_modal(f: &mut Frame, modal: &EditMessageModal, area: Rect) {
    let popup = centered_rect(72, 42, area);
    f.render_widget(Clear, popup);

    let block = theme::rounded_block_active()
        .title(Span::styled(" Edit Message ", theme::accent()));
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Fill(1), Constraint::Length(2)])
        .split(inner);

    let (lines, cursor_line) =
        build_multiline_input_lines(&modal.input, modal.cursor, true, theme::accent());
    let visible_h = rows[0].height.max(1) as usize;
    let scroll_y = cursor_line.saturating_sub(visible_h.saturating_sub(1)) as u16;
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll_y, 0)),
        rows[0],
    );

    let hints = Line::from(vec![
        Span::styled(" [Enter]", theme::key_badge()),
        Span::styled(" Save   ", theme::muted()),
        Span::styled("[Shift+Enter]", theme::key_badge()),
        Span::styled(" Newline   ", theme::muted()),
        Span::styled("[Esc]", theme::key_badge()),
        Span::styled(" Cancel", theme::muted()),
    ]);
    f.render_widget(Paragraph::new(vec![Line::from(""), hints]), rows[1]);
}

fn render_confirm_delete_modal(f: &mut Frame, modal: &ConfirmDeleteModal, area: Rect) {
    let popup = centered_rect(58, 26, area);
    f.render_widget(Clear, popup);

    let block = theme::rounded_block_active()
        .title(Span::styled(" Delete Message? ", theme::danger()));
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let text = vec![
        Line::from(""),
        Line::from(Span::styled(
            "Permanently delete your message from Slack?",
            theme::heading(),
        )),
        Line::from(Span::styled(
            format!("\"{}\"", modal.preview),
            theme::muted(),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled(" [y/Enter]", theme::danger()),
            Span::styled(" Delete   ", theme::muted()),
            Span::styled("[n/Esc]", theme::key_badge()),
            Span::styled(" Cancel", theme::muted()),
        ]),
    ];
    f.render_widget(Paragraph::new(text).alignment(Alignment::Center), inner);
}

fn render_search_modal(f: &mut Frame, app: &App, modal: &SearchModal, area: Rect) {
    let popup = centered_rect(76, 68, area);
    f.render_widget(Clear, popup);

    let mode_label = if modal.workspace_mode {
        " Search Workspace (Enter to query Slack) "
    } else {
        " Search Active Channel (Instant) "
    };
    let block = theme::rounded_block_active().title(Span::styled(mode_label, theme::accent()));
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .split(inner);

    let input_line = render_plain_input_line(&modal.query, modal.cursor, true);
    f.render_widget(Paragraph::new(input_line), rows[0]);

    if modal.loading {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled("Searching workspace…", theme::warn())))
                .alignment(Alignment::Center),
            rows[1],
        );
    } else {
        let hits = if modal.workspace_mode {
            modal.remote_hits.clone()
        } else {
            app.search_local_hits(&modal.query)
        };
        if hits.is_empty() {
            let empty_msg = if modal.workspace_mode {
                "Type a query and press [Enter] to search Slack (requires `search:read` scope)."
            } else {
                "No matching messages in loaded channel history."
            };
            f.render_widget(
                Paragraph::new(Line::from(Span::styled(empty_msg, theme::muted())))
                    .alignment(Alignment::Center),
                rows[1],
            );
        } else {
            let max_text = rows[1].width.saturating_sub(26).max(16) as usize;
            let items: Vec<ListItem> = hits
                .iter()
                .map(|h| {
                    ListItem::new(Line::from(vec![
                        Span::styled(
                            format!(" {} ", crate::slack::models::format_slack_ts(&h.ts)),
                            theme::muted(),
                        ),
                        Span::styled(format!("#{} ", truncate_str(&h.channel_name, 14)), theme::cyan()),
                        Span::styled(format!("{} ", truncate_str(&h.author, 12)), theme::accent()),
                        Span::raw(truncate_str(&h.text, max_text)),
                    ]))
                })
                .collect();
            let mut state = ListState::default();
            state.select(Some(modal.selected.min(hits.len().saturating_sub(1))));
            let list = List::new(items).highlight_style(theme::selected_row());
            f.render_stateful_widget(list, rows[1], &mut state);
        }
    }

    let hints = Line::from(vec![
        Span::styled(" [Enter]", theme::key_badge()),
        Span::styled(" Search / Jump   ", theme::muted()),
        Span::styled("[Ctrl+W / F2]", theme::key_badge()),
        Span::styled(" Toggle Channel ↔ Workspace   ", theme::muted()),
        Span::styled("[Esc]", theme::key_badge()),
        Span::styled(" Close", theme::muted()),
    ]);
    f.render_widget(Paragraph::new(hints), rows[2]);
}

fn render_confirm_quit_modal(f: &mut Frame, area: Rect) {
    let popup = centered_rect(48, 22, area);
    f.render_widget(Clear, popup);

    let block =
        theme::rounded_block_active().title(Span::styled(" Quit Slackt? ", theme::danger()));
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let text = vec![
        Line::from(""),
        Line::from(Span::styled("Exit Slackt and disconnect?", theme::heading())),
        Line::from(Span::styled(
            "(Your session & last channel are saved automatically.)",
            theme::muted(),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled(" [y/Enter]", theme::danger()),
            Span::styled(" Quit Slackt   ", theme::muted()),
            Span::styled("[n/Esc]", theme::key_badge()),
            Span::styled(" Cancel", theme::muted()),
        ]),
    ];
    f.render_widget(Paragraph::new(text).alignment(Alignment::Center), inner);
}

fn render_help_modal(f: &mut Frame, scroll: u16, area: Rect) {
    let popup = centered_rect(84, 84, area);
    f.render_widget(Clear, popup);

    let block = theme::rounded_block_active()
        .title(Span::styled(" Slackt — Keyboard & Mouse Shortcuts ", theme::accent()));
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let section = theme::warn();
    let lines = vec![
        Line::from(""),
        Line::from(Span::styled("  Navigation & Panes", section)),
        help_row("Tab / Shift+Tab", "Cycle focus: Sidebar → Messages → Composer → Thread"),
        help_row("Ctrl+K", "Quick Jump to any channel or DM"),
        help_row("Ctrl+F", "Search messages (This Channel or All Workspace)"),
        help_row("n / Ctrl+N", "Jump to next unread channel or DM"),
        help_row("S (in Sidebar)", "Toggle Sidebar sort (Unreads first vs. Default)"),
        help_row("f", "Toggle favorite ★ (pins to top of Channels / Group DMs / DMs)"),
        help_row("N", "Toggle Ubuntu desktop notifications (notify-send)"),
        help_row("Click Pane / Row", "Focus pane or open clicked channel (Mouse Wheel scrolls)"),
        help_row("↑ / ↓  or  j / k", "Move selection in Sidebar or Messages"),
        help_row("PgUp / PgDn / g / G", "Jump multiple items or jump to top / bottom"),
        help_row("/", "Filter channels & DMs in Sidebar"),
        Line::from(""),
        Line::from(Span::styled("  Messaging & Threads", section)),
        help_row("a / m", "Focus message composer"),
        help_row("Enter (in Composer)", "Send message (Shift+Enter, Alt+Enter, or Ctrl+J for newline)"),
        help_row("t / Enter (in Messages)", "Open Thread drawer for selected message"),
        help_row("u / Ctrl+U", "Upload a file or clipboard screenshot to active channel/thread"),
        help_row("y / E / D (in Messages)", "Copy message / Edit own message / Delete own message"),
        help_row("o / Ctrl+O / Right-Click", "Open links, images, or files (works in Messages & Thread)"),
        help_row("Esc (in Thread)", "Close Thread drawer"),
        help_row("e", "Add emoji reaction to selected message"),
        help_row("o", "Open links, images, or files in selected message (Enter=open, d=download)"),
        help_row("r", "Refresh active channel history / channel list"),
        Line::from(""),
        Line::from(Span::styled("  Workspace & General", section)),
        help_row("c", "Open Connect modal (OAuth xoxp or Session xoxc+d)"),
        help_row("i", "Show active Channel Info (topic, purpose, members, ID)"),
        help_row("h / ?", "Open / close this help screen"),
        help_row("q / Ctrl+C", "Save state and quit Slackt"),
    ];

    f.render_widget(Paragraph::new(lines).scroll((scroll, 0)), inner);
}

fn info_row<'a>(label: &'a str, value: &str, val_style: Style) -> Line<'a> {
    Line::from(vec![
        Span::styled(format!("  {label:<12}"), theme::muted()),
        Span::styled(value.to_string(), val_style),
    ])
}

fn help_row<'a>(key: &'a str, desc: &'a str) -> Line<'a> {
    Line::from(vec![
        Span::styled(format!("    {key:<26}"), theme::key_badge()),
        Span::raw(desc),
    ])
}

fn dim_background(f: &mut Frame, area: Rect) {
    let buf = f.buffer_mut();
    for y in area.y..area.y.saturating_add(area.height) {
        for x in area.x..area.x.saturating_add(area.width) {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.set_style(Style::default().fg(theme::MUTED).add_modifier(Modifier::DIM));
            }
        }
    }
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let vert = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vert[1])[1]
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else if max_chars <= 1 {
        "…".to_string()
    } else {
        let mut out: String = s.chars().take(max_chars - 1).collect();
        out.push('…');
        out
    }
}

fn format_traffic_kb(bytes: u64) -> String {
    let kb = bytes as f64 / 1024.0;
    if kb >= 1024.0 {
        format!("{:.1}MB", kb / 1024.0)
    } else {
        format!("{kb:.1}KB")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wrapped_url_keeps_underline_across_lines_and_parses_bold() {
        let raw = "*PROJ-123 (https://jira.example.com/browse/PROJ-123?origin=eyJpIjoiYWJjZGVmZ2hpamtsbW5vcHFyc3R1dnd4eXoxMjM0NTY3ODkwIn0)*";
        let lines = render_styled_message_lines(raw, 48);
        assert!(lines.len() >= 3);
        // Every wrapped chunk of the URL should stay cyan + underlined
        let underlined_text: String = lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .filter(|s| s.style.add_modifier.contains(Modifier::UNDERLINED))
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(
            underlined_text,
            "https://jira.example.com/browse/PROJ-123?origin=eyJpIjoiYWJjZGVmZ2hpamtsbW5vcHFyc3R1dnd4eXoxMjM0NTY3ODkwIn0"
        );
        // Outer `*` bold markers should be stripped
        let all_text: String = lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .map(|s| s.content.as_ref())
            .collect();
        assert!(!all_text.contains('*'));
    }
}
