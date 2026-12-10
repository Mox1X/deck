use crate::action::{Action, Panel, Visibility};
use crate::app::SortKey;
use crate::queue::RepeatMode;

const COMMANDS: &[&str] = &[
    "play",
    "pause",
    "activate",
    "next",
    "previous",
    "volume",
    "shuffle",
    "repeat",
    "playlist",
    "playlists",
    "quit",
    "rescan",
    "filter",
    "filter-clear",
    "sort",
    "help",
    "queue",
    "panel",
];

pub fn parse(input: &str) -> Result<Action, String> {
    let input = input.trim().strip_prefix(':').unwrap_or(input.trim());
    let mut parts = input.splitn(2, char::is_whitespace);
    let command = parts.next().unwrap_or_default();
    let argument = parts.next().unwrap_or_default().trim();
    match command {
        "play" if argument.is_empty() => Ok(Action::Resume),
        "pause" if argument.is_empty() => Ok(Action::Pause),
        "activate" if argument.is_empty() => Ok(Action::ActivateFocused),
        "next" if argument.is_empty() => Ok(Action::Next),
        "previous" if argument.is_empty() => Ok(Action::Previous),
        "quit" if argument.is_empty() => Ok(Action::Quit),
        "help" if argument.is_empty() => Ok(Action::ToggleHelp),
        "volume" => argument
            .parse::<u8>()
            .ok()
            .filter(|value| *value <= 100)
            .map(Action::SetVolume)
            .ok_or_else(|| "volume expects a value from 0 to 100".to_owned()),
        "shuffle" => match argument {
            "on" => Ok(Action::SetShuffle(true)),
            "off" => Ok(Action::SetShuffle(false)),
            _ => Err("shuffle expects on or off".into()),
        },
        "repeat" => match argument {
            "off" => Ok(Action::SetRepeat(RepeatMode::Off)),
            "track" => Ok(Action::SetRepeat(RepeatMode::Track)),
            "queue" => Ok(Action::SetRepeat(RepeatMode::Queue)),
            _ => Err("repeat expects off, track, or queue".into()),
        },
        "playlists" if argument.is_empty() => Ok(Action::OpenPlaylists),
        "playlist" if !argument.is_empty() => Ok(Action::LoadPlaylist(argument.to_owned())),
        "playlist" => Err("playlist expects a file ID".into()),
        "rescan" => match argument {
            "" => Ok(Action::Rescan { all: false }),
            "all" => Ok(Action::Rescan { all: true }),
            _ => Err("rescan accepts only `all`".into()),
        },
        "filter-clear" if argument.is_empty() => Ok(Action::ClearFilter),
        "filter" if !argument.is_empty() => {
            crate::filter::Filter::parse(argument)?;
            Ok(Action::SetFilter(argument.to_owned()))
        }
        "filter" => Err("filter expects a query".into()),
        "sort" => match argument {
            "path" => Ok(Action::SetSort(SortKey::Path)),
            "artist" => Ok(Action::SetSort(SortKey::Artist)),
            "title" => Ok(Action::SetSort(SortKey::Title)),
            "album" => Ok(Action::SetSort(SortKey::Album)),
            "length" => Ok(Action::SetSort(SortKey::Length)),
            _ => Err("sort expects path, artist, title, album, or length".into()),
        },
        "queue" if argument == "clear" => Ok(Action::ClearQueue),
        "queue" if argument == "shuffle-tracks" => Ok(Action::ShuffleTracks),
        "queue" if argument == "save" => Ok(Action::SaveQueue),
        "queue" if argument.starts_with("save-as ") => {
            Ok(Action::SaveQueueAs(argument[8..].trim().into()))
        }
        "queue" => Err("queue expects clear, shuffle-tracks, save or save-as NAME".into()),
        "panel" => parse_panel(argument),
        "" => Err("enter a command".into()),
        _ if COMMANDS.contains(&command) => Err(format!("unexpected argument for {command}")),
        _ => Err(format!("unknown command: {command}")),
    }
}

pub fn completions(input: &str, playlist_ids: &[String]) -> Vec<String> {
    let input = input.trim_start_matches(':');
    let Some((command, argument)) = input.split_once(char::is_whitespace) else {
        return COMMANDS
            .iter()
            .filter(|name| name.starts_with(input))
            .map(|name| format!(":{name}"))
            .collect();
    };
    let values: &[&str] = match command {
        "shuffle" => &["on", "off"],
        "repeat" => &["off", "track", "queue"],
        "rescan" => &["all"],
        "sort" => &["path", "artist", "title", "album", "length"],
        "queue" => &["clear", "shuffle-tracks", "save", "save-as "],
        "panel" => &[
            "folders on",
            "folders off",
            "folders toggle",
            "cava on",
            "cava off",
            "cava toggle",
            "queue on",
            "queue off",
            "queue toggle",
        ],
        "playlist" => {
            return playlist_ids
                .iter()
                .filter(|value| value.starts_with(argument.trim()))
                .map(|value| format!(":playlist {value}"))
                .collect();
        }
        _ => &[],
    };
    values
        .iter()
        .filter(|value| value.starts_with(argument.trim()))
        .map(|value| format!(":{command} {value}"))
        .collect()
}

fn parse_panel(argument: &str) -> Result<Action, String> {
    let mut parts = argument.split_whitespace();
    let panel = match parts.next() {
        Some("folders") => Panel::Folders,
        Some("cava") => Panel::Cava,
        Some("queue") => Panel::Queue,
        _ => return Err("panel expects folders, cava, or queue".into()),
    };
    let visibility = match parts.next() {
        Some("on") => Visibility::On,
        Some("off") => Visibility::Off,
        Some("toggle") => Visibility::Toggle,
        _ => return Err("panel expects on, off, or toggle".into()),
    };
    if parts.next().is_some() {
        return Err("panel received too many arguments".into());
    }
    Ok(Action::SetPanelVisibility(panel, visibility))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_commands_into_shared_actions() {
        assert_eq!(parse(":play"), Ok(Action::Resume));
        assert_eq!(parse(":pause"), Ok(Action::Pause));
        assert_eq!(parse(":activate"), Ok(Action::ActivateFocused));
        assert_eq!(parse(":volume 50"), Ok(Action::SetVolume(50)));
        assert_eq!(
            parse(":repeat queue"),
            Ok(Action::SetRepeat(RepeatMode::Queue))
        );
        assert_eq!(parse(":queue clear"), Ok(Action::ClearQueue));
        assert_eq!(
            parse(":playlist night-drive"),
            Ok(Action::LoadPlaylist("night-drive".into()))
        );
        assert!(parse(":volume 101").is_err());
    }
    #[test]
    fn completes_command_then_argument() {
        assert!(completions(":vo", &[]).contains(&":volume".to_owned()));
        assert_eq!(
            completions(":shuffle o", &[]),
            [":shuffle on", ":shuffle off"]
        );
        assert_eq!(
            completions(":playlist ni", &["night-drive".into()]),
            [":playlist night-drive"]
        );
        assert!(completions(":panel cava t", &[]).contains(&":panel cava toggle".to_owned()));
    }

    #[test]
    fn parses_panel_visibility_commands() {
        assert_eq!(
            parse(":panel folders off"),
            Ok(Action::SetPanelVisibility(Panel::Folders, Visibility::Off))
        );
        assert_eq!(
            parse(":panel cava toggle"),
            Ok(Action::SetPanelVisibility(Panel::Cava, Visibility::Toggle))
        );
        assert!(parse(":panel tracks off").is_err());
    }
}
