use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Cell, Clear, List, ListItem, ListState, Paragraph, Row, Table, TableState, Wrap,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::{Focus, PlaybackState, SortKey};
use crate::app_view::AppView;

const THREE_PANEL_WIDTH: u16 = 110;
const CAVA_HEIGHT: u16 = 5;
// Header + one useful track row + Cava + playback footer.
const MIN_CAVA_TERMINAL_HEIGHT: u16 = 17;

pub(crate) fn cava_layout_visible(configured: bool, terminal_height: u16) -> bool {
    configured && terminal_height >= MIN_CAVA_TERMINAL_HEIGHT
}
#[cfg(test)]
const SECONDARY: Color = Color::Indexed(245);
#[cfg(test)]
const DIM: Color = Color::Indexed(243);

pub fn draw(frame: &mut Frame<'_>, app: &AppView<'_>) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(3),
            Constraint::Length(5),
        ])
        .split(frame.area());

    draw_header(frame, app, rows[0]);

    draw_content(frame, app, rows[1]);
    draw_footer(frame, app, rows[2]);
    if app.palette_open {
        draw_palette(frame, app);
    } else if app.show_help {
        draw_help(frame, app);
    } else if app.show_warnings {
        draw_warnings(frame, app);
    } else if let Some(candidate) = app.sort_picker {
        draw_sort_picker(frame, candidate);
    }
}

fn draw_content(frame: &mut Frame<'_>, app: &AppView<'_>, area: Rect) {
    let show_cava = cava_layout_visible(app.show_cava, frame.area().height);
    if frame.area().width < THREE_PANEL_WIDTH {
        let sections = content_rows(area, show_cava);
        match app.focus {
            Focus::Folders if app.show_folders => draw_folders(frame, app, sections[0]),
            Focus::Queue if app.show_queue => draw_queue(frame, app, sections[0]),
            _ => draw_tracks(frame, app, sections[0]),
        }
        if show_cava {
            draw_cava(frame, app, sections[1]);
        }
        return;
    }

    let (folders, right) = if app.show_folders {
        let columns = Layout::horizontal([Constraint::Length(24), Constraint::Min(36)]).split(area);
        (Some(columns[0]), columns[1])
    } else {
        (None, area)
    };
    if let Some(folders) = folders {
        draw_folders(frame, app, folders);
    }
    let sections = content_rows(right, show_cava);
    if app.show_queue {
        let columns =
            Layout::horizontal([Constraint::Min(36), Constraint::Length(34)]).split(sections[0]);
        draw_tracks(frame, app, columns[0]);
        draw_queue(frame, app, columns[1]);
    } else {
        draw_tracks(frame, app, sections[0]);
    }
    if show_cava {
        draw_cava(frame, app, sections[1]);
    }
}

fn content_rows(area: Rect, show_cava: bool) -> std::rc::Rc<[Rect]> {
    let cava = if show_cava { CAVA_HEIGHT } else { 0 };
    Layout::vertical([Constraint::Min(3), Constraint::Length(cava)]).split(area)
}

fn draw_cava(frame: &mut Frame<'_>, app: &AppView<'_>, area: Rect) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Cava ")
        .border_style(Style::default().fg(app.theme.dim));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if let Some(error) = app.visualizer_error {
        let color = if app.visualizer_message_is_warning {
            app.theme.warning
        } else {
            app.theme.dim
        };
        frame.render_widget(
            Paragraph::new(truncate_with_ellipsis(error, usize::from(inner.width)))
                .style(Style::default().fg(color))
                .alignment(Alignment::Center),
            inner,
        );
        return;
    }
    if inner.is_empty() || app.visualizer_bars.is_empty() {
        return;
    }
    let bar_count = app
        .visualizer_bars
        .len()
        .min(usize::from(inner.width.saturating_add(1) / 2));
    if bar_count == 0 {
        return;
    }
    let levels = resample_bars(app.visualizer_bars, bar_count);
    let max_units = u32::from(inner.height) * 8;
    let lines = (0..inner.height).map(|row| {
        let below = u32::from(inner.height - row - 1) * 8;
        let text = levels
            .iter()
            .map(|level| {
                let units = (u32::from(*level) * max_units / 1000).saturating_sub(below);
                level_glyph(units.min(8) as u8)
            })
            .collect::<Vec<_>>()
            .join(" ");
        Line::from(Span::styled(text, Style::default().fg(app.theme.playing)))
    });
    frame.render_widget(
        Paragraph::new(lines.collect::<Vec<_>>()).alignment(Alignment::Center),
        inner,
    );
}

fn resample_bars(source: &[u16], count: usize) -> Vec<u16> {
    (0..count)
        .map(|index| {
            let start = index * source.len() / count;
            let end = ((index + 1) * source.len() / count).max(start + 1);
            source[start..end].iter().copied().max().unwrap_or(0)
        })
        .collect()
}

fn level_glyph(level: u8) -> &'static str {
    match level {
        0 => " ",
        1 => "▁",
        2 => "▂",
        3 => "▃",
        4 => "▄",
        5 => "▅",
        6 => "▆",
        7 => "▇",
        _ => "█",
    }
}

pub(crate) fn input_tail(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let mut used = 0;
    let mut chars = Vec::new();
    for c in text.chars().rev() {
        let n = c.width().unwrap_or(0);
        if used + n > width - 1 {
            break;
        }
        used += n;
        chars.push(c);
    }
    chars.reverse();
    format!("{}▏", chars.into_iter().collect::<String>())
}
fn draw_palette(frame: &mut Frame<'_>, app: &AppView<'_>) {
    let suggestions = crate::palette::completions(app.palette_query, app.playlist_ids);
    let area = centered_rect(frame.area(), 72, 12);
    frame.render_widget(Clear, area);
    let block = Block::default().borders(Borders::ALL).title(" Command ");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(2),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .split(inner);
    frame.render_widget(
        Paragraph::new(input_tail(app.palette_query, rows[0].width as usize)),
        rows[0],
    );
    frame.render_widget(
        Paragraph::new(truncate_with_ellipsis(
            app.palette_error.unwrap_or(""),
            rows[1].width as usize,
        ))
        .style(Style::default().fg(app.theme.error)),
        rows[1],
    );
    let start = app
        .palette_selected
        .saturating_sub(rows[2].height.saturating_sub(1) as usize);
    let lines = suggestions
        .into_iter()
        .enumerate()
        .skip(start)
        .take(rows[2].height as usize)
        .map(|(i, s)| {
            Line::from(truncate_with_ellipsis(
                &format!("{} {s}", if i == app.palette_selected { ">" } else { " " }),
                rows[2].width as usize,
            ))
        })
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(lines), rows[2]);
    frame.render_widget(
        Paragraph::new("↑/↓ Select · Tab Insert · Esc Cancel"),
        rows[3],
    );
}

