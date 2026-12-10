use crate::playlist_store::Binding;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::Rect,
    widgets::{Block, Borders, Clear, Paragraph},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    Load(String),
    Clear,
    Shuffle,
}
impl Operation {
    pub fn label(&self) -> &str {
        match self {
            Self::Load(_) => "load playlist",
            Self::Clear => "clear Queue",
            Self::Shuffle => "replace Queue with shuffled Tracks",
        }
    }
}
#[derive(Clone, Debug)]
pub struct Pending {
    pub operation: Operation,
    pub signature: Vec<(u64, std::path::PathBuf)>,
}
#[derive(Default)]
pub struct Manager {
    pub open: bool,
    pub selected: usize,
    pub entry: usize,
    pub ids: Vec<String>,
    pub names: Vec<String>,
    pub preview: Option<Binding>,
    pub prompt: Option<(char, String)>,
    pub message: String,
    pub pending: Option<Pending>,
    pub pending_label: String,
    pub queue_target: Option<String>,
}
#[derive(Clone)]
pub enum Command {
    None,
    Preview(String),
    Load(String),
    Create(String),
    Save,
    ConfirmReplace,
    RequestClear,
    RequestShuffle,
    BeginLoad(String),
    CommitLoad(String),
    Rename(String),
    Remove,
    Rebind(String),
    BindRoot,
    Reload,
}
impl Manager {
    pub fn key(&mut self, key: KeyEvent) -> Command {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.open = false;
            return Command::None;
        }
        if let Some((_kind, text)) = &mut self.prompt {
            match key.code {
                KeyCode::Esc => self.prompt = None,
                KeyCode::Backspace => {
                    text.pop();
                }
                KeyCode::Char(c) => text.push(c),
                KeyCode::Enter => {
                    let (kind, text) = self.prompt.take().unwrap();
                    return match kind {
                        'n' => Command::Create(text),
                        'r' => Command::Rename(text),
                        'b' => Command::Rebind(text),
                        _ => Command::None,
                    };
                }
                _ => {}
            }
            return Command::None;
        }
        if self.pending.is_some() {
            match key.code {
                KeyCode::Char('d') => {
                    return Command::ConfirmReplace;
                }
                KeyCode::Char('s') => return Command::Save,
                KeyCode::Esc => {
                    self.pending = None;
                    self.message.clear();
                }
                _ => {}
            }
            return Command::None;
        }
        let count = self
            .preview
            .as_ref()
            .map_or(self.ids.len(), |b| b.document.entries.len());
        let cursor = if self.preview.is_some() {
            &mut self.entry
        } else {
            &mut self.selected
        };
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => {
                *cursor = (*cursor + 1).min(count.saturating_sub(1))
            }
            KeyCode::Up | KeyCode::Char('k') => *cursor = cursor.saturating_sub(1),
            KeyCode::Esc => {
                if self.preview.take().is_none() {
                    self.open = false;
                }
            }
            KeyCode::Enter if self.preview.is_none() => {
                return self
                    .ids
                    .get(self.selected)
                    .cloned()
                    .map_or(Command::None, Command::Preview);
            }
            KeyCode::Char('l') => {
                return self
                    .ids
                    .get(self.selected)
                    .cloned()
                    .map_or(Command::None, Command::Load);
            }
            KeyCode::Char('n') if self.preview.is_none() => {
                self.prompt = Some(('n', String::new()))
            }
            KeyCode::Char('r') if self.preview.is_some() => {
                self.prompt = Some(('r', String::new()))
            }
            KeyCode::Char('b') if self.preview.is_some() => {
                self.prompt = Some(('b', String::new()))
            }
            KeyCode::Char('B') if self.preview.is_some() => return Command::BindRoot,
            KeyCode::Char('d') if self.preview.is_some() => return Command::Remove,
            KeyCode::Char('s') if self.preview.is_none() => return Command::Save,
            KeyCode::Char('R') => return Command::Reload,
            _ => {}
        }
        Command::None
    }
    pub fn draw(&self, frame: &mut Frame<'_>, theme: &crate::theme::Theme, root: &std::path::Path) {
        use ratatui::{
            layout::{Constraint, Layout},
            style::Style,
            text::Line,
            widgets::{List, ListItem, ListState},
        };
        if !self.open {
            return;
        }
        let outer = frame.area();
        let w = outer.width.min(94);
        let h = outer.height.min(28);
        let area = Rect::new(
            outer.x + (outer.width - w) / 2,
            outer.y + (outer.height - h) / 2,
            w,
            h,
        );
        frame.render_widget(Clear, area);
        let title = self.preview.as_ref().map_or_else(
            || "Playlists".to_owned(),
            |b| format!("Playlist: {}", b.document.name),
        );
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .title_bottom(
                if self.preview.is_some() && self.pending.is_none() && self.prompt.is_none() {
                    " Edits save immediately "
                } else {
                    ""
                },
            );
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let rows = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(2),
            Constraint::Length(if self.prompt.is_some() { 3 } else { 2 }),
        ])
        .split(inner);
        let items: Vec<ListItem<'_>> = if let Some(b) = &self.preview {
            b.document
                .entries
                .iter()
                .enumerate()
                .map(|(i, e)| {
                    let available = b.document.root == root
                        && e.identity.map_or_else(
                            || root.join(&e.path).is_file(),
                            |id| {
                                crate::persistence::FileIdentity::from_path(&root.join(&e.path))
                                    == Some(id)
                            },
                        );
                    ListItem::new(crate::ui::truncate_with_ellipsis(
                        &format!(
                            "{} {} {}",
                            i + 1,
                            if available { "OK" } else { "MISSING" },
                            e.path.display()
                        ),
                        rows[0].width.saturating_sub(2) as usize,
                    ))
                })
                .collect()
        } else {
            self.names
                .iter()
                .map(|name| {
                    ListItem::new(crate::ui::truncate_with_ellipsis(
                        name,
                        rows[0].width.saturating_sub(2) as usize,
                    ))
                })
                .collect()
        };
        let mut selected = ListState::default().with_selected(Some(if self.preview.is_some() {
            self.entry
        } else {
            self.selected
        }));
        let list = List::new(items).highlight_symbol("> ").highlight_style(
            Style::default()
                .fg(theme.selection_fg)
                .bg(theme.selection_bg),
        );
        if self.names.is_empty() && self.preview.is_none() {
            frame.render_widget(Paragraph::new("No playlists. n Save Queue as…"), rows[0]);
        } else {
            frame.render_stateful_widget(list, rows[0], &mut selected);
        }
        let target = self.queue_target.as_deref().unwrap_or("new playlist");
        let actions = if let Some(p) = &self.pending {
            format!(
                "s Save & continue · d {}\nEsc Cancel",
                if p.operation == Operation::Clear {
                    "Clear"
                } else {
                    "Replace"
                }
            )
        } else if self.prompt.is_some() {
            "Enter Confirm · Esc Cancel".into()
        } else if self.preview.is_some() {
            "l Load · r Rename · d Remove\nb Relink · B Root · Esc Back".into()
        } else {
            "Enter View · l Load · n Save as…\ns Save Queue · R Reload · Esc Back".into()
        };
        frame.render_widget(
            Paragraph::new(actions).style(Style::default().fg(theme.secondary)),
            rows[1],
        );
        let message = if let Some((kind, text)) = &self.prompt {
            let label = match kind {
                'n' => "New playlist name",
                'r' => "Rename",
                _ => "Catalog-relative path",
            };
            format!(
                "{label}: {}\n{text}",
                self.message.lines().next().unwrap_or("")
            )
        } else if let Some(pending) = &self.pending {
            let description = if self.pending_label.is_empty() {
                pending.operation.label()
            } else {
                &self.pending_label
            };
            format!(
                "{}\nSave Queue to «{target}»",
                if self.message.is_empty() {
                    format!("Unsaved Queue: {description}")
                } else {
                    self.message.clone()
                }
            )
        } else {
            if self.message.is_empty()
                && let Some(preview) = &self.preview
            {
                format!("Edits apply to «{}»", preview.document.name)
            } else if self.message.is_empty() {
                format!("Save Queue to «{target}»")
            } else {
                format!("{}\nSave Queue to «{target}»", self.message)
            }
        };
        let text = message
            .lines()
            .enumerate()
            .map(|(i, line)| {
                let line = if self.prompt.is_some() && i > 0 {
                    crate::ui::input_tail(line, rows[2].width as usize)
                } else {
                    crate::ui::truncate_with_ellipsis(line, rows[2].width as usize)
                };
                Line::from(line)
            })
            .collect::<Vec<_>>();
        frame.render_widget(
            Paragraph::new(text).style(Style::default().fg(theme.primary)),
            rows[2],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    #[test]
    fn modal_navigation_prompt_cancel_and_discard() {
        let mut m = Manager {
            open: true,
            ids: vec!["one".into()],
            ..Manager::default()
        };
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert!(matches!(m.key(key(KeyCode::Enter)), Command::Preview(_)));
        m.key(key(KeyCode::Char('n')));
        m.key(key(KeyCode::Char('é')));
        assert!(matches!(m.key(key(KeyCode::Enter)),Command::Create(s) if s=="é"));
        m.pending = Some(Pending {
            operation: Operation::Load("one".into()),
            signature: vec![],
        });
        assert!(matches!(
            m.key(key(KeyCode::Char('d'))),
            Command::ConfirmReplace
        ));
        assert!(m.pending.is_some());
        m.key(key(KeyCode::Esc));
        assert!(m.pending.is_none());
    }
    #[test]
    fn renders_small_and_wide_empty_states() {
        for (w, h) in [(40, 12), (60, 16), (120, 32)] {
            let backend = ratatui::backend::TestBackend::new(w, h);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();
            let m = Manager {
                open: true,
                ..Manager::default()
            };
            terminal
                .draw(|f| {
                    m.draw(
                        f,
                        &crate::theme::Theme::default(),
                        std::path::Path::new("/music"),
                    )
                })
                .unwrap();
            let text = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>();
            assert!(text.contains("Playlists"));
            assert!(text.contains("No playlists"));
        }
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    #[test]
    fn long_paths_keep_input_error_and_confirmation_visible() {
        let root = std::path::Path::new("/music");
        let document = crate::playlist_store::Document::new(
            root,
            "Opened A",
            (0..120).map(|i| {
                std::path::PathBuf::from(format!("{}-{i}.flac", "音楽-long-path/".repeat(20)))
            }),
        );
        let binding = Binding {
            path: "/config/A.json".into(),
            revision: vec![],
            document,
            mapping: vec![],
            dirty: false,
            saved_order: None,
        };
        for (w, h) in [(40, 12), (60, 16), (120, 32)] {
            let mut m = Manager {
                open: true,
                preview: Some(binding.clone()),
                entry: 119,
                queue_target: Some("B".into()),
                prompt: Some(('r', "音楽".repeat(120))),
                message: "Write failed; original preserved".into(),
                ..Manager::default()
            };
            let backend = ratatui::backend::TestBackend::new(w, h);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();
            terminal
                .draw(|f| m.draw(f, &crate::theme::Theme::default(), root))
                .unwrap();
            let text = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect::<String>();
            assert!(text.contains("Enter Confirm"));
            assert!(text.contains("Esc Cancel"));
            assert!(text.contains("Rename:"));
            assert!(text.contains('▏'));
            m.prompt = None;
            m.pending = Some(Pending {
                operation: Operation::Clear,
                signature: vec![],
            });
            terminal
                .draw(|f| m.draw(f, &crate::theme::Theme::default(), root))
                .unwrap();
            let text = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect::<String>();
            assert!(text.contains("d Clear"));
            assert!(text.contains("Esc Cancel"));
            assert!(text.contains("Write failed"));
            assert!(text.contains("«B»"));
        }
    }
}
