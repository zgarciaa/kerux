//! The open tabs: which there are, which one is active, and which one takes
//! over when it closes. There is always at least one.

/// A list of tabs that is never empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tabs<T> {
    items: Vec<T>,
    active: usize,
}

impl<T> Tabs<T> {
    pub fn new(first: T) -> Self {
        Tabs {
            items: vec![first],
            active: 0,
        }
    }

    /// The tabs of an earlier run, or `None` when there were none.
    pub fn restore(items: Vec<T>, active: usize) -> Option<Self> {
        let last = items.len().checked_sub(1)?;
        Some(Tabs {
            items,
            active: active.min(last),
        })
    }

    /// Adds a tab at the end and makes it the active one.
    pub fn open(&mut self, item: T) {
        self.items.push(item);
        self.active = self.items.len() - 1;
    }

    /// Closes the tab at `index` and returns it. The active tab stays
    /// active; if it is the one that closes, the tab after it takes over, or
    /// the one before it at the end. The last tab left is replaced by
    /// `blank()`.
    pub fn close(&mut self, index: usize, blank: impl FnOnce() -> T) -> Option<T> {
        if index >= self.items.len() {
            return None;
        }
        if self.items.len() == 1 {
            return Some(std::mem::replace(&mut self.items[0], blank()));
        }
        let closed = self.items.remove(index);
        if index < self.active || self.active == self.items.len() {
            self.active -= 1;
        }
        Some(closed)
    }

    /// Makes the tab at `index` active. Returns whether there is one.
    pub fn activate(&mut self, index: usize) -> bool {
        let exists = index < self.items.len();
        if exists {
            self.active = index;
        }
        exists
    }

    pub fn active(&self) -> &T {
        &self.items[self.active]
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn items(&self) -> &[T] {
        &self.items
    }
}

/// What a tab shows for an unsaved request: its URL without scheme,
/// credentials, query or fragment. Empty when there is nothing to show.
pub fn draft_title(url: &str) -> String {
    let url = crate::app::without_userinfo(url.trim());
    let end = url.find(['?', '#']).unwrap_or(url.len());
    let url = &url[..end];
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.trim_end_matches('/').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs(items: &[char], active: usize) -> Tabs<char> {
        Tabs::restore(items.to_vec(), active).unwrap()
    }

    #[test]
    fn a_new_tab_goes_last_and_is_active() {
        let mut tabs = tabs(&['a', 'b'], 0);
        tabs.open('c');
        assert_eq!(tabs.items(), ['a', 'b', 'c']);
        assert_eq!(*tabs.active(), 'c');
    }

    #[test]
    fn closing_picks_the_next_active_tab() {
        for (active, close, left) in [
            (1, 1, 'c'), // the active one: the next
            (2, 2, 'b'), // the active one, at the end: the previous
            (2, 0, 'c'), // one before it
            (0, 2, 'a'), // one after it
        ] {
            let mut tabs = tabs(&['a', 'b', 'c'], active);
            assert_eq!(
                tabs.close(close, || unreachable!()),
                Some(['a', 'b', 'c'][close])
            );
            assert_eq!(*tabs.active(), left, "active {active}, closed {close}");
        }
    }

    #[test]
    fn the_last_tab_is_replaced() {
        let mut tabs = Tabs::new('a');
        assert_eq!(tabs.close(0, || 'z'), Some('a'));
        assert_eq!(tabs.items(), ['z']);
        assert_eq!(tabs.active_index(), 0);
        assert_eq!(tabs.close(5, || unreachable!()), None);
    }

    #[test]
    fn activating_and_restoring_stay_in_range() {
        let mut tabs = tabs(&['a', 'b'], 9);
        assert_eq!(*tabs.active(), 'b');
        assert!(tabs.activate(0));
        assert!(!tabs.activate(2));
        assert_eq!(*tabs.active(), 'a');
        assert_eq!(Tabs::<char>::restore(Vec::new(), 0), None);
    }

    #[test]
    fn titles_of_drafts() {
        for (url, title) in [
            ("", ""),
            (
                " https://ana:pw@api.example.com/users/?page=2",
                "api.example.com/users",
            ),
            ("{{base}}/users#top", "{{base}}/users"),
            ("localhost:8787?next=http://x", "localhost:8787"),
            ("https://", ""),
        ] {
            assert_eq!(draft_title(url), title, "{url}");
        }
    }
}
