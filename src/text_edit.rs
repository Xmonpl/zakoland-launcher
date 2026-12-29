//! Kursor i zaznaczenie w jednowierszowym polu tekstowym (gpui 0.2.2 nie ma własnego). Pozycje w znakach.

use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caret {
    /// Początek zaznaczenia; równy `at`, gdy nic nie jest zaznaczone.
    pub anchor: usize,
    pub at: usize,
}

impl Caret {
    pub fn all(text: &str) -> Self {
        Self { anchor: 0, at: text.chars().count() }
    }

    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.at)..self.anchor.max(self.at)
    }

    pub fn move_to(&mut self, at: usize, select: bool) {
        self.at = at;
        if !select {
            self.anchor = at;
        }
    }

    /// Wpisuje `new` w miejsce zaznaczenia; całość ma najwyżej `limit` znaków.
    pub fn insert(&mut self, text: &mut String, new: &str, limit: usize) {
        let range = self.range();
        let free = (limit + range.len()).saturating_sub(text.chars().count());
        let new: String = new.chars().take(free).collect();
        let bytes = byte(text, range.start)..byte(text, range.end);
        text.replace_range(bytes, &new);
        self.move_to(range.start + new.chars().count(), false);
    }

    /// Strzałki, Home, End, Backspace i Delete. `jump`: z Cmd/Ctrl od razu na skraj pola.
    pub fn key(&mut self, text: &mut String, key: &str, select: bool, jump: bool) -> bool {
        let len = text.chars().count();
        let range = self.range();
        match key {
            "left" if !range.is_empty() && !select && !jump => self.move_to(range.start, false),
            "right" if !range.is_empty() && !select && !jump => self.move_to(range.end, false),
            "left" => self.move_to(if jump { 0 } else { self.at.saturating_sub(1) }, select),
            "right" => self.move_to(if jump { len } else { (self.at + 1).min(len) }, select),
            "home" => self.move_to(0, select),
            "end" => self.move_to(len, select),
            "backspace" | "delete" => {
                if range.is_empty() {
                    self.anchor = match (key, jump) {
                        ("backspace", true) => 0,
                        ("backspace", false) => self.at.saturating_sub(1),
                        (_, true) => len,
                        _ => (self.at + 1).min(len),
                    };
                }
                self.insert(text, "", usize::MAX - len);
            }
            _ => return false,
        }
        true
    }
}

/// Bajt, od którego zaczyna się znak o numerze `at`.
pub fn byte(text: &str, at: usize) -> usize {
    text.char_indices().nth(at).map_or(text.len(), |(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_replaces_the_selection_and_respects_the_limit() {
        let mut text = "zażółć".to_string();
        let mut caret = Caret::all(&text);
        caret.insert(&mut text, "Kowboj_Joe", 6);
        assert_eq!((text.as_str(), caret), ("Kowboj", Caret { anchor: 6, at: 6 }));
        caret.insert(&mut text, "x", 6);
        assert_eq!(text, "Kowboj");
        caret.move_to(0, false);
        caret.key(&mut text, "right", true, false);
        caret.insert(&mut text, "ł", 6);
        assert_eq!((text.as_str(), caret.at), ("łowboj", 1));
    }

    #[test]
    fn arrows_and_deleting() {
        let mut text = "łódka".to_string();
        let mut caret = Caret { anchor: 5, at: 5 };
        caret.key(&mut text, "left", false, false);
        caret.key(&mut text, "backspace", false, false);
        assert_eq!(text, "łóda");
        caret.key(&mut text, "delete", false, false);
        assert_eq!((text.as_str(), caret), ("łód", Caret { anchor: 3, at: 3 }));
        caret.key(&mut text, "delete", false, false);
        caret.key(&mut text, "home", true, false);
        assert_eq!(caret.range(), 0..3);
        caret.key(&mut text, "right", false, false);
        assert_eq!(caret, Caret { anchor: 3, at: 3 });
        caret.key(&mut text, "left", true, false);
        caret.key(&mut text, "backspace", false, false);
        assert_eq!(text, "łó");
        caret.key(&mut text, "backspace", false, true);
        assert_eq!((text.as_str(), caret), ("", Caret::default()));
    }
}