fn draw_queue(frame: &mut Frame<'_>, app: &AppView<'_>, area: ratatui::layout::Rect) {
    let active = app.focus == Focus::Queue;
    let shuffle = if app.shuffle_enabled() {
        " · shuffle"
    } else {
        ""
    };
    let dirty = if app.playlist_dirty {
        " · unsaved"
    } else {
        ""
    };
    let title = format!(
        " Queue · repeat {}{shuffle}{dirty} · {} ",
        app.repeat_mode().label(),
        app.queue_name.unwrap_or("Unbound")
    );
    if app.queue_items().is_empty() {
        frame.render_widget(
            Paragraph::new(format!("{}\nQueue is empty", app.empty_queue_hint))
                .style(Style::default().fg(app.theme.dim))
                .block(panel(title.as_str(), active, app.theme)),
            area,
        );
        return;
    }
    let content_width = usize::from(area.width.saturating_sub(12));
    let current = app.queue_current_id();
    let start = app
        .queue_selected()
        .saturating_sub(usize::from(area.height.saturating_sub(3)));
    let rows = app
        .queue_items()
        .iter()
        .enumerate()
        .skip(start)
        .take(usize::from(area.height))
        .map(|(index, item)| {
            let playing = current == Some(item.id);
            let marker = if playing {
                match app.playback_state {
                    PlaybackState::Paused => "Ⅱ",
                    _ => "▶",
                }
            } else {
                ""
            };
            let label = item.track.artist.as_deref().map_or_else(
                || item.track.title.clone(),
                |artist| format!("{artist} — {}", item.track.title),
            );
            Row::new([
                Cell::from(format!(
                    "{}{marker}",
                    if index == app.queue_selected() {
                        ">"
                    } else {
                        " "
                    }
                ))
                .style(if playing {
                    Style::default().fg(app.theme.playing)
                } else {
                    Style::default()
                }),
                Cell::from((index + 1).to_string()).style(Style::default().fg(app.theme.dim)),
                Cell::from(truncate_with_ellipsis(&label, content_width)),
                Cell::from(format_track_duration(item.track.duration)),
            ])
        });
    let mut state =
        TableState::default().with_selected(Some(app.queue_selected().saturating_sub(start)));
    frame.render_stateful_widget(
        Table::new(
            rows,
            [
                Constraint::Length(2),
                Constraint::Length(3),
                Constraint::Min(8),
                Constraint::Length(5),
            ],
        )
        .block(panel(title.as_str(), active, app.theme))
        .column_spacing(1)
        .row_highlight_style(selection_style(active, app.theme)),
        area,
        &mut state,
    );
}

fn draw_header(frame: &mut Frame<'_>, app: &AppView<'_>, area: ratatui::layout::Rect) {
    let mut block = Block::default()
        .borders(Borders::ALL)
        .title(" ormancy-deck ")
        .title_top(Line::from(format!(" {} ", app.help_keys)).right_aligned())
        .title_bottom(Line::from(truncate_with_ellipsis(
            &app.hint,
            area.width.saturating_sub(2) as usize,
        )));
    if app.temporary_session {
        block = block
            .title_bottom(Line::from(" Temporary session — changes not saved ").left_aligned());
    }
    let location = if app.location_hint.is_empty() {
        abbreviate_home(app.root)
    } else {
        app.location_hint.clone()
    };
    frame.render_widget(
        Paragraph::new(truncate_with_ellipsis(
            &location,
            area.width.saturating_sub(2) as usize,
        ))
        .block(block),
        area,
    );
}

fn draw_folders(frame: &mut Frame<'_>, app: &AppView<'_>, area: ratatui::layout::Rect) {
    let show_counts = area.width >= 24;
    let content_width = usize::from(area.width.saturating_sub(6));
    let start = app
        .directory_selected()
        .saturating_sub(usize::from(area.height.saturating_sub(3)));
    let items = app
        .directories()
        .iter()
        .enumerate()
        .skip(start)
        .take(usize::from(area.height))
        .map(|(index, directory)| {
            let marker = if index == app.active_directory_index() {
                "* "
            } else {
                "  "
            };
            let name = if show_counts {
                let count = directory.track_count().to_string();
                let name_width = content_width.saturating_sub(count.len() + 1);
                format!(
                    "{} {}",
                    pad_display_width(directory.name(), name_width),
                    count
                )
            } else {
                truncate_with_ellipsis(directory.name(), content_width)
            };
            ListItem::new(Line::from(vec![
                Span::styled(marker, Style::default().fg(app.theme.playing)),
                Span::raw(name),
            ]))
        });
    let mut state =
        ListState::default().with_selected(Some(app.directory_selected().saturating_sub(start)));
    let active = app.focus == Focus::Folders;
    frame.render_stateful_widget(
        List::new(items)
            .block(panel(" Folders ", active, app.theme))
            .highlight_symbol(if active { "> " } else { "  " })
            .highlight_style(selection_style(active, app.theme)),
        area,
        &mut state,
    );
}

