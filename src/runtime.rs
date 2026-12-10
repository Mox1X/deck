use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use crossterm::event::KeyEvent;

use crate::action::AppEffect;
use crate::app::App;
use crate::app_view::AppView;
use crate::browser::DirectoryId;
use crate::keymap::{InputContext, KeyMap};
use crate::persistence::{Config, Paths, Persistence, RootState};
use crate::playback::{MpvPlayback, PlaybackBackend};
use crate::playlists::PlaylistCatalog;
use crate::scan::{self, ScanMessage, ScanOrchestrator, ScanTarget};
use crate::spectrum::SpectrumService;
use crate::watcher::WatchBatch;

/// Owns non-terminal orchestration for the application loop.
pub struct Runtime<B> {
    app: App<B>,
    keymap: KeyMap,
    persistence: Persistence,
    paths: Option<Paths>,
    playlists: PlaylistCatalog,
    playlist_manager: crate::playlist_manager::Manager,
    playlist_resolver: Option<crate::playlist_store::Resolver>,
    playlist_load_pending: Option<(String, Vec<(u64, PathBuf)>)>,
    scans: ScanOrchestrator,
    scan: Option<Receiver<ScanMessage>>,
    watch: Option<Receiver<WatchBatch>>,
    watch_rescan_pending: bool,
    root: PathBuf,
    canonical_root: Option<PathBuf>,
    catalog_complete: bool,
    restore_pending: bool,
    last_saved_config: Config,
    last_saved_state: Option<RootState>,
    last_position_save: Instant,
    session_dirty: bool,
    render_dirty: bool,
    last_current: Option<crate::queue::QueueItemId>,
    visualizer: SpectrumService,
}

impl Runtime<MpvPlayback> {
    pub fn new(directory: Option<PathBuf>) -> Result<Self, String> {
        let mut persistence = Persistence::load();
        let (keymap, key_warnings) = KeyMap::from_config(&persistence.config.keys);
        let no_color = std::env::var_os("NO_COLOR").is_some();
        let term = std::env::var("TERM").ok();
        let (colors_disabled, color_warning) = persistence
            .config
            .interface
            .colors_disabled(no_color, term.as_deref());
        let truecolor = std::env::var("COLORTERM").is_ok_and(|value| {
            matches!(value.to_ascii_lowercase().as_str(), "truecolor" | "24bit")
        });
        let (theme, theme_warnings) =
            crate::theme::Theme::resolve(&persistence.config.theme, colors_disabled, truecolor);
        let paths = persistence.paths().cloned();
        let root = directory
            .or_else(|| persistence.config.last_directory.clone())
            .ok_or_else(|| {
                "no music directory supplied and config.toml has no last_directory; run ormancy-deck <DIRECTORY>"
                    .to_owned()
            })?;
        let playback = MpvPlayback::new()?;
        let mut warnings = persistence.take_warnings();
        warnings.extend(key_warnings);
        warnings.extend(theme_warnings);
        warnings.extend(color_warning);
        let mut app = App::new(root.display().to_string(), Vec::new(), warnings, playback);
        let (playlists, playlist_warnings) = paths.as_ref().map_or_else(
            || (PlaylistCatalog::default(), Vec::new()),
            |paths| {
                PlaylistCatalog::load(
                    &paths.playlists,
                    &paths.legacy_collections,
                    &PlaylistCatalog::default(),
                )
            },
        );
        app.set_playlists(playlists.ids(), playlist_warnings);
        app.apply_preferences(
            persistence.config.sort_key,
            persistence.config.sort_direction,
            persistence.config.volume,
        );
        app.apply_panel_visibility(
            persistence.config.interface.show_folders,
            persistence.config.interface.show_cava,
            persistence.config.interface.show_queue,
        );
        app.set_theme(theme);
        app.help_text = keymap.help();

        let mut scans = ScanOrchestrator::default();
        let initial = scans.begin(ScanTarget::All).expect("no scan is active");
        let scan = Some(match paths.as_ref() {
            Some(paths) => scan::spawn_cached(root.clone(), initial, paths.cache.clone()),
            None => scan::spawn(root.clone(), initial),
        });
        app.begin_scan();
        Ok(Self {
            app,
            keymap,
            persistence,
            paths,
            playlists,
            playlist_manager: crate::playlist_manager::Manager::default(),
            playlist_resolver: None,
            playlist_load_pending: None,
            scans,
            scan,
            watch: None,
            watch_rescan_pending: false,
            root,
            canonical_root: None,
            catalog_complete: false,
            restore_pending: true,
            last_saved_config: Config::default(),
            last_saved_state: None,
            last_position_save: Instant::now(),
            session_dirty: true,
            render_dirty: true,
            last_current: None,
            visualizer: SpectrumService::default(),
        }
        .with_saved_config())
    }
}

impl<B: PlaybackBackend> Runtime<B> {
    fn with_saved_config(mut self) -> Self {
        self.last_saved_config = self.persistence.config.clone();
        self
    }

