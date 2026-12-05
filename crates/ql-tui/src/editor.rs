//! Multi-line input editor with soft wrapping and history.

use unicode_width::UnicodeWidthChar;

#[derive(Default)]
pub struct Editor {
    lines: Vec<Vec<char>>,
    row: usize,
    col: usize,
    history: Vec<String>,
    hist_pos: Option<usize>,
    draft: Option<String>,
}

impl Editor {
    pub fn new() -> Self {
        Self { lines: vec![vec![]], ..Default::default() }
    }

    pub fn text(&self) -> String {
        self.lines.iter().map(|l| l.iter().collect::<String>()).collect::<Vec<_>>().join("\n")
    }

    pub fn is_empty(&self) -> bool {
        self.lines.len() == 1 && self.lines[0].is_empty()
    }

    pub fn set_text(&mut self, t: &str) {
        self.lines = t.split('\n').map(|l| l.chars().collect()).collect();
        if self.lines.is_empty() {
            self.lines.push(vec![]);
        }
        self.row = self.lines.len() - 1;
        self.col = self.lines[self.row].len();
    }

    pub fn clear(&mut self) {
        self.set_text("");
        self.hist_pos = None;
        self.draft = None;
    }

    /// Take the text for submission and record it in history.
    pub fn take(&mut self) -> String {
        let t = self.text();
        if !t.trim().is_empty() && self.history.last() != Some(&t) {
            self.history.push(t.clone());
        }
        self.clear();
        t
    }

    pub fn insert_char(&mut self, c: char) {
        if c == '\n' {
            return self.newline();
        }
        let c = if c == '\t' { ' ' } else { c };
        self.lines[self.row].insert(self.col, c);
        self.col += 1;
    }

    pub fn insert_str(&mut self, s: &str) {
        for c in s.replace("\r\n", "\n").replace('\r', "\n").chars() {
            self.insert_char(c);
        }
    }

    pub fn newline(&mut self) {
        let rest = self.lines[self.row].split_off(self.col);
        self.lines.insert(self.row + 1, rest);
        self.row += 1;
        self.col = 0;
    }

    pub fn backspace(&mut self) {
        if self.col > 0 {
            self.col -= 1;
            self.lines[self.row].remove(self.col);
        } else if self.row > 0 {
            let cur = self.lines.remove(self.row);
            self.row -= 1;
            self.col = self.lines[self.row].len();
            self.lines[self.row].extend(cur);
        }
    }

    pub fn delete(&mut self) {
        if self.col < self.lines[self.row].len() {
            self.lines[self.row].remove(self.col);
        } else if self.row + 1 < self.lines.len() {
            let next = self.lines.remove(self.row + 1);
            self.lines[self.row].extend(next);
        }
    }

    pub fn delete_word_back(&mut self) {
        while self.col > 0 && self.lines[self.row][self.col - 1] == ' ' {
            self.backspace();
        }
        while self.col > 0 && self.lines[self.row][self.col - 1] != ' ' {
            self.backspace();
        }
    }

    pub fn kill_to_start(&mut self) {
        self.lines[self.row].drain(..self.col);
        self.col = 0;
    }

    pub fn left(&mut self) {
        if self.col > 0 {
            self.col -= 1;
        } else if self.row > 0 {
            self.row -= 1;
            self.col = self.lines[self.row].len();
        }
    }
    pub fn right(&mut self) {
        if self.col < self.lines[self.row].len() {
            self.col += 1;
        } else if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = 0;
        }
    }
    pub fn word_left(&mut self) {
        self.left();
        while self.col > 0 && self.lines[self.row][self.col - 1] != ' ' {
            self.col -= 1;
        }
    }
    pub fn word_right(&mut self) {
        self.right();
        let l = &self.lines[self.row];
        while self.col < l.len() && l[self.col] != ' ' {
            self.col += 1;
        }
    }
    pub fn home(&mut self) {
        self.col = 0;
    }
    pub fn end(&mut self) {
        self.col = self.lines[self.row].len();
    }
    pub fn char_before_cursor(&self) -> Option<char> {
        self.col.checked_sub(1).map(|c| self.lines[self.row][c])
    }
    pub fn on_first_row(&self) -> bool {
        self.row == 0
    }
    pub fn on_last_row(&self) -> bool {
        self.row + 1 == self.lines.len()
    }
    pub fn up(&mut self) {
        if self.row > 0 {
            self.row -= 1;
            self.col = self.col.min(self.lines[self.row].len());
        }
    }
    pub fn down(&mut self) {
        if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = self.col.min(self.lines[self.row].len());
        }
    }

    pub fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let pos = match self.hist_pos {
            None => {
                self.draft = Some(self.text());
                self.history.len() - 1
            }
            Some(0) => 0,
            Some(p) => p - 1,
        };
        self.hist_pos = Some(pos);
        let t = self.history[pos].clone();
        self.set_text(&t);
    }

    pub fn history_next(&mut self) {
        let Some(p) = self.hist_pos else { return };
        if p + 1 < self.history.len() {
            self.hist_pos = Some(p + 1);
            let t = self.history[p + 1].clone();
            self.set_text(&t);
        } else {
            self.hist_pos = None;
            let d = self.draft.take().unwrap_or_default();
            self.set_text(&d);
        }
    }

    /// Soft-wrap to `width` columns. Returns visual lines and the cursor's (row, col).
    pub fn layout(&self, width: usize) -> (Vec<String>, (usize, usize)) {
        let width = width.max(2);
        let mut out = vec![];
        let mut cursor = (0, 0);
        for (r, line) in self.lines.iter().enumerate() {
            let mut cur = String::new();
            let mut w = 0;
            for (c, ch) in line.iter().enumerate() {
                let cw = ch.width().unwrap_or(0);
                if w + cw > width {
                    out.push(std::mem::take(&mut cur));
                    w = 0;
                }
                if r == self.row && c == self.col {
                    cursor = (out.len(), w);
                }
                cur.push(*ch);
                w += cw;
            }
            if r == self.row && self.col == line.len() {
                if w >= width {
                    out.push(std::mem::take(&mut cur));
                    w = 0;
                }
                cursor = (out.len(), w);
            }
            out.push(cur);
        }
        (out, cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_and_wrap() {
        let mut e = Editor::new();
        e.insert_str("hello\nworld");
        assert_eq!(e.text(), "hello\nworld");
        e.backspace();
        e.home();
        e.backspace(); // joins lines
        assert_eq!(e.text(), "helloworl");
        let (lines, cur) = e.layout(4);
        assert_eq!(lines, vec!["hell", "owor", "l"]);
        assert_eq!(cur, (1, 1));
    }

    #[test]
    fn history_roundtrip() {
        let mut e = Editor::new();
        e.insert_str("one");
        e.take();
        e.insert_str("two");
        e.take();
        e.insert_str("draft");
        e.history_prev();
        assert_eq!(e.text(), "two");
        e.history_prev();
        assert_eq!(e.text(), "one");
        e.history_next();
        e.history_next();
        assert_eq!(e.text(), "draft");
    }
}
