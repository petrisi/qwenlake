//! Code-aware tokenizer: keeps compound identifiers whole *and* emits their parts.
//!
//! `docker-compose.yml` → `docker-compose.yml`, `docker`, `compose`, `yml`
//! `parseHttpRequest`   → `parsehttprequest`, `parse`, `http`, `request`
//! `--no-cache`         → `no-cache`, `no`, `cache`

use tantivy::tokenizer::{Token, TokenStream, Tokenizer};

#[derive(Clone, Default)]
pub struct CodeTokenizer;

pub struct VecTokenStream {
    tokens: Vec<Token>,
    idx: usize,
}

impl TokenStream for VecTokenStream {
    fn advance(&mut self) -> bool {
        if self.idx < self.tokens.len() {
            self.idx += 1;
            true
        } else {
            false
        }
    }
    fn token(&self) -> &Token {
        &self.tokens[self.idx - 1]
    }
    fn token_mut(&mut self) -> &mut Token {
        &mut self.tokens[self.idx - 1]
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | ':' | '@' | '+' | '#')
}

fn is_sep(c: char) -> bool {
    matches!(c, '_' | '-' | '.' | '/' | ':' | '@' | '+' | '#')
}

/// Split an identifier into parts on separators, camelCase and letter↔digit boundaries.
pub fn parts(word: &str) -> Vec<(usize, String)> {
    let mut out = vec![];
    let chars: Vec<(usize, char)> = word.char_indices().collect();
    let mut start: Option<usize> = None;
    for i in 0..chars.len() {
        let (bi, c) = chars[i];
        if is_sep(c) {
            if let Some(s) = start.take() {
                out.push((s, word[s..bi].to_lowercase()));
            }
            continue;
        }
        if let Some(s) = start {
            let prev = chars[i - 1].1;
            let boundary = (prev.is_lowercase() && c.is_uppercase())
                || (prev.is_alphabetic() && c.is_numeric())
                || (prev.is_numeric() && c.is_alphabetic())
                // "HTTPRequest": split before the last capital of a run
                || (prev.is_uppercase() && c.is_uppercase() && chars.get(i + 1).is_some_and(|n| n.1.is_lowercase()));
            if boundary {
                out.push((s, word[s..bi].to_lowercase()));
                start = Some(bi);
            }
        } else {
            start = Some(bi);
        }
    }
    if let Some(s) = start {
        out.push((s, word[s..].to_lowercase()));
    }
    out
}

pub fn tokenize(text: &str) -> Vec<Token> {
    let mut tokens = vec![];
    let mut position = 0;
    let mut it = text.char_indices().peekable();
    while let Some((start, c)) = it.next() {
        if !is_word(c) {
            continue;
        }
        let mut end = start + c.len_utf8();
        while let Some(&(i, c2)) = it.peek() {
            if is_word(c2) {
                end = i + c2.len_utf8();
                it.next();
            } else {
                break;
            }
        }
        // Trim separators at the edges ("--flag", "path/", "end.").
        let raw = &text[start..end];
        let lead = raw.len() - raw.trim_start_matches(is_sep).len();
        let word = raw.trim_matches(is_sep);
        if word.is_empty() {
            continue;
        }
        let wstart = start + lead;
        let ps = parts(word);
        let whole = word.to_lowercase();
        let push = |tokens: &mut Vec<Token>, from: usize, to: usize, t: String| {
            if t.chars().count() <= 64 {
                tokens.push(Token { offset_from: from, offset_to: to, position, text: t, position_length: 1 });
            }
        };
        push(&mut tokens, wstart, wstart + word.len(), whole.clone());
        if ps.len() > 1 {
            for (i, (off, p)) in ps.iter().enumerate() {
                if p != &whole {
                    let to = ps.get(i + 1).map(|n| n.0).unwrap_or(word.len());
                    push(&mut tokens, wstart + off, wstart + to, p.clone());
                }
            }
        }
        position += 1;
    }
    tokens
}

impl Tokenizer for CodeTokenizer {
    type TokenStream<'a> = VecTokenStream;
    fn token_stream<'a>(&'a mut self, text: &'a str) -> VecTokenStream {
        VecTokenStream { tokens: tokenize(text), idx: 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(s: &str) -> Vec<String> {
        tokenize(s).into_iter().map(|t| t.text).collect()
    }

    #[test]
    fn compound_identifiers() {
        assert_eq!(texts("docker-compose.yml"), vec!["docker-compose.yml", "docker", "compose", "yml"]);
        assert_eq!(texts("parseHTTPRequest"), vec!["parsehttprequest", "parse", "http", "request"]);
        assert_eq!(texts("--no-cache"), vec!["no-cache", "no", "cache"]);
        assert_eq!(texts("ext4 on /dev/sda1."), vec!["ext4", "ext", "4", "on", "dev/sda1", "dev", "sda", "1"]);
        assert_eq!(texts("Hello, world"), vec!["hello", "world"]);
    }
}