    fn view(&self) -> AppView<'_> {
        use crate::action::Action;
        let mut view = self.app.view();
        let label = |a| self.keymap.label(InputContext::Normal, &a);
        let play = if view.focus == crate::app::Focus::Folders {
            "Open"
        } else if view.focus == crate::app::Focus::Queue {
            "Play"
        } else {
            let selected = view.visible_tracks().nth(view.selected_track_index());
            if selected.is_some_and(|t| {
                view.queue_items()
                    .iter()
                    .any(|i| i.track.absolute_path == t.absolute_path)
            }) {
                "Play from Queue"
            } else {
                "Play once"
            }
        };
        view.hint = format!(
            "{} {play} · {} {}",
            label(Action::ActivateFocused),
            label(Action::AppendQueue),
            if view.focus == crate::app::Focus::Folders {
                "Queue Folder"
            } else {
                "Add to Queue"
            }
        );
        if self.app.terminal_width < 110 && view.focus == crate::app::Focus::Tracks {
            let name = view.active_directory().map_or("All music", |d| d.name());
            view.location_hint = format!(
                "{} {} · {name}",
                label(Action::FocusPrevious),
                if view.show_folders {
                    "Folders"
                } else {
                    "Panels"
                }
            );
        }
        if self.app.terminal_width < 80 && view.focus == crate::app::Focus::Tracks {
            view.hint = format!(
                "{} {play} · {} Add",
                label(Action::ActivateFocused),
                label(Action::AppendQueue)
            );
        }
        if self.app.terminal_width >= 80 {
            view.hint
                .push_str(&format!(" · {} Panels", label(Action::FocusNext)));
        }
        if view.focus == crate::app::Focus::Queue {
            view.hint = format!(
                "{} Play · {} Remove · {} Panels",
                label(Action::ActivateFocused),
                label(Action::RemoveQueue),
                label(Action::FocusNext)
            );
        }
        if view.search_editing() {
            view.hint = "Enter Apply · Esc Restore filter".into();
        }
        let context = input_context(&self.app);
        view.clear_hint = format!(
            "{} Clear filter",
            self.keymap.label(context, &Action::ClearFilter)
        );
        view.empty_queue_hint = format!("Add tracks with {} in Tracks", label(Action::AppendQueue));
        view.help_keys = format!(
            "{} Playlists · {} Help",
            label(Action::OpenPlaylists),
            label(Action::ToggleHelp)
        );
        if view.single_playback && !view.queue_items().is_empty() {
            view.hint
                .push_str(&format!(" · {} Return to Queue", label(Action::Next)));
        }
        view
    }

    pub fn bind_now_playing_socket(&mut self, path: &Path) -> Result<(), String> {
        self.app.now_playing.bind(path)
    }

    pub fn bind_spectrum_socket(&mut self, path: &Path) -> Result<(), String> {
        self.visualizer.bind_socket(path)
    }

    pub fn resize(&mut self, width: u16, height: u16) {
        self.app.terminal_width = width;
        self.app
            .resize_overlays(ratatui::layout::Rect::new(0, 0, width, height));
    }

    pub fn take_redraw(&mut self) -> bool {
        std::mem::take(&mut self.render_dirty)
    }

    pub fn draw(&self, frame: &mut ratatui::Frame<'_>) {
        crate::ui::draw(frame, &self.view());
        self.playlist_manager
            .draw(frame, &self.app.theme, &self.root);
    }

    pub fn should_quit(&self) -> bool {
        self.app.should_quit
    }

    pub fn update(&mut self, terminal_height: u16) {
        let before = (
            self.app.render_revision,
            self.app.status.clone(),
            self.app.scan_progress,
        );
        self.poll_playlist_resolver();
        self.app.tick();
        self.app.poll_playback();
        self.app.now_playing.tick();
        self.update_visualizer(terminal_height);
        self.poll_scan();
        self.poll_watcher();
        self.start_pending_watch_scan();
        self.render_dirty |= before
            != (
                self.app.render_revision,
                self.app.status.clone(),
                self.app.scan_progress,
            )
            || self.app.panel_visibility().1;

        if let Err(error) = sync_config(
            &self.app,
            &mut self.persistence,
            &mut self.last_saved_config,
        ) {
            self.app.show_persistence_error(error);
        }
        if self.last_current != self.app.queue_current_id() {
            self.session_dirty = true;
            self.last_current = self.app.queue_current_id();
        }
        let previous_position = self.last_saved_state.as_ref().and_then(active_position);
        let save_due = self.session_dirty
            || (self.app.position != previous_position
                && self.last_position_save.elapsed() >= Duration::from_secs(5));
        if let Some(root) = self.canonical_root.as_deref()
            && self.app.pending_seek.is_none()
            && save_due
            && let Err(error) = save_session(
                &self.app,
                root,
                &mut self.persistence,
                &mut self.last_saved_state,
                &mut self.last_position_save,
                false,
            )
        {
            self.app.show_persistence_error(error);
            return;
        }
        if save_due && self.app.pending_seek.is_none() {
            self.session_dirty = false;
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        self.session_dirty = true;
        self.render_dirty = true;
        if self.playlist_manager.open {
            if key.code == crossterm::event::KeyCode::Char('c')
                && key
                    .modifiers
                    .contains(crossterm::event::KeyModifiers::CONTROL)
            {
                self.app.dispatch(crate::action::Action::Quit);
                return;
            }
            if key.code == crossterm::event::KeyCode::Esc
                && self.playlist_manager.prompt.is_none()
                && self.playlist_manager.pending.is_none()
            {
                self.playlist_load_pending = None;
                self.playlist_resolver = None;
            }
            if self.playlist_load_pending.is_some() && key.code != crossterm::event::KeyCode::Esc {
                return;
            }
            self.sync_queue_target();
            let command = self.playlist_manager.key(key);
            if !self.playlist_manager.open {
                self.playlist_load_pending = None;
                self.playlist_resolver = None;
            }
            self.playlist_command(command);
            return;
        }
        let context = input_context(&self.app);
        if let Some(action) = self.keymap.action(context, key) {
            let effect = self.app.dispatch(action);
            self.handle_effect(effect);
            let queue = self.playlist_queue();
            if let Some(binding) = &mut self.app.playlist_binding {
                crate::playlist_store::merge(binding, &self.root, &queue);
            }
        }
    }

    pub fn shutdown(mut self) -> Result<(), String> {
        self.app.shutdown();
        let final_save = self.canonical_root.as_deref().map(|root| {
            save_session(
                &self.app,
                root,
                &mut self.persistence,
                &mut self.last_saved_state,
                &mut self.last_position_save,
                true,
            )
        });
        let final_config = sync_config(
            &self.app,
            &mut self.persistence,
            &mut self.last_saved_config,
        );
        final_save.transpose()?;
        final_config
    }

    fn handle_effect(&mut self, effect: AppEffect) {
        match effect {
            AppEffect::ClearQueue => {
                self.playlist_command(crate::playlist_manager::Command::RequestClear)
            }
            AppEffect::ShuffleTracks => {
                self.playlist_command(crate::playlist_manager::Command::RequestShuffle)
            }
            AppEffect::SaveQueue => self.playlist_command(crate::playlist_manager::Command::Save),
            AppEffect::SaveQueueAs(name) => {
                self.playlist_command(crate::playlist_manager::Command::Create(name))
            }
            AppEffect::Rescan { all } => self.refresh(all),
            AppEffect::LoadPlaylist(id) => self.load_playlist(&id),
            AppEffect::OpenPlaylists => {
                self.playlist_manager.preview = None;
                self.refresh_playlist_list();
                self.playlist_manager.open = true;
                self.sync_queue_target();
            }
            AppEffect::None => {}
        }
    }

    fn update_visualizer(&mut self, terminal_height: u16) {
        let (_, configured_visible, _) = self.app.panel_visibility();
        let visible = crate::ui::cava_layout_visible(configured_visible, terminal_height);
        self.visualizer.update(
            visible,
            self.app.state == crate::app::PlaybackState::Playing,
            self.app.visualizer_source(),
        );
        let frame = self.visualizer.reader().latest();
        self.app
            .set_visualizer(frame.levels, frame.message, frame.state == "unavailable");
    }

    fn load_playlist(&mut self, id: &str) {
        self.playlist_command(crate::playlist_manager::Command::Load(id.into()));
    }

    fn sync_queue_target(&mut self) {
        self.playlist_manager.queue_target = self
            .app
            .playlist_binding
            .as_ref()
            .map(|b| b.document.name.clone());
    }
    fn queue_needs_save(&self) -> bool {
        !self.app.view().queue_items().is_empty()
            && self.app.playlist_binding.as_ref().is_none_or(|b| b.dirty)
    }
    fn request_operation(
        &mut self,
        operation: crate::playlist_manager::Operation,
        approved: bool,
    ) -> Result<(), String> {
        use crate::playlist_manager::{Command, Operation, Pending};
        if let Operation::Load(id) = &operation {
            let b = self.read_playlist(id)?;
            self.playlist_manager.pending_label = format!(
                "load «{}»; replace Queue and stop playback",
                b.document.name
            );
            if b.document.root != self.root {
                return Err(
                    "Different music root; explicitly bind the opened playlist first".into(),
                );
            }
        }
        if !matches!(&operation, Operation::Load(_)) {
            self.playlist_manager.pending_label = operation.label().into();
        }
        if operation == Operation::Shuffle {
            self.app.visible_queue_tracks()?;
        }
        let queue = self.playlist_queue();
        if let Some(active) = &mut self.app.playlist_binding {
            crate::playlist_store::merge(active, &self.root, &queue);
        }
        if self.queue_needs_save() && !approved {
            self.playlist_manager.pending = Some(Pending {
                operation,
                signature: queue,
            });
            self.playlist_manager.prompt = None;
            self.playlist_manager.message.clear();
            self.playlist_manager.open = true;
            self.sync_queue_target();
            return Ok(());
        }
        match operation {
            Operation::Load(id) => self.try_playlist_command(Command::BeginLoad(id)),
            Operation::Clear => {
                self.playlist_load_pending = None;
                self.playlist_resolver = None;
                self.app
                    .dispatch(crate::action::Action::ClearQueueConfirmed);
                self.app.playlist_binding = None;
                self.playlist_manager.open = false;
                Ok(())
            }
            Operation::Shuffle => {
                let tracks = self.app.visible_queue_tracks()?;
                self.playlist_load_pending = None;
                self.playlist_resolver = None;
                self.app.start_shuffled_tracks(tracks);
                self.playlist_manager.open = false;
                Ok(())
            }
        }
    }
    fn continue_pending(&mut self) -> Result<(), String> {
        if let Some(pending) = self.playlist_manager.pending.take() {
            let approved = pending.signature == self.playlist_queue();
            self.request_operation(pending.operation, approved)?;
        }
        Ok(())
    }

    fn playlist_queue(&self) -> Vec<(u64, PathBuf)> {
        self.app
            .view()
            .queue_items()
            .iter()
            .map(|i| (i.id.0, i.track.relative_path.clone()))
            .collect()
    }

    fn read_playlist(&self, id: &str) -> Result<crate::playlist_store::Binding, String> {
        use crate::playlist_store::{Binding, Document};
        if id.is_empty()
            || !Path::new(id)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            || Path::new(id).components().count() != 1
        {
            return Err("invalid playlist ID".into());
        }
        let paths = self
            .paths
            .as_ref()
            .ok_or("configuration directory unavailable")?;
        let directory = if paths.playlists.is_dir() {
            &paths.playlists
        } else {
            &paths.legacy_collections
        };
        let path = directory.join(format!("{id}.json"));
        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
        let root = self
            .canonical_root
            .as_deref()
            .ok_or("catalog is still scanning")?;
        let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        let document = if value.get("version").and_then(|v| v.as_u64()) == Some(2) {
            let d: Document = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            d.validate()?;
            d
        } else {
            let playlist = crate::playlists::load_one(&path)?;
            let mut doc = Document::new(root, &playlist.name, playlist.tracks.clone());
            for e in &mut doc.entries {
                if !root.join(&e.path).is_file()
                    && let Some(cache) = self.paths.as_ref()
                    && let Some(path) = crate::cache::resolve_alias(&cache.cache, root, &e.path)
                {
                    e.path = path;
                    e.identity = crate::persistence::FileIdentity::from_path(&root.join(&e.path));
                }
            }
            doc
        };
        Ok(Binding {
            path,
            revision: bytes,
            document,
            mapping: Vec::new(),
            dirty: false,
            saved_order: None,
        })
    }

    fn refresh_playlist_list(&mut self) {
        if let Some(paths) = &self.paths {
            let (catalog, warnings) =
                PlaylistCatalog::load(&paths.playlists, &paths.legacy_collections, &self.playlists);
            self.playlists = catalog;
            self.app.set_playlists(self.playlists.ids(), warnings);
        }
        self.playlist_manager.ids = self.playlists.ids();
        self.playlist_manager.names = self
            .playlist_manager
            .ids
            .iter()
            .map(|id| {
                let p = self.playlists.get(id).unwrap();
                let missing = p
                    .tracks
                    .iter()
                    .filter(|path| !self.app.tracks().iter().any(|t| &t.relative_path == *path))
                    .count();
                format!(
                    "{} · {} tracks · {} missing",
                    p.name,
                    p.tracks.len(),
                    missing
                )
            })
            .collect();
        self.playlist_manager.selected = self
            .playlist_manager
            .selected
            .min(self.playlist_manager.ids.len().saturating_sub(1));
    }

    fn playlist_command(&mut self, command: crate::playlist_manager::Command) {
        let retry = match &command {
            crate::playlist_manager::Command::Create(name) => Some(('n', name.clone())),
            crate::playlist_manager::Command::Rename(name) => Some(('r', name.clone())),
            crate::playlist_manager::Command::Rebind(path) => Some(('b', path.clone())),
            _ => None,
        };
        if let Err(error) = self.try_playlist_command(command) {
            if retry.is_some() {
                self.playlist_manager.prompt = retry;
                self.playlist_manager.open = true;
            }
            self.playlist_manager.message = error.clone();
            self.app.show_playlist_error(error);
        }
        self.sync_queue_target();
        self.render_dirty = true;
        self.session_dirty = true;
    }
    fn try_playlist_command(
        &mut self,
        command: crate::playlist_manager::Command,
    ) -> Result<(), String> {
        use crate::playlist_manager::Command;
        use crate::playlist_store::{self, Binding, Document};
        let committing = matches!(&command, Command::CommitLoad(_));
        let root = self
            .canonical_root
            .clone()
            .ok_or("catalog is still scanning")?;
        if self.app.temporary_session || !self.catalog_complete {
            return Err("Playlist editing requires a complete catalog; rescan all first".into());
        }
        match command {
            Command::None => {}
            Command::RequestClear => {
                return self.request_operation(crate::playlist_manager::Operation::Clear, false);
            }
            Command::RequestShuffle => {
                return self.request_operation(crate::playlist_manager::Operation::Shuffle, false);
            }
            Command::ConfirmReplace => return self.continue_pending(),
            Command::Load(id) => {
                return self.request_operation(crate::playlist_manager::Operation::Load(id), false);
            }
            Command::Preview(id) => {
                let binding = self.read_playlist(&id)?;
                self.playlist_manager.entry = 0;
                self.playlist_manager.message.clear();
                if binding.document.root == root {
                    self.playlist_resolver = Some(playlist_store::Resolver::start(
                        binding.document.clone(),
                        self.app.tracks().to_vec(),
                    ));
                }
                self.playlist_manager.preview = Some(binding);
            }
            Command::BeginLoad(id) | Command::CommitLoad(id) => {
                let mut binding = self.read_playlist(&id)?;
                if binding.document.root != root {
                    return Err(
                        "Different music root: view playlist and press B to bind it explicitly"
                            .into(),
                    );
                }
                if let Some(preview) = &self.playlist_manager.preview
                    && preview.path == binding.path
                    && preview.revision == binding.revision
                {
                    binding = preview.clone();
                }
                let signature = self.playlist_queue();
                let completed = committing
                    && self
                        .playlist_manager
                        .preview
                        .as_ref()
                        .is_some_and(|p| p.revision == binding.revision)
                    && self
                        .playlist_load_pending
                        .as_ref()
                        .is_some_and(|(pending, queue)| pending == &id && queue == &signature);
                if !completed {
                    if self.playlist_load_pending.is_some() {
                        self.playlist_load_pending = None;
                        return self.request_operation(
                            crate::playlist_manager::Operation::Load(id),
                            false,
                        );
                    }
                    self.playlist_load_pending = Some((id, signature));
                    self.playlist_resolver = Some(playlist_store::Resolver::start(
                        binding.document.clone(),
                        self.app.tracks().to_vec(),
                    ));
                    self.playlist_manager.preview = Some(binding);
                    self.playlist_manager.message = "Resolving playlist files… Esc Cancel".into();
                    self.playlist_manager.open = true;
                    return Ok(());
                }
                self.playlist_load_pending = None;
                let by_path: std::collections::HashMap<_, _> = self
                    .app
                    .tracks()
                    .iter()
                    .map(|t| (&t.relative_path, t))
                    .collect();
                let mut resolved = Vec::new();
                let mut ids = Vec::new();
                let mut notices = Vec::new();
                for e in &binding.document.entries {
                    if let Some(t) = by_path.get(&e.path).filter(|t| {
                        e.identity.is_none()
                            || crate::persistence::FileIdentity::from_path(&t.absolute_path)
                                == e.identity
                    }) {
                        resolved.push((*t).clone());
                        ids.push(e.id.clone());
                    } else {
                        notices.push(format!("Playlist: missing {}", e.path.display()));
                    }
                }
                self.app
                    .replace_queue_from_playlist(&binding.document.name, resolved, notices);
                binding.mapping = self
                    .playlist_queue()
                    .iter()
                    .zip(ids)
                    .map(|((id, _), e)| (*id, e))
                    .collect();
                self.playlist_resolver = Some(playlist_store::Resolver::start(
                    binding.document.clone(),
                    self.app.tracks().to_vec(),
                ));
                binding.saved_order = Some(
                    binding
                        .document
                        .entries
                        .iter()
                        .map(|e| e.id.clone())
                        .collect(),
                );
                self.app.playlist_binding = Some(binding);
                self.playlist_manager.open = false;
            }
            Command::Create(name) => {
                let doc = Document::new(
                    &root,
                    name.trim(),
                    self.playlist_queue().into_iter().map(|(_, p)| p),
                );
                let path = self
                    .paths
                    .as_ref()
                    .ok_or("configuration unavailable")?
                    .playlists
                    .join(format!("{}.json", doc.id));
                let revision = playlist_store::save(&path, None, &doc)?;
                let mapping = self
                    .playlist_queue()
                    .iter()
                    .zip(&doc.entries)
                    .map(|((id, _), e)| (*id, e.id.clone()))
                    .collect();
                self.playlist_resolver = Some(playlist_store::Resolver::start(
                    doc.clone(),
                    self.app.tracks().to_vec(),
                ));
                self.app.playlist_binding = Some(Binding {
                    path,
                    revision,
                    document: doc,
                    mapping,
                    dirty: false,
                    saved_order: None,
                });
                self.playlist_manager.preview = None;
                self.refresh_playlist_list();
                let name = self
                    .app
                    .playlist_binding
                    .as_ref()
                    .unwrap()
                    .document
                    .name
                    .clone();
                self.playlist_manager.message = format!("Queue saved to «{name}»");
                self.app.status = Some(self.playlist_manager.message.clone());
                self.continue_pending()?;
            }
            Command::Save => {
                let queue = self.playlist_queue();
                if self.app.playlist_binding.is_none() {
                    self.playlist_manager.open = true;
                    self.playlist_manager.prompt = Some(('n', String::new()));
                    self.sync_queue_target();
                    return Ok(());
                }
                let active = self.app.playlist_binding.as_mut().unwrap();
                playlist_store::merge(active, &root, &queue);
                active.revision =
                    playlist_store::save(&active.path, Some(&active.revision), &active.document)?;
                active.dirty = false;
                active.saved_order = Some(
                    active
                        .document
                        .entries
                        .iter()
                        .map(|e| e.id.clone())
                        .collect(),
                );
                if let Some(preview) = &mut self.playlist_manager.preview
                    && preview.path == active.path
                {
                    *preview = active.clone();
                }
                self.playlist_manager.message =
                    format!("Queue saved to «{}»", active.document.name);
                self.app.status = Some(self.playlist_manager.message.clone());
                self.refresh_playlist_list();
                self.continue_pending()?;
            }
            Command::Rename(_) | Command::Remove | Command::Rebind(_) | Command::BindRoot => {
                let preview = self
                    .playlist_manager
                    .preview
                    .as_ref()
                    .ok_or("View a playlist first")?;
                let mut edited = preview.clone();
                match command {
                    Command::Rename(name) => edited.document.name = name.trim().into(),
                    Command::Remove => {
                        if self.playlist_manager.entry < edited.document.entries.len() {
                            edited.document.entries.remove(self.playlist_manager.entry);
                        }
                    }
                    Command::Rebind(path) => {
                        let track = self
                            .app
                            .tracks()
                            .iter()
                            .find(|t| t.relative_path == Path::new(&path))
                            .ok_or("Choose an existing catalog-relative path")?;
                        let e = edited
                            .document
                            .entries
                            .get_mut(self.playlist_manager.entry)
                            .ok_or("No entry selected")?;
                        let id = e.id.clone();
                        *e = playlist_store::entry(&root, track.relative_path.clone());
                        e.id = id;
                    }
                    Command::BindRoot => edited.document.root = root.clone(),
                    _ => {}
                }
                if self
                    .app
                    .playlist_binding
                    .as_ref()
                    .is_some_and(|b| b.path == edited.path && b.dirty)
                {
                    return Err("Save Queue changes before editing this document".into());
                }
                edited.revision =
                    playlist_store::save(&edited.path, Some(&edited.revision), &edited.document)?;
                if let Some(active) = &mut self.app.playlist_binding
                    && active.path == edited.path
                {
                    // Keep the queue independent; a subsequent save must use this new document as its base.
                    active.document = edited.document.clone();
                    active.revision = edited.revision.clone();
                    active.saved_order = Some(
                        edited
                            .document
                            .entries
                            .iter()
                            .map(|e| e.id.clone())
                            .collect(),
                    );
                }
                self.playlist_resolver = Some(playlist_store::Resolver::start(
                    edited.document.clone(),
                    self.app.tracks().to_vec(),
                ));
                self.playlist_manager.preview = Some(edited);
                self.refresh_playlist_list();
                self.playlist_manager.message = format!(
                    "«{}» saved immediately",
                    self.playlist_manager
                        .preview
                        .as_ref()
                        .unwrap()
                        .document
                        .name
                );
            }
            Command::Reload => {
                self.playlist_manager.preview = None;
                self.refresh_playlist_list();
            }
        }
        Ok(())
    }

    fn poll_playlist_resolver(&mut self) {
        if let Some(resolver) = &self.playlist_resolver
            && let Ok(document) = resolver.results.try_recv()
        {
            if let Some(active) = &mut self.app.playlist_binding
                && active.document.id == document.id
            {
                for updated in &document.entries {
                    if let Some(e) = active
                        .document
                        .entries
                        .iter_mut()
                        .find(|e| e.id == updated.id)
                    {
                        *e = updated.clone();
                    }
                }
            }
            if let Some(preview) = &mut self.playlist_manager.preview
                && preview.document.id == document.id
            {
                preview.document = document;
            }
            self.playlist_resolver = None;
            if let Some((id, _)) = self.playlist_load_pending.clone() {
                self.playlist_command(crate::playlist_manager::Command::CommitLoad(id));
            }
            self.render_dirty = true;
            self.session_dirty = true;
        }
    }

    fn poll_scan(&mut self) {
        let Some(receiver) = self.scan.as_ref() else {
            return;
        };
        let (messages, disconnected) = scan::collect_available(receiver);
        let batch = self.scans.consume(messages, disconnected);
        if let Some(found) = batch.progress {
            self.app.update_scan_progress(found);
        }
        let Some(outcome) = batch.outcome else {
            return;
        };
        match (outcome.target, outcome.result) {
            (ScanTarget::All, Ok(result)) => {
                let scanned_root = result.root.clone();
                let partial = result.partial;
                self.catalog_complete = !partial;
                self.app.apply_full_scan(result);
                if !partial {
                    self.accept_scanned_root(scanned_root);
                } else if self.restore_pending {
                    self.app.temporary_session = true;
                }
            }
            (ScanTarget::Branch(directory), Ok(result)) => {
                self.catalog_complete &= !result.partial;
                self.app.apply_branch_scan(&directory, result);
                if self.playlist_load_pending.is_none()
                    && let Some(binding) = self
                        .playlist_manager
                        .preview
                        .as_ref()
                        .or(self.app.playlist_binding.as_ref())
                {
                    self.playlist_resolver = Some(crate::playlist_store::Resolver::start(
                        binding.document.clone(),
                        self.app.tracks().to_vec(),
                    ));
                }
            }
            (_, Err(error)) => {
                self.catalog_complete = false;
                self.app.show_refresh_error(error);
                if self.restore_pending {
                    self.app.temporary_session = true;
                }
            }
        }
        self.session_dirty = true;
        self.scan = None;
    }

    fn accept_scanned_root(&mut self, scanned_root: PathBuf) {
        self.root.clone_from(&scanned_root);
        self.canonical_root = Some(scanned_root.clone());
        if let Some(paths) = self.paths.as_ref()
            && self.watch.is_none()
        {
            match crate::watcher::spawn(
                &scanned_root,
                &paths.config_directory,
                vec![
                    paths.config_directory.clone(),
                    paths.state.parent().unwrap().to_path_buf(),
                    paths.cache.parent().unwrap().to_path_buf(),
                ],
            ) {
                Ok(receiver) => self.watch = Some(receiver),
                Err(error) => self
                    .app
                    .add_warning(format!("watcher unavailable: {error}")),
            }
        }
        if let Some(binding) = self
            .playlist_manager
            .preview
            .as_ref()
            .or(self.app.playlist_binding.as_ref())
        {
            self.playlist_resolver = Some(crate::playlist_store::Resolver::start(
                binding.document.clone(),
                self.app.tracks().to_vec(),
            ));
        }
        self.persistence.config.last_directory = Some(scanned_root.clone());
        if self.restore_pending {
            let temporary = self.app.temporary_session;
            self.app.temporary_session = false;
            if let Some(saved) = self.persistence.root_state(&scanned_root).cloned() {
                let missing = self.app.restore_session(&scanned_root, &saved);
                let restored_ids: std::collections::HashSet<_> =
                    self.playlist_queue().iter().map(|(id, _)| *id).collect();
                if let Some(binding) = &mut self.app.playlist_binding {
                    binding.mapping.retain(|(id, _)| restored_ids.contains(id));
                }
                if let Some(binding) = &self.app.playlist_binding {
                    self.playlist_resolver = Some(crate::playlist_store::Resolver::start(
                        binding.document.clone(),
                        self.app.tracks().to_vec(),
                    ));
                }
                if missing > 0 {
                    self.app.status = Some(format!(
                        "Session restored · {missing} missing queue track(s) skipped"
                    ));
                }
            } else if temporary {
                self.app
                    .dispatch(crate::action::Action::ClearQueueConfirmed);
            }
            self.restore_pending = false;
            if let Err(error) = save_session(
                &self.app,
                &scanned_root,
                &mut self.persistence,
                &mut self.last_saved_state,
                &mut self.last_position_save,
                true,
            ) {
                self.app.show_persistence_error(error);
            }
        }
    }

    fn poll_watcher(&mut self) {
        let Some(receiver) = self.watch.as_ref() else {
            return;
        };
        while let Ok(batch) = receiver.try_recv() {
            for warning in batch.warnings {
                self.app.add_warning(warning);
            }
            if batch.playlists_changed
                && let Some(paths) = self.paths.as_ref()
            {
                let (updated, warnings) = PlaylistCatalog::load(
                    &paths.playlists,
                    &paths.legacy_collections,
                    &self.playlists,
                );
                self.playlists = updated;
                self.app.set_playlists(self.playlists.ids(), warnings);
                self.playlist_manager.ids = self.playlists.ids();
            }
            if batch.full_reconcile || !batch.paths.is_empty() {
                self.watch_rescan_pending = true;
            }
        }
    }

    fn start_pending_watch_scan(&mut self) {
        if self.watch_rescan_pending && !self.scans.is_active() {
            self.refresh(true);
            self.watch_rescan_pending = false;
        }
    }

    fn refresh(&mut self, all: bool) {
        let active = self
            .app
            .active_directory()
            .map(|directory| directory.id().clone());
        let target = match (all, active) {
            (true, _) | (_, Some(DirectoryId::Root)) | (_, None) => ScanTarget::All,
            (false, Some(DirectoryId::Relative(directory))) => ScanTarget::Branch(directory),
        };
        if let Some(request) = self.scans.begin(target) {
            self.scan = Some(
                match self.paths.as_ref().map(|paths| paths.cache.as_path()) {
                    Some(path) if request == ScanTarget::All => {
                        scan::spawn_cached(self.root.clone(), request, path.to_path_buf())
                    }
                    _ => scan::spawn(self.root.clone(), request),
                },
            );
            self.app.begin_scan();
        }
    }
}