fn draw_tracks(frame: &mut Frame<'_>, app: &AppView<'_>, area: ratatui::layout::Rect) {
    let active = app.focus == Focus::Tracks;
    if app.visible_track_count() == 0 {
        let message = if !app.search_query().is_empty() && app.active_total_count() > 0 {
            format!("No tracks match “{}”", app.search_query())
        } else if app.scan_progress.is_some() {
            "Scanning catalog…".to_owned()
        } else {
            "No supported audio files found".to_owned()
        };
        frame.render_widget(
            Paragraph::new(message)
                .style(Style::default().fg(app.theme.dim))
                .block(tracks_panel(app, active)),
            area,
        );
        return;
    }

    let position_width = position_gutter_width(app.visible_track_count());
    let column_widths = track_column_widths(area.width, position_width);
    let medium = column_widths.artist.is_some();
    let wide = column_widths.album.is_some();
    let start = app
        .selected_track_index()
        .saturating_sub(usize::from(area.height.saturating_sub(5)));
    let rows = app
        .visible_tracks()
        .enumerate()
        .skip(start)
        .take(usize::from(area.height))
        .map(|(index, track)| {
            let playing = app.playing_path == Some(track.absolute_path.as_path());
            let selected = index == app.selected_track_index();
            let sound = if playing {
                match app.playback_state {
                    PlaybackState::Paused => "Ⅱ",
                    _ => "▶",
                }
            } else {
                " "
            };
            let marker = format!("{}{sound}", if selected { ">" } else { " " });
            let marker_style = if playing {
                Style::default().fg(app.theme.playing)
            } else {
                Style::default()
            };

            let mut cells = vec![
                Cell::from(marker).style(marker_style),
                Cell::from(format!(
                    "{:>width$}",
                    index + 1,
                    width = usize::from(position_width)
                ))
                .style(Style::default().fg(app.theme.dim)),
            ];
            if medium {
                cells.push(metadata_cell(
                    track.artist.as_deref(),
                    column_widths.artist.unwrap_or(0),
                    app.theme.dim,
                ));
            }
            cells.push(Cell::from(truncate_with_ellipsis(
                &track.title,
                usize::from(column_widths.title),
            )));
            if wide {
                cells.push(metadata_cell(
                    track.album.as_deref(),
                    column_widths.album.unwrap_or(0),
                    app.theme.dim,
                ));
            }
            if column_widths.length.is_some() {
                cells.push(Cell::from(format_track_duration(track.duration)));
            }
            Row::new(cells)
        })
        .collect::<Vec<_>>();

    let mut headers = vec![Cell::from(""), Cell::from("")];
    let mut widths = vec![
        Constraint::Length(column_widths.marker),
        Constraint::Length(column_widths.position),
    ];
    if medium {
        headers.push(Cell::from(column_header("Artist", SortKey::Artist, app)));
        widths.push(Constraint::Length(column_widths.artist.unwrap_or(0)));
    }
    headers.push(Cell::from(column_header("Title", SortKey::Title, app)));
    widths.push(Constraint::Length(column_widths.title));
    if wide {
        headers.push(Cell::from(column_header("Album", SortKey::Album, app)));
        widths.push(Constraint::Length(column_widths.album.unwrap_or(0)));
    }
    if let Some(length) = column_widths.length {
        headers.push(Cell::from(column_header("Length", SortKey::Length, app)));
        widths.push(Constraint::Length(length));
    }

    let header = Row::new(headers)
        .style(
            Style::default()
                .fg(app.theme.secondary)
                .add_modifier(Modifier::BOLD),
        )
        .bottom_margin(1);
    let mut state =
        TableState::default().with_selected(Some(app.selected_track_index().saturating_sub(start)));
    frame.render_stateful_widget(
        Table::new(rows, widths)
            .header(header)
            .block(tracks_panel(app, active))
            .column_spacing(1)
            .row_highlight_style(selection_style(active, app.theme)),
        area,
        &mut state,
    );
}

fn draw_footer(frame: &mut Frame<'_>, app: &AppView<'_>, area: ratatui::layout::Rect) {
    let state_title = if app.single_playback {
        " Single track "
    } else {
        match app.playback_state {
            PlaybackState::Stopped => " Playback ",
            PlaybackState::Playing => " Playing ",
            PlaybackState::Paused => " Paused ",
        }
    };
    let modes = format!(
        "{}:{} {}:{}",
        if area.width < 60 { "Rep" } else { "Repeat" },
        app.repeat_mode().label(),
        if area.width < 60 { "Shuf" } else { "Shuffle" },
        if app.shuffle_enabled() { "on" } else { "off" }
    );
    let title = app.queue_position().map_or_else(
        || format!("{}· {modes} ", state_title),
        |(position, total)| {
            format!(
                " {} · Queue {position}/{total} · {modes} ",
                state_title.trim()
            )
        },
    );
    let block = Block::default().borders(Borders::ALL).title(title);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(inner);

    let percent = playback_percent(app.position, app.duration);
    let timing = format!(
        "{} / {}",
        format_time(app.position),
        format_time(app.duration)
    );
    let percent_text = format!("{percent}%");
    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Min(0),
            Constraint::Length(display_width_u16(&timing).saturating_add(2)),
            Constraint::Length(display_width_u16(&percent_text).saturating_add(2)),
        ])
        .split(rows[0]);
    let state = match app.playback_state {
        PlaybackState::Stopped => "■",
        PlaybackState::Playing => "▶",
        PlaybackState::Paused => "Ⅱ",
    };
    let now_playing = app.playing_track().map_or_else(
        || "—".to_owned(),
        |track| match track.artist.as_deref() {
            Some(artist) => format!("{artist} — {}", track.title),
            None => track.title.clone(),
        },
    );
    let left_text = format!(" {state} {now_playing}");
    frame.render_widget(
        Paragraph::new(truncate_with_ellipsis(
            app.status.unwrap_or(""),
            rows[2].width as usize,
        ))
        .style(Style::default().fg(app.theme.warning)),
        rows[2],
    );
    let left_text = truncate_with_ellipsis(&left_text, usize::from(columns[0].width));
    if app.status.is_some() {
        frame.render_widget(
            Paragraph::new(left_text).style(Style::default().fg(app.theme.warning)),
            columns[0],
        );
    } else {
        frame.render_widget(Paragraph::new(left_text), columns[0]);
    }

    frame.render_widget(
        Paragraph::new(timing).alignment(Alignment::Right),
        columns[1],
    );
    frame.render_widget(
        Paragraph::new(format!("{percent_text} ")).alignment(Alignment::Right),
        columns[2],
    );

    let filled = usize::from(rows[1].width) * usize::from(percent) / 100;
    let empty = usize::from(rows[1].width).saturating_sub(filled);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("█".repeat(filled), Style::default().fg(app.theme.playing)),
            Span::styled("░".repeat(empty), Style::default().fg(app.theme.dim)),
        ])),
        rows[1],
    );
}

