//! Hybrid-ready search over sections of documents (skills now; sessions, learnings later).
//! Stage 1 (M2a): BM25 via tantivy with a code-aware, stemmed tokenizer.
//! Dense vectors and reranking plug in at `search` (M2b) without changing callers.

pub mod tokenizer;

use std::collections::HashMap;
use tantivy::collector::TopDocs;
use tantivy::query::QueryParser;
use tantivy::schema::{Field, IndexRecordOption, STORED, STRING, Schema, TextFieldIndexing, TextOptions, Value};
use tantivy::snippet::SnippetGenerator;
use tantivy::tokenizer::{Language, LowerCaser, Stemmer, StopWordFilter, TextAnalyzer};
use tantivy::{Index, IndexWriter, TantivyDocument, doc};

/// One searchable unit. Per parent: one *header* doc (title, desc, tags) and any number of
/// section docs (section heading + body). A parent's score = header score + best section score.
#[derive(Debug, Clone, Default)]
pub struct Doc {
    pub header: bool,
    pub kind: String,
    pub parent: String,
    pub title: String,
    pub desc: String,
    pub tags: String,
    pub section: String,
    pub body: String,
}

#[derive(Debug, Clone)]
pub struct Hit {
    pub parent: String,
    pub kind: String,
    pub score: f32,
    /// Heading of the best-matching section.
    pub section: String,
    /// Short excerpt around matches; matched terms wrapped in «».
    pub snippet: String,
}

struct Fields {
    part: Field,
    kind: Field,
    parent: Field,
    title: Field,
    desc: Field,
    tags: Field,
    section: Field,
    body: Field,
}

pub struct SearchIndex {
    index: Index,
    f: Fields,
    writer: IndexWriter,
}

const ANALYZER: &str = "ql_code";

fn analyzer() -> TextAnalyzer {
    TextAnalyzer::builder(tokenizer::CodeTokenizer)
        .filter(LowerCaser)
        .filter(StopWordFilter::new(Language::English).expect("english stop words"))
        .filter(Stemmer::new(Language::English))
        .build()
}

impl SearchIndex {
    pub fn in_memory() -> tantivy::Result<Self> {
        let mut sb = Schema::builder();
        let text = TextOptions::default()
            .set_indexing_options(TextFieldIndexing::default().set_tokenizer(ANALYZER).set_index_option(IndexRecordOption::WithFreqsAndPositions))
            .set_stored();
        let f = Fields {
            part: sb.add_text_field("part", STRING | STORED),
            kind: sb.add_text_field("kind", STRING | STORED),
            parent: sb.add_text_field("parent", STRING | STORED),
            title: sb.add_text_field("title", text.clone()),
            desc: sb.add_text_field("desc", text.clone()),
            tags: sb.add_text_field("tags", text.clone()),
            section: sb.add_text_field("section", text.clone()),
            body: sb.add_text_field("body", text),
        };
        let index = Index::create_in_ram(sb.build());
        index.tokenizers().register(ANALYZER, analyzer());
        let writer = index.writer(30_000_000)?;
        Ok(Self { index, f, writer })
    }

    pub fn add(&mut self, d: &Doc) -> tantivy::Result<()> {
        let f = &self.f;
        self.writer.add_document(doc!(
            f.part => if d.header { "head" } else { "body" },
            f.kind => d.kind.clone(),
            f.parent => d.parent.clone(),
            f.title => d.title.clone(),
            f.desc => d.desc.clone(),
            f.tags => d.tags.clone(),
            f.section => d.section.clone(),
            f.body => d.body.clone(),
        ))?;
        Ok(())
    }

    pub fn clear(&mut self) -> tantivy::Result<()> {
        self.writer.delete_all_documents()?;
        Ok(())
    }

    pub fn commit(&mut self) -> tantivy::Result<()> {
        self.writer.commit()?;
        Ok(())
    }