fn input_context<B: PlaybackBackend>(app: &App<B>) -> InputContext {
    if app.palette_is_open() {
        InputContext::Palette
    } else if app.sort_picker_is_open() {
        InputContext::SortPicker
    } else if app.modal_is_open() {
        InputContext::Overlay
    } else if app.search_editing() {
        InputContext::Filter
    } else {
        InputContext::Normal
    }
}

fn sync_config<B: PlaybackBackend>(
    app: &App<B>,
    persistence: &mut Persistence,
    last_saved: &mut Config,
) -> Result<(), String> {
    persistence.config.volume = app
        .volume
        .unwrap_or(persistence.config.volume)
        .clamp(0.0, 100.0);
    persistence.config.sort_key = app.sort_key();
    persistence.config.sort_direction = app.sort_direction();
    let (folders, cava, queue) = app.panel_visibility();
    persistence.config.interface.show_folders = folders;
    persistence.config.interface.show_cava = cava;
    persistence.config.interface.show_queue = queue;
    if persistence.config == *last_saved {
        return Ok(());
    }
    persistence.save_config()?;
    *last_saved = persistence.config.clone();
    Ok(())
}

fn save_session<B: PlaybackBackend>(
    app: &App<B>,
    root: &Path,
    persistence: &mut Persistence,
    last_saved: &mut Option<RootState>,
    last_position_save: &mut Instant,
    force: bool,
) -> Result<(), String> {
    let snapshot = app.session_snapshot(root);
    let structural_change = last_saved.as_ref().is_none_or(|previous| {
        let mut previous = previous.clone();
        let mut snapshot_without_position = snapshot.clone();
        clear_position(&mut previous);
        clear_position(&mut snapshot_without_position);
        previous != snapshot_without_position
    });
    let position_change = last_saved
        .as_ref()
        .is_none_or(|old| active_position(old) != active_position(&snapshot));
    if !force
        && !structural_change
        && !(position_change && last_position_save.elapsed() >= Duration::from_secs(5))
    {
        return Ok(());
    }
    persistence.save_root_state(snapshot.clone())?;
    *last_saved = Some(snapshot);
    if position_change || force {
        *last_position_save = Instant::now();
    }
    Ok(())
}