fn panel<'a>(title: impl Into<Line<'a>>, active: bool, theme: &crate::theme::Theme) -> Block<'a> {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(title)
        .border_style(Style::default().fg(if active { theme.primary } else { theme.dim }));
    if active {
        block.title_top(Line::from(" Active ").right_aligned())
    } else {
        block
    }
}

fn directory_title(app: &AppView<'_>) -> String {
    let name = app
        .active_directory()
        .map_or("—", |directory| directory.name());
    let base = if app.search_query().is_empty() {
        format!(" Tracks · {name} · {} tracks ", app.active_total_count())
    } else {
        format!(
            " Tracks · {name} · {}/{} tracks ",
            app.visible_track_count(),
            app.active_total_count()
        )
    };
    if let Some(found) = app.scan_progress {
        format!("{} · Scanning · {found} found ", base.trim_end())
    } else {
        base
    }
}

fn tracks_panel<'a>(app: &AppView<'_>, active: bool) -> Block<'a> {
    let mut block = panel(directory_title(app), active, app.theme);
    if app.search_editing() || !app.search_query().is_empty() {
        let cursor = if app.search_editing() { "█" } else { "" };
        block = block.title_bottom(
            Line::from(format!(
                " / {}{cursor} · {} ",
                app.search_query(),
                app.clear_hint
            ))
            .left_aligned(),
        );
    }
    let sort = app.sort_key().label();
    block = block.title_bottom(
        Line::from(format!(" {sort} {} ", app.sort_direction().arrow())).right_aligned(),
    );
    block
}

pub(crate) fn help_text() -> String {
    [
        "j/k, ↑/↓   move cursor",
        "Tab/Shift-Tab switch Folders, Tracks, and Queue",
        "Enter       open folder / play track or queue entry",
        "a           append track / folder to queue",
        "d, J/K      delete / move queue item",
        "z/c         shuffle / cycle repeat",
        "Space       pause or resume",
        "h/l         seek −5 / +5 seconds",
        "p/n         previous or next queue track",
        "-/+         volume down / up",
        "/           filter; artist:, album:, path: supported",
        "s/S         sort selector / reverse order",
        "r/R         refresh active folder / all music",
        ":panel …    show or hide Folders, Cava, or Queue",
        ":playlists  create, save, rename and repair playlists",
        "w           warnings",
        "?           close help",
        "q           quit",
        "",
        "* active folder   > cursor   ▶ playing   Ⅱ paused",
    ]
    .join("\n")
}

pub(crate) fn overlay_max(size: Rect, width: u16, text: &str) -> u16 {
    let area = centered_rect(size, width, 24);
    let lines = Paragraph::new(text)
        .wrap(Wrap { trim: false })
        .line_count(area.width.saturating_sub(2));
    u16::try_from(lines.saturating_sub(usize::from(area.height.saturating_sub(2))))
        .unwrap_or(u16::MAX)
}

fn draw_help(frame: &mut Frame<'_>, app: &AppView<'_>) {
    let area = centered_rect(frame.area(), 72, 24);
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(if app.help_text.is_empty() {
            help_text()
        } else {
            app.help_text.to_owned()
        })
        .scroll((app.help_scroll, 0))
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Help · j/k scroll · Esc close "),
        )
        .wrap(Wrap { trim: false }),
        area,
    );
}

fn draw_warnings(frame: &mut Frame<'_>, app: &AppView<'_>) {
    let area = centered_rect(frame.area(), 80, 24);
    frame.render_widget(Clear, area);
    let text = if app.warnings.is_empty() {
        "No warnings".to_owned()
    } else {
        app.warnings.join("\n")
    };
    frame.render_widget(
        Paragraph::new(text)
            .block(Block::default().borders(Borders::ALL).title(format!(
                " Warnings · {} · w/Esc to close ",
                app.warnings.len()
            )))
            .scroll((app.warning_scroll, 0))
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn draw_sort_picker(frame: &mut Frame<'_>, candidate: SortKey) {
    let area = centered_rect(frame.area(), 30, 9);
    frame.render_widget(Clear, area);
    let keys = [
        SortKey::Path,
        SortKey::Artist,
        SortKey::Title,
        SortKey::Album,
        SortKey::Length,
    ];
    let items = keys.into_iter().map(|key| {
        let marker = if key == candidate { "> " } else { "  " };
        ListItem::new(format!("{marker}{}", key.label()))
    });
    frame.render_widget(
        List::new(items).block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Sort by · Enter/Esc "),
        ),
        area,
    );
}

fn centered_rect(
    area: ratatui::layout::Rect,
    max_width: u16,
    max_height: u16,
) -> ratatui::layout::Rect {
    let width = area.width.saturating_sub(4).min(max_width);
    let height = area.height.saturating_sub(2).min(max_height);
    ratatui::layout::Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    )
}

fn column_header(label: &str, key: SortKey, app: &AppView<'_>) -> String {
    if app.sort_key() == key {
        format!("{label} {}", app.sort_direction().arrow())
    } else {
        label.to_owned()
    }
}

struct TrackColumnWidths {
    marker: u16,
    position: u16,
    artist: Option<u16>,
    title: u16,
    album: Option<u16>,
    length: Option<u16>,
}

fn track_column_widths(area_width: u16, position: u16) -> TrackColumnWidths {
    const MARKER: u16 = 2;
    const LENGTH: u16 = 7;
    let content = area_width.saturating_sub(2);
    let show_length = content >= 18;
    let medium = content >= 60;
    let wide = content >= 90;

    let column_count = 3 + u16::from(show_length) + u16::from(medium) + u16::from(wide);
    let spacing = column_count.saturating_sub(1);
    let flexible = area_width
        .saturating_sub(2)
        .saturating_sub(spacing)
        .saturating_sub(MARKER)
        .saturating_sub(position)
        .saturating_sub(if show_length { LENGTH } else { 0 });

    let (artist, title, album) = if wide {
        let artist = flexible / 4;
        let album = flexible / 4;
        (Some(artist), flexible - artist - album, Some(album))
    } else if medium {
        let artist = u16::try_from(u32::from(flexible) * 30 / 100).unwrap_or(flexible);
        (Some(artist), flexible - artist, None)
    } else {
        (None, flexible, None)
    };

    TrackColumnWidths {
        marker: MARKER,
        position,
        artist,
        title,
        album,
        length: show_length.then_some(LENGTH),
    }
}

