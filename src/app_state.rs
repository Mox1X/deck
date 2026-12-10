use crate::browser::SortKey;

#[derive(Debug, Default)]
pub(crate) struct OverlayState {
    pub palette_open: bool,
    pub palette_query: String,
    pub palette_error: Option<String>,
    pub palette_selected: usize,
    pub show_help: bool,
    pub show_warnings: bool,
    pub warning_scroll: u16,
    pub warning_max: u16,
    pub help_scroll: u16,
    pub help_max: u16,
    pub sort_picker: Option<SortKey>,
}
