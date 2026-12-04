//! Pop-up menus: the command palette (Ctrl+P, fuzzy) and the right-click
//! menu for a row. Both are lists of actions; the app runs the chosen one.

use ratatui::layout::Rect;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Run as if this key were pressed.
    Key(char),
    /// Play / open the row at this index (as Enter would).
    Activate(usize),
    AddToQueue(String),
    /// Copy an open.spotify.com link for this URI.
    CopyLink(String),
    /// Open search with this query.
    SearchFor(String),
    ToggleNotifications,
    ToggleAlbumArt,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub label: String,
    pub hint: String,
    pub action: Action,
}

impl Item {
    pub fn new(label: impl Into<String>, hint: impl Into<String>, action: Action) -> Self {
        Self { label: label.into(), hint: hint.into(), action }
    }
}

pub struct Menu {
    pub title: String,
    pub items: Vec<Item>,
    /// `Some` for the palette (typed filter), `None` for a context menu.
    pub query: Option<String>,
    /// Indices into `items` that match the query, best first.
    pub shown: Vec<usize>,
    pub sel: usize,
    /// Context menus open at the mouse; the palette is centered.
    pub at: Option<(u16, u16)>,
    /// Screen rows of the shown items (set while drawing).
    pub rows: Rect,
}

impl Menu {
    pub fn palette(items: Vec<Item>) -> Self {
        let mut m = Self { title: "Commands".into(), items, query: Some(String::new()), shown: vec![], sel: 0, at: None, rows: Rect::default() };
        m.refilter();
        m
    }

    pub fn context(title: String, items: Vec<Item>, at: Option<(u16, u16)>) -> Self {
        let shown = (0..items.len()).collect();
        Self { title, items, query: None, shown, sel: 0, at, rows: Rect::default() }
    }

    pub fn refilter(&mut self) {
        let q = self.query.as_deref().unwrap_or("");
        self.shown = if q.is_empty() {
            (0..self.items.len()).collect()
        } else {
            crate::app::fuzzy_rank(q, self.items.iter().enumerate().map(|(i, it)| (i, it.label.as_str())), usize::MAX)
        };
        self.sel = 0;
    }

    pub fn selected(&self) -> Option<&Item> {
        self.shown.get(self.sel).map(|&i| &self.items[i])
    }

    pub fn move_sel(&mut self, d: isize) {
        let n = self.shown.len() as isize;
        if n > 0 {
            self.sel = (self.sel as isize + d).rem_euclid(n) as usize;
        }
    }
}

/// `spotify:track:abc` → `https://open.spotify.com/track/abc`.
pub fn web_link(uri: &str) -> Option<String> {
    let mut parts = uri.split(':');
    (parts.next()? == "spotify").then_some(())?;
    let kind = parts.next()?;
    let id = parts.next()?;
    matches!(kind, "track" | "album" | "artist" | "playlist" | "show" | "episode")
        .then(|| format!("https://open.spotify.com/{kind}/{id}"))
}

/// Every command, for the palette.
pub fn all_commands(notify: bool, art: bool, now_uri: Option<&str>) -> Vec<Item> {
    let k = |l: &str, key: &str, c: char| Item::new(l, key, Action::Key(c));
    let mut v = vec![
        k("Play / pause", "space", ' '),
        k("Next track", "n", 'n'),
        k("Previous track", "p", 'p'),
        k("Restart track", "0", '0'),
        k("Shuffle on/off", "s", 's'),
        k("Repeat: off → all → one", "r", 'r'),
        k("Mute / unmute", "m", 'm'),
        k("Volume up", "+", '+'),
        k("Volume down", "-", '-'),
        k("Lyrics", "y", 'y'),
        k("Search", "/", '/'),
        k("Filter this list", "f", 'f'),
        k("Go to Liked Songs", "1", '1'),
        k("Go to Playlists", "2", '2'),
        k("Go to Albums", "3", '3'),
        k("Go to Artists", "4", '4'),
        k("Go to Podcasts", "5", '5'),
        k("Show/hide Up Next", "u", 'u'),
        k("Next theme", "t", 't'),
        k("Album-art accent on/off", "T", 'T'),
        Item::new(if notify { "Turn notifications off" } else { "Turn notifications on" }, "", Action::ToggleNotifications),
        Item::new(if art { "Hide album art" } else { "Show album art" }, "", Action::ToggleAlbumArt),
        k("Keyboard shortcuts", "?", '?'),
        k("Quit", "q", 'q'),
    ];
    if let Some(uri) = now_uri {
        v.insert(10, Item::new("Copy link to this song", "", Action::CopyLink(uri.to_owned())));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_and_filter() {
        assert_eq!(web_link("spotify:track:abc").as_deref(), Some("https://open.spotify.com/track/abc"));
        assert_eq!(web_link("spotify:user:me:collection"), None);
        let mut m = Menu::palette(all_commands(true, true, None));
        m.query = Some("lyr".into());
        m.refilter();
        assert_eq!(m.selected().unwrap().action, Action::Key('y'));
    }
}