fn metadata_cell(value: Option<&str>, width: u16, dim: Color) -> Cell<'static> {
    match value {
        Some(value) => Cell::from(truncate_with_ellipsis(value, usize::from(width))),
        None => Cell::from("—").style(Style::default().fg(dim)),
    }
}

fn selection_style(active: bool, theme: &crate::theme::Theme) -> Style {
    if active {
        let style = Style::default()
            .fg(theme.selection_fg)
            .add_modifier(Modifier::BOLD);
        if theme.mono {
            style.add_modifier(Modifier::REVERSED)
        } else {
            style.bg(theme.selection_bg)
        }
    } else {
        Style::default().fg(theme.dim)
    }
}

fn pad_display_width(text: &str, width: usize) -> String {
    let mut text = truncate_with_ellipsis(text, width);
    text.push_str(&" ".repeat(width.saturating_sub(UnicodeWidthStr::width(text.as_str()))));
    text
}

pub(crate) fn truncate_with_ellipsis(text: &str, max_width: usize) -> String {
    if UnicodeWidthStr::width(text) <= max_width {
        return text.to_owned();
    }
    if max_width == 0 {
        return String::new();
    }
    if max_width == 1 {
        return "…".to_owned();
    }

    let target_width = max_width - 1;
    let mut result = String::new();
    let mut width = 0;
    for character in text.chars() {
        let character_width = UnicodeWidthChar::width(character).unwrap_or(0);
        if width + character_width > target_width {
            break;
        }
        result.push(character);
        width += character_width;
    }
    result.push('…');
    result
}

fn display_width_u16(text: &str) -> u16 {
    u16::try_from(UnicodeWidthStr::width(text)).unwrap_or(u16::MAX)
}

fn position_gutter_width(visible_count: usize) -> u16 {
    u16::try_from(visible_count.max(1).to_string().len()).unwrap_or(u16::MAX)
}

fn format_track_duration(duration: Option<std::time::Duration>) -> String {
    duration.map_or_else(
        || "--:--".to_owned(),
        |duration| format_seconds(duration.as_secs()),
    )
}

fn abbreviate_home(path: &str) -> String {
    let Ok(home) = std::env::var("HOME") else {
        return path.to_owned();
    };
    if path == home {
        "~".to_owned()
    } else if let Some(suffix) = path
        .strip_prefix(&home)
        .and_then(|rest| rest.strip_prefix('/'))
    {
        format!("~/{suffix}")
    } else {
        path.to_owned()
    }
}

fn format_time(value: Option<f64>) -> String {
    let Some(value) = value.filter(|value| value.is_finite() && *value >= 0.0) else {
        return "--:--".to_owned();
    };
    let total = value.round() as u64;
    format_seconds(total)
}

fn format_seconds(total: u64) -> String {
    format!("{}:{:02}", total / 60, total % 60)
}

