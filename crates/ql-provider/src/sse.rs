//! Minimal Server-Sent Events parser: feed bytes, get `data:` payloads per event.

#[derive(Default)]
pub struct SseParser {
    buf: Vec<u8>,
    data: Vec<String>,
}

impl SseParser {
    /// Feed a chunk; returns complete event payloads (multi-line `data:` joined with '\n').
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let mut line: Vec<u8> = self.buf.drain(..=pos).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let line = String::from_utf8_lossy(&line);
            if line.is_empty() {
                if !self.data.is_empty() {
                    out.push(self.data.join("\n"));
                    self.data.clear();
                }
            } else if let Some(rest) = line.strip_prefix("data:") {
                self.data.push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
            }
            // event:, id:, retry:, comments (":") are ignored.
        }
        out
    }

    /// Flush a trailing event without a blank line terminator.
    pub fn finish(&mut self) -> Option<String> {
        if !self.buf.is_empty() {
            let rest = std::mem::take(&mut self.buf);
            let mut v = self.push(&rest);
            v.extend(self.push(b"\n"));
        }
        (!self.data.is_empty()).then(|| {
            let s = self.data.join("\n");
            self.data.clear();
            s
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_events_across_chunks() {
        let mut p = SseParser::default();
        assert!(p.push(b"data: {\"a\"").is_empty());
        assert_eq!(p.push(b":1}\n\ndata: [DO"), vec!["{\"a\":1}"]);
        assert_eq!(p.push(b"NE]\r\n\r\n"), vec!["[DONE]"]);
    }

    #[test]
    fn utf8_split_across_chunks() {
        let s = "data: hyvää päivää\n\n".as_bytes();
        let mut p = SseParser::default();
        let (a, b) = s.split_at(12); // splits inside a multibyte char
        assert!(p.push(a).is_empty());
        assert_eq!(p.push(b), vec!["hyvää päivää"]);
    }

    #[test]
    fn multiline_data_and_comments() {
        let mut p = SseParser::default();
        assert_eq!(p.push(b": ping\ndata: a\ndata: b\n\n"), vec!["a\nb"]);
    }
}
