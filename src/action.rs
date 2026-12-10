use crate::app::SortKey;
use crate::queue::RepeatMode;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Panel {
    Folders,
    Cava,
    Queue,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Visibility {
    On,
    Off,
    Toggle,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    ActivateFocused,
    Resume,
    Pause,
    TogglePause,
    Next,
    Previous,
    SetVolume(u8),
    ChangeVolume(i8),
    SetShuffle(bool),
    ToggleShuffle,
    SetRepeat(RepeatMode),
    CycleRepeat,
    LoadPlaylist(String),
    OpenPlaylists,
    SelectNext,
    SelectPrevious,
    FocusNext,
    FocusPrevious,
    Seek(i8),
    StartFilter,
    SetFilter(String),
    FilterInput(char),
    Backspace,
    Accept,
    Cancel,
    OpenSort,
    OpenPalette,
    PaletteInput(char),
    CompletePalette,
    ClearQueue,
    ClearQueueConfirmed,
    ShuffleTracks,
    SaveQueue,
    SaveQueueAs(String),
    ClearFilter,
    SetSort(SortKey),
    ToggleSortDirection,
    AppendQueue,
    RemoveQueue,
    MoveQueue(i8),
    ToggleHelp,
    ToggleWarnings,
    SetPanelVisibility(Panel, Visibility),
    Rescan { all: bool },
    Quit,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AppEffect {
    None,
    Rescan { all: bool },
    LoadPlaylist(String),
    OpenPlaylists,
    ClearQueue,
    ShuffleTracks,
    SaveQueue,
    SaveQueueAs(String),
}