fn playback_percent(position: Option<f64>, duration: Option<f64>) -> u8 {
    match (position, duration) {
        (Some(position), Some(duration))
            if position.is_finite() && duration.is_finite() && duration > 0.0 =>
        {
            ((position / duration * 100.0).round().clamp(0.0, 100.0)) as u8
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::{Color, Modifier};

    use super::{
        DIM, SECONDARY, abbreviate_home, cava_layout_visible, format_time, playback_percent,
        position_gutter_width, truncate_with_ellipsis,
    };
    use crate::app::{App, Focus, PlaybackState};
    use crate::library::Track;
    use crate::playback::{PlaybackBackend, PlaybackEvent};

    struct NoopPlayback;

    impl PlaybackBackend for NoopPlayback {
        fn load(&mut self, _path: &Path) -> Result<(), String> {
            Ok(())
        }
        fn toggle_pause(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn set_paused(&mut self, _paused: bool) -> Result<(), String> {
            Ok(())
        }
        fn seek_relative(&mut self, _seconds: f64) -> Result<(), String> {
            Ok(())
        }
        fn seek_absolute(&mut self, _seconds: f64) -> Result<(), String> {
            Ok(())
        }
        fn change_volume(&mut self, _delta: f64) -> Result<(), String> {
            Ok(())
        }
        fn set_volume(&mut self, _volume: f64) -> Result<(), String> {
            Ok(())
        }
        fn stop(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn poll_events(&mut self) -> Vec<PlaybackEvent> {
            Vec::new()
        }
        fn shutdown(&mut self) {}
    }

    #[test]
    fn formats_playback_time() {
        assert_eq!(format_time(None), "--:--");
        assert_eq!(format_time(Some(65.0)), "1:05");
        assert_eq!(format_time(Some(f64::NAN)), "--:--");
    }

    #[test]
    fn renders_cava_bars_and_unavailable_message() {
        let mut app = App::new("/music".into(), vec![], vec![], NoopPlayback);
        let mut bars = vec![0; 128];
        bars[0] = 1000;
        app.set_visualizer(bars, None, false);
        let rendered = render_app_at_height(&app, 130, 24);
        assert!(rendered.contains("Cava"));
        assert!(rendered.contains('█'));

        app.set_visualizer(vec![], Some("cannot start `cava`".into()), true);
        let rendered = render_app_at_height(&app, 130, 24);
        assert!(rendered.contains("cannot start `cava`"));
    }

    #[test]
    fn hidden_panels_release_layout_space() {
        let mut app = App::new("/music".into(), vec![], vec![], NoopPlayback);
        app.apply_panel_visibility(false, false, false);
        let rendered = render_app_at_height(&app, 130, 24);
        assert!(rendered.contains("Tracks"));
        assert!(!rendered.contains("Folders"));
        assert!(!rendered.contains("Cava"));
        assert!(!rendered.contains("Queue · repeat"));
    }

    #[test]
    fn cava_layout_visibility_includes_terminal_height() {
        assert!(!cava_layout_visible(false, 24));
        assert!(!cava_layout_visible(true, 16));
        assert!(cava_layout_visible(true, 17));
    }

    #[test]
    fn calculates_bounded_playback_percentage() {
        assert_eq!(playback_percent(Some(42.0), Some(100.0)), 42);
        assert_eq!(playback_percent(Some(101.0), Some(100.0)), 100);
        assert_eq!(playback_percent(None, Some(100.0)), 0);
    }

    #[test]
    fn does_not_abbreviate_similar_home_prefixes() {
        let home = std::env::var("HOME").unwrap();
        assert_eq!(
            abbreviate_home(&format!("{home}2/Music")),
            format!("{home}2/Music")
        );
    }

    #[test]
    fn track_rows_do_not_render_relative_paths() {
        let tracks = vec![Track {
            absolute_path: "/music/Hidden/song.mp3".into(),
            relative_path: "Hidden/song.mp3".into(),
            artist: Some("Artist".into()),
            title: "song".into(),
            album: Some("Album".into()),
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: Some(std::time::Duration::from_secs(65)),
        }];
        let app = App::new("/music".into(), tracks, vec![], NoopPlayback);
        let backend = TestBackend::new(180, 16);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| super::draw(frame, &app.view()))
            .unwrap();

        let buffer = terminal.backend().buffer();
        let rendered: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        assert!(rendered.contains("song"));
        assert!(rendered.contains("Artist"));
        assert!(rendered.contains("Album"));
        assert!(rendered.contains("1:05"));
        assert!(!rendered.contains("Hidden/song.mp3"));
        assert!(
            buffer
                .content()
                .iter()
                .any(|cell| cell.bg == Color::Indexed(236))
        );
        assert!(
            buffer
                .content()
                .iter()
                .all(|cell| !cell.modifier.contains(Modifier::REVERSED))
        );
    }

    #[test]
    fn hides_metadata_columns_as_the_terminal_narrows() {
        let wide = render_headers(180);
        assert!(wide.contains("Artist"));
        assert!(wide.contains("Album"));

        let medium = render_headers(80);
        assert!(medium.contains("Artist"));
        assert!(!medium.contains("Album"));

        let narrow = render_headers(60);
        assert!(!narrow.contains("Artist"));
        assert!(!narrow.contains("Album"));
        assert!(narrow.contains("Title"));
        assert!(narrow.contains("Length"));

        let tiny = render_headers(16);
        assert!(tiny.contains("Title"));
        assert!(!tiny.contains("Length"));
    }

    #[test]
    fn ellipsizes_metadata_cells_at_each_column_breakpoint() {
        let narrow = render_metadata(
            60,
            Some("artist"),
            "TITLE_abcdefghijklmnopqrstuvwxyz_abcdefghijklmnopqrstuvwxyz",
            Some("album"),
        );
        assert!(narrow.contains("TITLE_"));
        assert!(narrow.contains('…'));

        let medium = render_metadata(
            80,
            Some("ARTIST_abcdefghijklmnopqrstuvwxyz"),
            "title",
            Some("album"),
        );
        assert!(medium.contains("ARTIST_"));
        assert!(medium.contains('…'));

        let wide = render_metadata(
            180,
            Some("artist"),
            "title",
            Some("ALBUM_abcdefghijklmnopqrstuvwxyz_abcdefghijklmnopqrstuvwxyz"),
        );
        assert!(wide.contains("ALBUM_"));
        assert!(wide.contains('…'));
    }

    #[test]
    fn renders_progress_on_its_own_footer_row() {
        let tracks = vec![Track {
            absolute_path: "/music/song.mp3".into(),
            relative_path: "song.mp3".into(),
            artist: Some("Artist".into()),
            title: "Title".into(),
            album: None,
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: Some(std::time::Duration::from_secs(100)),
        }];
        let mut app = App::new("/music".into(), tracks, vec![], NoopPlayback);
        app.playing_path = Some("/music/song.mp3".into());
        app.state = PlaybackState::Playing;
        app.position = Some(32.0);
        app.duration = Some(100.0);
        let backend = TestBackend::new(100, 16);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| super::draw(frame, &app.view()))
            .unwrap();
        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();

        assert!(rendered.contains("Artist — Title"));
        assert!(rendered.contains("32%"));
        assert!(rendered.contains('█'));
        assert!(rendered.contains('░'));
    }

    #[test]
    fn reserves_footer_stats_and_ellipsizes_long_unicode_titles() {
        let tracks = vec![Track {
            absolute_path: "/music/song.mp3".into(),
            relative_path: "song.mp3".into(),
            artist: Some("Дуже довгий виконавець".into()),
            title: "Дуже довга назва композиції, яка не має торкатися часу".into(),
            album: None,
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: None,
        }];
        let mut app = App::new("/music".into(), tracks, vec![], NoopPlayback);
        app.playing_path = Some("/music/song.mp3".into());
        app.state = PlaybackState::Playing;
        app.position = Some(102.0);
        app.duration = Some(293.0);
        let backend = TestBackend::new(71, 16);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| super::draw(frame, &app.view()))
            .unwrap();
        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();

        assert!(rendered.contains('…'));
        assert!(rendered.contains("1:42 / 4:53"));
        assert!(rendered.contains("35%"));
    }

    #[test]
    fn uses_distinct_readable_secondary_and_dim_colors() {
        let tracks = vec![
            Track {
                absolute_path: "/music/a.mp3".into(),
                relative_path: "a.mp3".into(),
                artist: None,
                title: "a".into(),
                album: None,
                album_artist: None,
                compilation: false,
                disc_number: None,
                track_number: None,
                duration: None,
            },
            Track {
                absolute_path: "/music/b.mp3".into(),
                relative_path: "b.mp3".into(),
                artist: None,
                title: "b".into(),
                album: None,
                album_artist: None,
                compilation: false,
                disc_number: None,
                track_number: None,
                duration: None,
            },
        ];
        let mut app = App::new("/music".into(), tracks, vec![], NoopPlayback);
        app.append_focused_to_queue();
        app.play_selected();
        let backend = TestBackend::new(130, 16);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| super::draw(frame, &app.view()))
            .unwrap();
        let cells = terminal.backend().buffer().content();

        assert!(cells.iter().any(|cell| cell.fg == SECONDARY));
        assert!(
            cells
                .iter()
                .any(|cell| cell.symbol() == "—" && cell.fg == DIM)
        );
        assert!(
            cells
                .iter()
                .any(|cell| cell.symbol() == "1" && cell.fg == DIM)
        );
    }

    #[test]
    fn renders_paused_track_marker_separately_from_selection() {
        let tracks = vec![Track {
            absolute_path: "/music/song.mp3".into(),
            relative_path: "song.mp3".into(),
            artist: None,
            title: "song".into(),
            album: None,
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: None,
        }];
        let mut app = App::new("/music".into(), tracks, vec![], NoopPlayback);
        app.playing_path = Some("/music/song.mp3".into());
        app.state = PlaybackState::Paused;

        assert!(render_app(&app, 100).contains('Ⅱ'));
    }

    #[test]
    fn shows_filter_counts_query_sort_and_folder_counts() {
        let tracks = vec![
            Track {
                absolute_path: "/music/A/alpha.mp3".into(),
                relative_path: "A/alpha.mp3".into(),
                artist: None,
                title: "alpha".into(),
                album: None,
                album_artist: None,
                compilation: false,
                disc_number: None,
                track_number: None,
                duration: None,
            },
            Track {
                absolute_path: "/music/A/beta.mp3".into(),
                relative_path: "A/beta.mp3".into(),
                artist: None,
                title: "beta".into(),
                album: None,
                album_artist: None,
                compilation: false,
                disc_number: None,
                track_number: None,
                duration: None,
            },
        ];
        let mut app = App::new("/music".into(), tracks, vec![], NoopPlayback);
        app.start_search();
        for character in "alpha".chars() {
            app.push_search(character);
        }
        app.cycle_sort();
        let rendered = render_app(&app, 130);

        assert!(rendered.contains("Tracks · All music · 1/2 tracks"));
        assert!(rendered.contains("/ alpha█"));
        assert!(rendered.contains("Artist ↑"));
        assert!(rendered.contains("All music"));
        assert!(rendered.contains(" 2"));
    }

    #[test]
    fn switches_between_single_and_three_panel_layout_at_110_columns() {
        let tracks = vec![Track {
            absolute_path: "/music/song.mp3".into(),
            relative_path: "song.mp3".into(),
            artist: None,
            title: "song".into(),
            album: None,
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: None,
        }];
        let mut app = App::new("/music".into(), tracks, vec![], NoopPlayback);

        let tracks_view = render_app(&app, 109);
        assert!(tracks_view.contains("Tracks · All music · 1 tracks"));
        assert!(tracks_view.contains("Repeat:off Shuffle:off"));
        assert!(!tracks_view.contains("Folders"));

        app.focus = Focus::Folders;
        let libraries_view = render_app(&app, 109);
        assert!(libraries_view.contains("Folders"));
        assert!(!libraries_view.contains("Tracks · All music"));

        let three_panel_view = render_app(&app, 110);
        assert!(three_panel_view.contains("Folders"));
        assert!(three_panel_view.contains("Tracks · All music · 1 tracks"));
        assert!(three_panel_view.contains("Queue · repeat off"));
        assert!(three_panel_view.contains("ormancy-deck"));
    }

    #[test]
    fn queue_panel_shows_items_and_playback_modes() {
        let tracks = vec![Track {
            absolute_path: "/music/song.mp3".into(),
            relative_path: "song.mp3".into(),
            artist: Some("Artist".into()),
            title: "Song".into(),
            album: None,
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: Some(std::time::Duration::from_secs(65)),
        }];
        let mut app = App::new("/music".into(), tracks, vec![], NoopPlayback);
        app.append_focused_to_queue();
        app.play_selected();
        app.toggle_shuffle();
        app.cycle_repeat();
        app.focus = Focus::Queue;

        let rendered = render_app(&app, 100);
        assert!(rendered.contains("Queue · repeat track · shuffle"));
        assert!(rendered.contains("Artist — Song"));
        assert!(rendered.contains("1:05"));
        assert!(rendered.contains('▶'));
    }

    #[test]
    fn truncates_by_display_width() {
        assert_eq!(truncate_with_ellipsis("Привіт", 4), "При…");
        assert_eq!(truncate_with_ellipsis("界abc", 3), "界…");
        assert_eq!(truncate_with_ellipsis("abc", 0), "");
    }

    #[test]
    fn sizes_view_position_gutter_from_visible_row_count() {
        assert_eq!(position_gutter_width(0), 1);
        assert_eq!(position_gutter_width(9), 1);
        assert_eq!(position_gutter_width(91), 2);
        assert_eq!(position_gutter_width(1_200), 4);
    }

    #[test]
    fn renders_help_warnings_and_sort_overlays() {
        let mut app = App::new(
            "/music".into(),
            vec![],
            vec!["broken tag".into()],
            NoopPlayback,
        );
        app.toggle_help();
        let help = render_app(&app, 100);
        assert!(help.contains("Help"));
        assert!(help.contains("sort selector / reverse order"));

        app.toggle_help();
        app.toggle_warnings();
        let warnings = render_app(&app, 100);
        assert!(warnings.contains("Warnings · 1"));
        assert!(warnings.contains("broken tag"));

        app.toggle_warnings();
        app.open_sort_picker();
        let sort = render_app(&app, 100);
        assert!(sort.contains("Sort by · Enter/Esc"));
        assert!(sort.contains("> Path"));
        assert!(sort.contains("Artist"));
    }

    #[test]
    fn scan_progress_does_not_hide_now_playing_and_volume_status_renders() {
        let tracks = vec![Track {
            absolute_path: "/music/song.mp3".into(),
            relative_path: "song.mp3".into(),
            artist: Some("Artist".into()),
            title: "Song".into(),
            album: None,
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: None,
        }];
        let mut app = App::new("/music".into(), tracks, vec![], NoopPlayback);
        app.play_selected();
        app.begin_scan();
        app.update_scan_progress(27);
        let scanning = render_app(&app, 100);
        assert!(scanning.contains("Scanning · 27 found"));
        assert!(scanning.contains("Artist — Song"));

        app.status = Some("Volume 65%".into());
        assert!(render_app(&app, 100).contains("Volume 65%"));
    }

    fn render_headers(width: u16) -> String {
        let tracks = vec![Track {
            absolute_path: "/music/song.mp3".into(),
            relative_path: "song.mp3".into(),
            artist: None,
            title: "song".into(),
            album: None,
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: None,
        }];
        let app = App::new("/music".into(), tracks, vec![], NoopPlayback);
        render_app(&app, width)
    }

    fn render_metadata(
        width: u16,
        artist: Option<&str>,
        title: &str,
        album: Option<&str>,
    ) -> String {
        let tracks = vec![Track {
            absolute_path: "/music/song.mp3".into(),
            relative_path: "song.mp3".into(),
            artist: artist.map(str::to_owned),
            title: title.to_owned(),
            album: album.map(str::to_owned),
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: None,
        }];
        let app = App::new("/music".into(), tracks, vec![], NoopPlayback);
        render_app(&app, width)
    }

    fn render_app(app: &App<NoopPlayback>, width: u16) -> String {
        render_app_at_height(app, width, 16)
    }

    fn render_app_at_height(app: &App<NoopPlayback>, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| super::draw(frame, &app.view()))
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }
    #[test]
    fn wrapped_warning_and_short_help_can_be_read_to_the_end() {
        let text = format!("{} END_WARNING", "long path ".repeat(80));
        let mut app = App::new("music".into(), vec![], vec![text], NoopPlayback);
        app.toggle_warnings();
        app.resize_overlays(ratatui::layout::Rect::new(0, 0, 40, 12));
        for _ in 0..400 {
            app.dispatch(crate::action::Action::SelectNext);
        }
        assert!(render_app_at_height(&app, 40, 12).contains("END_WARNING"));
        app.toggle_help();
        app.resize_overlays(ratatui::layout::Rect::new(0, 0, 80, 12));
        for _ in 0..100 {
            app.dispatch(crate::action::Action::SelectNext);
        }
        assert!(render_app_at_height(&app, 80, 12).contains("active folder"));
        app.resize_overlays(ratatui::layout::Rect::new(0, 0, 120, 32));
        assert_eq!(app.view().help_scroll, 0);
    }
    #[test]
    fn wide_folder_names_leave_the_count_visible() {
        let track = Track {
            absolute_path: "/music/Українська 音楽/a.wav".into(),
            relative_path: "Українська 音楽/a.wav".into(),
            artist: None,
            title: "a".into(),
            album: None,
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: None,
        };
        let app = App::new("music".into(), vec![track], vec![], NoopPlayback);
        let backend = TestBackend::new(24, 8);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| super::draw_folders(frame, &app.view(), frame.area()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = (0..8)
            .map(|y| (0..24).map(|x| buffer[(x, y)].symbol()).collect())
            .collect();
        let row = rows.iter().find(|row| row.contains("Українська")).unwrap();
        assert!(row.contains('1'), "{row}");
    }
    #[test]
    fn every_help_line_is_reachable_across_resize_and_reopen() {
        use crate::action::Action;
        let mut app = App::new("music".into(), vec![], vec![], NoopPlayback);
        app.toggle_help();
        for (width, height) in [(120, 32), (80, 12), (40, 12), (80, 12), (120, 32)] {
            let size = ratatui::layout::Rect::new(0, 0, width, height);
            app.resize_overlays(size);
            for _ in 0..100 {
                app.dispatch(Action::SelectPrevious);
            }
            let mut seen = String::new();
            for _ in 0..100 {
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal.draw(|f| super::draw_help(f, &app.view())).unwrap();
                let inner =
                    super::centered_rect(size, 72, 24).inner(ratatui::layout::Margin::new(1, 1));
                let mut viewport = String::new();
                for y in inner.y..inner.bottom() {
                    for x in inner.x..inner.right() {
                        viewport.push_str(terminal.backend().buffer()[(x, y)].symbol());
                    }
                }
                seen.push_str(
                    &viewport
                        .chars()
                        .filter(|c| !c.is_whitespace())
                        .collect::<String>(),
                );
                seen.push('\n');
                app.dispatch(Action::SelectNext);
            }
            for line in super::help_text().lines().filter(|l| !l.is_empty()) {
                let expected: String = line.chars().filter(|c| !c.is_whitespace()).collect();
                assert!(
                    seen.contains(&expected),
                    "unreachable at {width}x{height}: {line}"
                );
            }
        }
        app.toggle_help();
        app.toggle_help();
        assert_eq!(app.view().help_scroll, 0);
        assert!(render_app_at_height(&app, 80, 12).contains("move cursor"));
        for (width, height) in [(1, 1), (10, 4)] {
            app.resize_overlays(ratatui::layout::Rect::new(0, 0, width, height));
            render_app_at_height(&app, width, height);
        }
    }

    #[test]
    fn folder_counts_align_in_cells_for_unicode_names_and_multiple_digits() {
        use unicode_width::UnicodeWidthStr;
        for name in [
            "Українська 音楽",
            "音楽音楽音楽音楽音楽音楽",
            "Cafe\u{301}",
            "a",
        ] {
            for count in [1, 12, 123] {
                let tracks = (0..count)
                    .map(|i| Track {
                        absolute_path: format!("/music/{name}/{i}.wav").into(),
                        relative_path: format!("{name}/{i}.wav").into(),
                        title: i.to_string(),
                        artist: None,
                        album: None,
                        album_artist: None,
                        compilation: false,
                        disc_number: None,
                        track_number: None,
                        duration: None,
                    })
                    .collect();
                let app = App::new("music".into(), tracks, vec![], NoopPlayback);
                for width in [24, 25, 32] {
                    let mut terminal = Terminal::new(TestBackend::new(width, 8)).unwrap();
                    terminal
                        .draw(|f| super::draw_folders(f, &app.view(), f.area()))
                        .unwrap();
                    let mut row = String::new();
                    let mut x = 1;
                    while x < width - 1 {
                        let symbol = terminal.backend().buffer()[(x, 2)].symbol();
                        row.push_str(symbol);
                        x += u16::try_from(UnicodeWidthStr::width(symbol).max(1)).unwrap();
                    }
                    assert!(
                        row.trim_end().ends_with(&count.to_string()),
                        "{name}: {row}"
                    );
                    assert_eq!(UnicodeWidthStr::width(row.as_str()), usize::from(width - 2));
                    assert_eq!(terminal.backend().buffer()[(width - 1, 2)].symbol(), "│");
                }
            }
        }
        for width in 0..8 {
            assert_eq!(
                UnicodeWidthStr::width(super::pad_display_width("音楽e\u{301}", width).as_str()),
                width
            );
        }
    }
}