    /// BM25 over title (×4), tags (×3), desc (×2.5), section heading (×1.5) and body (×1).
    /// Per parent: header score + best section score (+10% of the second-best section).
    pub fn search(&self, query: &str, kind: Option<&str>, limit: usize) -> tantivy::Result<Vec<Hit>> {
        let f = &self.f;
        let reader = self.index.reader()?;
        reader.reload()?;
        let searcher = reader.searcher();
        let mut qp = QueryParser::for_index(&self.index, vec![f.title, f.tags, f.desc, f.section, f.body]);
        qp.set_field_boost(f.title, 4.0);
        qp.set_field_boost(f.tags, 3.0);
        qp.set_field_boost(f.desc, 2.5);
        qp.set_field_boost(f.section, 1.5);
        // Free text only: strip query syntax so user input can't produce parse errors or field queries.
        let cleaned: String = query.chars().map(|c| if c.is_alphanumeric() || " _-./@#".contains(c) { c } else { ' ' }).collect();
        if cleaned.trim().is_empty() {
            return Ok(vec![]);
        }
        let (q, _errors) = qp.parse_query_lenient(&cleaned);
        let top = searcher.search(&q, &TopDocs::with_limit(limit.max(1) * 8).order_by_score())?;
        let mut snip = SnippetGenerator::create(&searcher, &*q, f.body)?;
        snip.set_max_num_chars(180);

        #[derive(Default)]
        struct Agg {
            kind: String,
            head: f32,
            best: f32,
            second: f32,
            section: String,
            snippet: String,
        }
        let mut by_parent: HashMap<String, Agg> = HashMap::new();
        for (score, addr) in top {
            let d: TantivyDocument = searcher.doc(addr)?;
            let get = |fl: Field| d.get_first(fl).and_then(|v| v.as_str()).unwrap_or("").to_string();
            let k = get(f.kind);
            if kind.is_some_and(|want| want != k) {
                continue;
            }
            let a = by_parent.entry(get(f.parent)).or_insert_with(|| Agg { kind: k, ..Default::default() });
            if get(f.part) == "head" {
                a.head = a.head.max(score);
            } else if score > a.best {
                a.second = a.best;
                a.best = score;
                let s = snip.snippet_from_doc(&d);
                let mut text = s.fragment().to_string();
                for r in s.highlighted().iter().rev() {
                    if text.is_char_boundary(r.start) && text.is_char_boundary(r.end) {
                        text.insert(r.end, '»');
                        text.insert(r.start, '«');
                    }
                }
                a.section = get(f.section);
                a.snippet = text.replace('\n', " ");
            } else if score > a.second {
                a.second = score;
            }
        }
        let mut hits: Vec<Hit> = by_parent
            .into_iter()
            .map(|(parent, a)| Hit { parent, kind: a.kind, score: a.head + a.best + 0.1 * a.second, section: a.section, snippet: a.snippet })
            .collect();
        hits.sort_by(|a, b| b.score.total_cmp(&a.score));
        hits.truncate(limit);
        Ok(hits)
    }
}

/// Split markdown into (heading, text) sections at `#`/`##`/`###` headings (outside code fences).
pub fn sections(markdown: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![(String::new(), String::new())];
    let mut fence = false;
    for line in markdown.lines() {
        if line.trim_start().starts_with("```") {
            fence = !fence;
        }
        let t = line.trim_start();
        if !fence && t.starts_with('#') && t.trim_start_matches('#').starts_with(' ') && t.chars().take_while(|c| *c == '#').count() <= 3 {
            out.push((t.trim_start_matches('#').trim().to_string(), String::new()));
        } else {
            let last = out.last_mut().unwrap();
            last.1.push_str(line);
            last.1.push('\n');
        }
    }
    out.retain(|(h, b)| !h.is_empty() || !b.trim().is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(ix: &mut SearchIndex, parent: &str, title: &str, desc: &str, body: &str) {
        ix.add(&Doc { header: true, kind: "skill".into(), parent: parent.into(), title: title.into(), desc: desc.into(), ..Default::default() }).unwrap();
        ix.add(&Doc { kind: "skill".into(), parent: parent.into(), body: body.into(), ..Default::default() }).unwrap();
    }

    #[test]
    fn ranks_by_title_and_code_terms() {
        let mut ix = SearchIndex::in_memory().unwrap();
        add(&mut ix, "docker", "docker-compose", "Manage multi-container apps with docker compose", "Run docker compose up -d");
        add(&mut ix, "nfs", "nfs-mounts", "Debug NFS mounts and stale file handles", "Use mount -t nfs4 and check /etc/exports");
        add(&mut ix, "git", "git-rebase", "Interactive rebasing and history cleanup", "git rebase --onto main");
        ix.commit().unwrap();
        let h = ix.search("stale file handle on mount", None, 3).unwrap();
        assert_eq!(h[0].parent, "nfs");
        let h = ix.search("compose", None, 3).unwrap();
        assert_eq!(h[0].parent, "docker");
        let h = ix.search("exports", None, 3).unwrap();
        assert_eq!(h[0].parent, "nfs");
        assert!(h[0].snippet.contains("«exports»"));
        // query syntax is neutralized
        assert!(ix.search("title:(foo AND \"bar", None, 3).is_ok());
    }

    #[test]
    fn aggregates_sections() {
        let mut ix = SearchIndex::in_memory().unwrap();
        for (i, (h, b)) in sections("intro text\n## Install\napt install foo\n## Usage\nfoo --bar\n```\n# not a heading\n```\n").into_iter().enumerate() {
            ix.add(&Doc { kind: "skill".into(), parent: "foo".into(), title: "foo".into(), section: h, body: format!("{b} {i}"), ..Default::default() }).unwrap();
        }
        ix.commit().unwrap();
        let h = ix.search("foo", None, 5).unwrap();
        assert_eq!(h.len(), 1);
        assert_eq!(sections("## A\nx\n```\n# c\n```\n").len(), 1);
    }
}