fn active_position(state: &RootState) -> Option<f64> {
    state.single_playback.as_ref().map_or_else(
        || state.queue.as_ref().and_then(|q| q.position_seconds),
        |s| s.position,
    )
}
fn clear_position(state: &mut RootState) {
    if let Some(single) = &mut state.single_playback {
        single.position = None;
    }
    if let Some(queue) = &mut state.queue {
        queue.position_seconds = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::Action;
    use crate::playback::PlaybackEvent;

    struct NoopPlayback;

    impl PlaybackBackend for NoopPlayback {
        fn load(&mut self, _: &Path) -> Result<(), String> {
            Ok(())
        }
        fn set_paused(&mut self, _: bool) -> Result<(), String> {
            Ok(())
        }
        fn toggle_pause(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn seek_relative(&mut self, _: f64) -> Result<(), String> {
            Ok(())
        }
        fn seek_absolute(&mut self, _: f64) -> Result<(), String> {
            Ok(())
        }
        fn set_volume(&mut self, _: f64) -> Result<(), String> {
            Ok(())
        }
        fn change_volume(&mut self, _: f64) -> Result<(), String> {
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
    fn input_context_tracks_active_editor_or_overlay() {
        let mut app = App::new("/music".into(), Vec::new(), Vec::new(), NoopPlayback);
        assert_eq!(input_context(&app), InputContext::Normal);

        app.dispatch(Action::StartFilter);
        assert_eq!(input_context(&app), InputContext::Filter);
        app.dispatch(Action::OpenSort);
        assert_eq!(input_context(&app), InputContext::SortPicker);
        app.dispatch(Action::OpenPalette);
        assert_eq!(input_context(&app), InputContext::Palette);
    }
    fn fixture(root: &Path) -> Runtime<NoopPlayback> {
        let config_dir = root.join("config");
        let state_dir = root.join("state");
        let paths = Paths {
            config_directory: config_dir.clone(),
            config: config_dir.join("config.toml"),
            state: state_dir.join("state.toml"),
            cache: root.join("cache.sqlite"),
            playlists: config_dir.join("playlists"),
            legacy_collections: config_dir.join("collections"),
        };
        let track = crate::library::Track {
            absolute_path: root.join("a.wav"),
            relative_path: "a.wav".into(),
            artist: None,
            title: "A".into(),
            album: None,
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: None,
        };
        std::fs::write(&track.absolute_path, b"audio").unwrap();
        let (keymap, _) = KeyMap::from_config(&Default::default());
        Runtime {
            app: App::new(
                root.display().to_string(),
                vec![track],
                vec![],
                NoopPlayback,
            ),
            keymap,
            persistence: Persistence::isolated(),
            paths: Some(paths),
            playlists: Default::default(),
            playlist_manager: Default::default(),
            playlist_resolver: None,
            playlist_load_pending: None,
            scans: Default::default(),
            scan: None,
            watch: None,
            watch_rescan_pending: false,
            root: root.into(),
            canonical_root: Some(root.into()),
            catalog_complete: true,
            restore_pending: false,
            last_saved_config: Default::default(),
            last_saved_state: None,
            last_position_save: Instant::now(),
            session_dirty: false,
            render_dirty: false,
            last_current: None,
            visualizer: SpectrumService::default(),
        }
    }
    #[test]
    fn manual_queue_clear_requires_confirmation_and_cancel_preserves_audio() {
        use crate::playlist_manager::{Command, Operation};
        let tmp = tempfile::tempdir().unwrap();
        let mut r = fixture(tmp.path());
        r.app.append_focused_to_queue();
        r.app.play_selected();
        let queue = r.playlist_queue();
        r.request_operation(Operation::Clear, false).unwrap();
        assert!(r.playlist_manager.pending.is_some());
        assert_eq!(r.playlist_queue(), queue);
        r.playlist_manager.key(KeyEvent::new(
            crossterm::event::KeyCode::Esc,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(r.playlist_queue(), queue);
        assert_eq!(r.app.state, crate::app::PlaybackState::Playing);
        r.request_operation(Operation::Clear, false).unwrap();
        r.try_playlist_command(Command::ConfirmReplace).unwrap();
        assert!(r.playlist_queue().is_empty());
        assert!(r.app.playlist_binding.is_none());
    }
    #[test]
    fn save_and_clear_manual_queue_requires_name_and_saves_before_clear() {
        use crate::playlist_manager::{Command, Operation};
        let tmp = tempfile::tempdir().unwrap();
        let mut r = fixture(tmp.path());
        r.app.append_focused_to_queue();
        r.request_operation(Operation::Clear, false).unwrap();
        r.try_playlist_command(Command::Save).unwrap();
        assert!(r.playlist_manager.prompt.is_some());
        assert_eq!(r.playlist_queue().len(), 1);
        r.try_playlist_command(Command::Create("Manual".into()))
            .unwrap();
        assert!(r.playlist_queue().is_empty());
        let path = std::fs::read_dir(&r.paths.as_ref().unwrap().playlists)
            .unwrap()
            .flatten()
            .find(|e| e.path().extension().is_some_and(|e| e == "json"))
            .unwrap()
            .path();
        let saved: crate::playlist_store::Document =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(saved.name, "Manual");
        assert_eq!(saved.entries.len(), 1);
    }
    #[test]
    fn stale_confirmation_reprompts_and_shuffle_detaches_saved_playlist() {
        use crate::playlist_manager::{Command, Operation};
        let tmp = tempfile::tempdir().unwrap();
        let mut r = fixture(tmp.path());
        r.app.append_focused_to_queue();
        r.request_operation(Operation::Shuffle, false).unwrap();
        r.app.append_focused_to_queue();
        r.try_playlist_command(Command::ConfirmReplace).unwrap();
        assert!(r.playlist_manager.pending.is_some());
        assert_eq!(r.playlist_queue().len(), 2);
        r.try_playlist_command(Command::Create("Original".into()))
            .unwrap();
        assert!(r.app.playlist_binding.is_none());
        assert_eq!(r.playlist_queue().len(), 1);
        assert!(r.app.view().shuffle_enabled());
        assert_eq!(r.app.state, crate::app::PlaybackState::Playing);
    }
    #[test]
    fn preview_save_cannot_save_other_playlist_and_conflict_preserves_queue() {
        use crate::playlist_manager::Command;
        let tmp = tempfile::tempdir().unwrap();
        let mut r = fixture(tmp.path());
        r.app.append_focused_to_queue();
        r.try_playlist_command(Command::Create("B".into())).unwrap();
        let b = r.app.playlist_binding.clone().unwrap();
        let doc = crate::playlist_store::Document::new(tmp.path(), "A", []);
        let path = r.paths.as_ref().unwrap().playlists.join("A.json");
        crate::playlist_store::save(&path, None, &doc).unwrap();
        r.refresh_playlist_list();
        r.try_playlist_command(Command::Preview("A".into()))
            .unwrap();
        assert!(matches!(
            r.playlist_manager.key(KeyEvent::new(
                crossterm::event::KeyCode::Char('s'),
                crossterm::event::KeyModifiers::NONE
            )),
            Command::None
        ));
        assert_eq!(std::fs::read(&b.path).unwrap(), b.revision);
        r.app.append_focused_to_queue();
        std::fs::write(&b.path, b"external edit").unwrap();
        let queue = r.playlist_queue();
        assert!(r.try_playlist_command(Command::Save).is_err());
        assert_eq!(r.playlist_queue(), queue);
        assert_eq!(std::fs::read(&b.path).unwrap(), b"external edit");
    }
    #[test]
    fn filtered_shuffle_empty_view_is_non_destructive_and_dynamic_hints_follow_keys() {
        use crate::playlist_manager::Operation;
        let tmp = tempfile::tempdir().unwrap();
        let mut r = fixture(tmp.path());
        r.app.append_focused_to_queue();
        let queue = r.playlist_queue();
        r.app.dispatch(Action::SetFilter("absent".into()));
        assert!(r.request_operation(Operation::Shuffle, false).is_err());
        assert_eq!(r.playlist_queue(), queue);
        let config = std::collections::BTreeMap::from([
            ("activate".into(), vec!["x".into()]),
            ("queue_append".into(), vec!["v".into()]),
        ]);
        r.keymap = KeyMap::from_config(&config).0;
        let view = r.view();
        assert!(view.hint.contains("x Play"));
        assert!(view.empty_queue_hint.contains("v"));
    }
    #[test]
    fn async_load_does_not_replace_changed_queue_without_new_confirmation() {
        use crate::playlist_manager::Command;
        let tmp = tempfile::tempdir().unwrap();
        let mut r = fixture(tmp.path());
        r.app.append_focused_to_queue();
        r.try_playlist_command(Command::Create("A".into())).unwrap();
        let id = r
            .app
            .playlist_binding
            .as_ref()
            .unwrap()
            .path
            .file_stem()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        r.try_playlist_command(Command::Load(id)).unwrap();
        assert!(r.playlist_load_pending.is_some());
        r.app.append_focused_to_queue();
        let before = r.playlist_queue();
        let deadline = Instant::now() + Duration::from_secs(2);
        while r.playlist_load_pending.is_some() {
            r.poll_playlist_resolver();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(r.playlist_manager.pending.is_some());
        assert_eq!(r.playlist_queue(), before);
    }
}
