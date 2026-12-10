use std::collections::{BTreeMap, HashMap, HashSet};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::action::{Action, Panel, Visibility};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum InputContext {
    Normal,
    Filter,
    Overlay,
    SortPicker,
    Palette,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct KeyChord {
    code: KeyCode,
    modifiers: KeyModifiers,
}

pub struct KeyMap {
    bindings: HashMap<(InputContext, KeyChord), Action>,
}

impl KeyMap {
    pub fn from_config(config: &BTreeMap<String, Vec<String>>) -> (Self, Vec<String>) {
        let defaults = normal_defaults();
        let mut warnings = Vec::new();
        let mut selected = defaults
            .iter()
            .map(|(name, action, chords)| BindingChoice {
                name: name.clone(),
                action: action.clone(),
                defaults: chords.clone(),
                chords: chords.clone(),
                customized: false,
            })
            .collect::<Vec<_>>();
        for (name, values) in config {
            let Some((_, action, _)) = defaults.iter().find(|(candidate, _, _)| candidate == name)
            else {
                warnings.push(format!("unknown key action `{name}`"));
                continue;
            };
            let parsed = values
                .iter()
                .map(|value| parse_chord(value))
                .collect::<Result<Vec<_>, _>>();
            match parsed {
                Ok(chords) if !chords.is_empty() => {
                    if let Some(entry) = selected.iter_mut().find(|entry| entry.name == *name) {
                        entry.action = action.clone();
                        entry.chords = chords
                            .into_iter()
                            .collect::<HashSet<_>>()
                            .into_iter()
                            .collect();
                        entry.customized = true;
                    }
                }
                Ok(_) => warnings.push(format!(
                    "keys.{name}: at least one binding is required; using default"
                )),
                Err(error) => warnings.push(format!("keys.{name}: {error}; using default")),
            }
        }
        loop {
            let mut owners: HashMap<KeyChord, Vec<usize>> = HashMap::new();
            for (index, choice) in selected.iter().enumerate() {
                for chord in &choice.chords {
                    owners.entry(chord.clone()).or_default().push(index);
                }
            }
            let mut rollback = HashSet::new();
            for (chord, owners) in owners.into_iter().filter(|(_, owners)| owners.len() > 1) {
                for index in owners {
                    if selected[index].customized && rollback.insert(index) {
                        warnings.push(format!(
                            "keys.{}: binding `{}` conflicts in normal context; using default",
                            selected[index].name,
                            format_chord(&chord)
                        ));
                    }
                }
            }
            if rollback.is_empty() {
                break;
            }
            for index in rollback {
                selected[index].chords = selected[index].defaults.clone();
                selected[index].customized = false;
            }
        }
        let mut bindings = contextual_defaults();
        for choice in selected {
            for chord in choice.chords {
                let key = (InputContext::Normal, chord.clone());
                debug_assert!(!bindings.contains_key(&key));
                bindings.insert(key, choice.action.clone());
            }
        }
        debug_assert!(bindings.values().any(|action| *action == Action::Quit));
        (Self { bindings }, warnings)
    }

    pub fn label(&self, context: InputContext, action: &Action) -> String {
        let mut keys = self
            .bindings
            .iter()
            .filter(|((ctx, _), a)| *ctx == context && *a == action)
            .map(|((_, k), _)| display_chord(k))
            .collect::<Vec<_>>();
        keys.sort_by_key(|s| (s.len(), s.clone()));
        keys.dedup();
        keys.into_iter().next().unwrap_or_else(|| "unbound".into())
    }
    pub fn help(&self) -> String {
        let mut lines = vec![
            "Enter plays without changing Queue; only Add appends.".into(),
            "Unqueued tracks play once. Next returns to Queue; single EOF stops.".into(),
            "Loading replaces Queue and stops playback after confirmation when unsaved.".into(),
            "Dialogs: Esc Back/Cancel. Text fields accept q; Ctrl+C quits everywhere.".into(),
            String::new(),
        ];
        for (name, action, _) in normal_defaults() {
            let key = self.label(InputContext::Normal, &action);
            if key != "unbound" {
                lines.push(format!("{key:<12} {}", name.replace('_', " ")));
            }
        }
        lines.push(
            "Free listening: :queue shuffle-tracks replaces Queue with visible Tracks.".into(),
        );
        lines.push("Queue save: :queue save or :queue save-as NAME. Filter: use the Clear filter binding shown in Tracks.".into());
        lines.join("\n")
    }

    pub fn action(&self, context: InputContext, event: KeyEvent) -> Option<Action> {
        if event.code == KeyCode::Char('c') && event.modifiers.contains(KeyModifiers::CONTROL) {
            return Some(Action::Quit);
        }
        let chord = KeyChord {
            code: event.code,
            modifiers: normalized_modifiers(event.modifiers),
        };
        self.bindings.get(&(context, chord)).cloned().or_else(|| {
            matches!(context, InputContext::Filter | InputContext::Palette)
                .then(|| match event.code {
                    KeyCode::Char(character)
                        if !event
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                    {
                        Some(if context == InputContext::Palette {
                            Action::PaletteInput(character)
                        } else {
                            Action::FilterInput(character)
                        })
                    }
                    _ => None,
                })
                .flatten()
        })
    }
}

struct BindingChoice {
    name: String,
    action: Action,
    defaults: Vec<KeyChord>,
    chords: Vec<KeyChord>,
    customized: bool,
}

fn normal_defaults() -> Vec<(String, Action, Vec<KeyChord>)> {
    use Action::*;
    [
        ("quit", Quit, &["q", "ctrl+c"] as &[_]),
        ("next_track", Next, &["n"]),
        ("previous_track", Previous, &["p"]),
        ("volume_up", ChangeVolume(5), &["+", "="]),
        ("volume_down", ChangeVolume(-5), &["-"]),
        ("move_down", SelectNext, &["j", "down"]),
        ("move_up", SelectPrevious, &["k", "up"]),
        ("focus_next", FocusNext, &["tab"]),
        ("focus_previous", FocusPrevious, &["backtab"]),
        ("activate", ActivateFocused, &["enter"]),
        ("toggle_pause", TogglePause, &["space"]),
        ("seek_back", Seek(-5), &["h"]),
        ("seek_forward", Seek(5), &["l"]),
        ("filter", StartFilter, &["/"]),
        ("clear_filter", ClearFilter, &["ctrl+l"]),
        ("playlists", OpenPlaylists, &["P"]),
        ("palette", OpenPalette, &[":"]),
        ("sort", OpenSort, &["s"]),
        ("reverse_sort", ToggleSortDirection, &["S"]),
        ("queue_append", AppendQueue, &["a"]),
        ("queue_remove", RemoveQueue, &["d"]),
        ("queue_down", MoveQueue(1), &["J"]),
        ("queue_up", MoveQueue(-1), &["K"]),
        ("shuffle", ToggleShuffle, &["z"]),
        ("repeat", CycleRepeat, &["c"]),
        ("rescan", Rescan { all: false }, &["r"]),
        ("rescan_all", Rescan { all: true }, &["R"]),
        ("help", ToggleHelp, &["?"]),
        ("warnings", ToggleWarnings, &["w"]),
        (
            "toggle_folders",
            SetPanelVisibility(Panel::Folders, Visibility::Toggle),
            &[],
        ),
        (
            "toggle_cava",
            SetPanelVisibility(Panel::Cava, Visibility::Toggle),
            &[],
        ),
        (
            "toggle_queue",
            SetPanelVisibility(Panel::Queue, Visibility::Toggle),
            &[],
        ),
    ]
    .into_iter()
    .map(|(name, action, keys)| {
        (
            name.to_owned(),
            action,
            keys.iter().map(|key| parse_chord(key).unwrap()).collect(),
        )
    })
    .collect()
}

fn contextual_defaults() -> HashMap<(InputContext, KeyChord), Action> {
    let mut result = HashMap::new();
    let bindings = [
        (InputContext::Filter, "ctrl+c", Action::Quit),
        (InputContext::Palette, "ctrl+c", Action::Quit),
        (InputContext::Overlay, "ctrl+c", Action::Quit),
        (InputContext::SortPicker, "ctrl+c", Action::Quit),
        (InputContext::Filter, "esc", Action::Cancel),
        (InputContext::Filter, "ctrl+l", Action::ClearFilter),
        (InputContext::Filter, "enter", Action::Accept),
        (InputContext::Filter, "backspace", Action::Backspace),
        (InputContext::Overlay, "esc", Action::Cancel),
        (InputContext::Overlay, "?", Action::ToggleHelp),
        (InputContext::Overlay, "w", Action::ToggleWarnings),
        (InputContext::Overlay, "j", Action::SelectNext),
        (InputContext::Overlay, "down", Action::SelectNext),
        (InputContext::Overlay, "k", Action::SelectPrevious),
        (InputContext::Overlay, "up", Action::SelectPrevious),
        (InputContext::SortPicker, "esc", Action::Cancel),
        (InputContext::SortPicker, "enter", Action::Accept),
        (InputContext::SortPicker, "j", Action::SelectNext),
        (InputContext::SortPicker, "down", Action::SelectNext),
        (InputContext::SortPicker, "k", Action::SelectPrevious),
        (InputContext::SortPicker, "up", Action::SelectPrevious),
        (InputContext::Palette, "esc", Action::Cancel),
        (InputContext::Palette, "enter", Action::Accept),
        (InputContext::Palette, "backspace", Action::Backspace),
        (InputContext::Palette, "tab", Action::CompletePalette),
        (InputContext::Palette, "down", Action::SelectNext),
        (InputContext::Palette, "up", Action::SelectPrevious),
    ];
    for (context, chord, action) in bindings {
        result.insert((context, parse_chord(chord).unwrap()), action);
    }
    result
}

fn parse_chord(value: &str) -> Result<KeyChord, String> {
    let mut modifiers = KeyModifiers::NONE;
    let mut key = value;
    for prefix in ["ctrl+", "alt+", "shift+"] {
        if let Some(rest) = key.strip_prefix(prefix) {
            key = rest;
            modifiers |= match prefix {
                "ctrl+" => KeyModifiers::CONTROL,
                "alt+" => KeyModifiers::ALT,
                _ => KeyModifiers::SHIFT,
            };
        }
    }
    let code = match key {
        "enter" => KeyCode::Enter,
        "esc" => KeyCode::Esc,
        "tab" => KeyCode::Tab,
        "backtab" => KeyCode::BackTab,
        "backspace" => KeyCode::Backspace,
        "space" => KeyCode::Char(' '),
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        value if value.chars().count() == 1 => KeyCode::Char(value.chars().next().unwrap()),
        _ => return Err(format!("invalid binding `{value}`")),
    };
    if matches!(code, KeyCode::BackTab) {
        modifiers |= KeyModifiers::SHIFT;
    }
    if let KeyCode::Char(character) = code
        && character.is_ascii_uppercase()
    {
        modifiers |= KeyModifiers::SHIFT;
    }
    Ok(KeyChord { code, modifiers })
}

fn normalized_modifiers(modifiers: KeyModifiers) -> KeyModifiers {
    modifiers
}

fn display_chord(chord: &KeyChord) -> String {
    let key = match chord.code {
        KeyCode::Char(' ') => "Space".into(),
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Enter => "Enter".into(),
        KeyCode::Esc => "Esc".into(),
        KeyCode::Tab => "Tab".into(),
        KeyCode::BackTab => "Shift+Tab".into(),
        KeyCode::Up => "↑".into(),
        KeyCode::Down => "↓".into(),
        other => format!("{other:?}"),
    };
    let mut prefix = String::new();
    if chord.modifiers.contains(KeyModifiers::CONTROL) {
        prefix.push_str("Ctrl+");
    }
    if chord.modifiers.contains(KeyModifiers::ALT) {
        prefix.push_str("Alt+");
    }
    format!("{prefix}{key}")
}

fn format_chord(chord: &KeyChord) -> String {
    format!("{:?}+{:?}", chord.modifiers, chord.code)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_binding_falls_back_without_discarding_other_custom_bindings() {
        let config = BTreeMap::from([
            ("quit".into(), vec!["invalid-key".into()]),
            ("next_track".into(), vec!["ctrl+n".into()]),
        ]);
        let (map, warnings) = KeyMap::from_config(&config);
        assert_eq!(
            map.action(
                InputContext::Normal,
                KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)
            ),
            Some(Action::Quit)
        );
        assert_eq!(
            map.action(
                InputContext::Normal,
                KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL)
            ),
            Some(Action::Next)
        );
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn panel_toggles_can_be_bound_without_default_keys() {
        let config = BTreeMap::from([("toggle_cava".into(), vec!["v".into()])]);
        let (map, warnings) = KeyMap::from_config(&config);
        assert!(warnings.is_empty());
        assert_eq!(
            map.action(
                InputContext::Normal,
                KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE)
            ),
            Some(Action::SetPanelVisibility(Panel::Cava, Visibility::Toggle))
        );
    }

    #[test]
    fn custom_default_conflict_restores_the_customized_action_default() {
        let (map, warnings) =
            KeyMap::from_config(&BTreeMap::from([("next_track".into(), vec!["q".into()])]));
        assert_eq!(
            map.action(
                InputContext::Normal,
                KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)
            ),
            Some(Action::Quit)
        );
        assert_eq!(
            map.action(
                InputContext::Normal,
                KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE)
            ),
            Some(Action::Next)
        );
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn custom_custom_conflict_restores_both_defaults_and_keeps_quit() {
        let (map, warnings) = KeyMap::from_config(&BTreeMap::from([
            ("next_track".into(), vec!["x".into()]),
            ("previous_track".into(), vec!["x".into()]),
        ]));
        assert_eq!(
            map.action(
                InputContext::Normal,
                KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE)
            ),
            Some(Action::Next)
        );
        assert_eq!(
            map.action(
                InputContext::Normal,
                KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE)
            ),
            Some(Action::Previous)
        );
        assert_eq!(
            map.action(
                InputContext::Normal,
                KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)
            ),
            Some(Action::Quit)
        );
        assert_eq!(warnings.len(), 2);
    }
    #[test]
    fn quit_works_in_overlays_and_control_c_in_editors() {
        let (map, _) = KeyMap::from_config(&BTreeMap::new());
        for context in [
            InputContext::Normal,
            InputContext::Overlay,
            InputContext::SortPicker,
            InputContext::Filter,
            InputContext::Palette,
        ] {
            assert_eq!(
                map.action(
                    context,
                    KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
                ),
                Some(Action::Quit)
            );
        }
        for context in [InputContext::Overlay, InputContext::SortPicker] {
            assert_eq!(
                map.action(
                    context,
                    KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)
                ),
                None
            );
        }
        assert_eq!(
            map.action(
                InputContext::Filter,
                KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)
            ),
            Some(Action::FilterInput('q'))
        );
    }
    #[test]
    fn customized_quit_keeps_overlay_exit_and_editor_text() {
        let (map, warnings) =
            KeyMap::from_config(&BTreeMap::from([("quit".into(), vec!["x".into()])]));
        assert!(warnings.is_empty());
        assert_eq!(
            map.action(
                InputContext::Normal,
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE)
            ),
            Some(Action::Quit)
        );
        for context in [InputContext::Overlay, InputContext::SortPicker] {
            assert_eq!(
                map.action(
                    context,
                    KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)
                ),
                None
            );
        }
        assert_eq!(
            map.action(
                InputContext::Palette,
                KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)
            ),
            Some(Action::PaletteInput('q'))
        );
        assert_eq!(
            map.action(
                InputContext::Normal,
                KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
            ),
            Some(Action::Quit)
        );
    }
}
