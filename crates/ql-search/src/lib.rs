//! Hybrid-ready search over sections of documents (skills now; sessions, learnings later).
//! Stage 1 (M2a): BM25 via tantivy with a code-aware, stemmed tokenizer.
//! Dense vectors and reranking plug in at `search` (M2b) without changing callers.

pub mod hybrid;
pub mod tokenizer;

use std::collections::HashMap;
use tantivy::collector::TopDocs;
use tantivy::query::QueryParser;
use tantivy::directory::MmapDirectory;
use tantivy::schema::{Field, IndexRecordOption, STORED, STRING, Schema, TextFieldIndexing, TextOptions, Value};
use tantivy::snippet::SnippetGenerator;
use tantivy::tokenizer::{Language, LowerCaser, Stemmer, StopWordFilter, TextAnalyzer};
use tantivy::{Index, IndexWriter, TantivyDocument, Term, doc};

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
    /// Origin (e.g. file path); all docs of a source can be deleted together.
    pub source: String,
    /// Opaque stored metadata (JSON), returned with hits.
    pub meta: String,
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
    /// Stored metadata of the parent (from its header doc when present).
    pub meta: String,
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
    source: Field,
    meta: Field,
}

pub struct SearchIndex {
    index: Index,
    f: Fields,
    /// Acquired lazily and released on commit, so several processes can share an on-disk index.
    writer: Option<IndexWriter>,
    persistent: bool,
}

/// Bump when the schema or analysis changes; on-disk indexes with another version are rebuilt.
pub const SCHEMA_VERSION: &str = "2";

const ANALYZER: &str = "ql_code";

fn analyzer() -> TextAnalyzer {
    TextAnalyzer::builder(tokenizer::CodeTokenizer)
        .filter(LowerCaser)
        .filter(StopWordFilter::new(Language::English).expect("english stop words"))
        .filter(Stemmer::new(Language::English))
        .build()
}

impl SearchIndex {
    fn schema() -> (Schema, Fields) {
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
            source: sb.add_text_field("source", STRING | STORED),
            meta: sb.add_text_field("meta", STORED),
        };
        (sb.build(), f)
    }

    pub fn in_memory() -> tantivy::Result<Self> {
        let (schema, f) = Self::schema();
        let index = Index::create_in_ram(schema);
        index.tokenizers().register(ANALYZER, analyzer());
        let writer = Some(index.writer(30_000_000)?);
        Ok(Self { index, f, writer, persistent: false })
    }

    /// Open (or create) an on-disk index. Rebuilds from scratch if the schema version changed.
    /// Returns `fresh = true` when the index is new/empty and callers must (re)add everything.
    pub fn open(dir: &std::path::Path) -> tantivy::Result<(Self, bool)> {
        let ver = dir.join("SCHEMA_VERSION");
        let mut fresh = std::fs::read_to_string(&ver).map(|v| v.trim() != SCHEMA_VERSION).unwrap_or(true);
        if fresh && dir.exists() {
            let _ = std::fs::remove_dir_all(dir);
        }
        std::fs::create_dir_all(dir)?;
        let (schema, f) = Self::schema();
        let index = match Index::open_or_create(MmapDirectory::open(dir).map_err(|e| tantivy::TantivyError::SystemError(e.to_string()))?, schema.clone()) {
            Ok(i) => i,
            Err(_) => {
                let _ = std::fs::remove_dir_all(dir);
                std::fs::create_dir_all(dir)?;
                fresh = true;
                Index::open_or_create(MmapDirectory::open(dir).map_err(|e| tantivy::TantivyError::SystemError(e.to_string()))?, schema)?
            }
        };
        let _ = std::fs::write(&ver, SCHEMA_VERSION);
        index.tokenizers().register(ANALYZER, analyzer());
        Ok((Self { index, f, writer: None, persistent: true }, fresh))
    }

    /// Try to take the writer lock (false if another process is writing right now).
    pub fn try_lock(&mut self) -> bool {
        if self.writer.is_none() {
            self.writer = self.index.writer(30_000_000).ok();
        }
        self.writer.is_some()
    }

    fn w(&mut self) -> tantivy::Result<&mut IndexWriter> {
        if self.writer.is_none() {
            self.writer = Some(self.index.writer(30_000_000)?);
        }
        Ok(self.writer.as_mut().unwrap())
    }

    /// Remove all documents that came from `source`.
    pub fn delete_source(&mut self, source: &str) -> tantivy::Result<()> {
        let t = Term::from_field_text(self.f.source, source);
        self.w()?.delete_term(t);
        Ok(())
    }

    pub fn add(&mut self, d: &Doc) -> tantivy::Result<()> {
        let doc = {
            let f = &self.f;
            doc!(
            f.part => if d.header { "head" } else { "body" },
            f.kind => d.kind.clone(),
            f.parent => d.parent.clone(),
            f.title => d.title.clone(),
            f.desc => d.desc.clone(),
            f.tags => d.tags.clone(),
            f.section => d.section.clone(),
            f.body => d.body.clone(),
            f.source => d.source.clone(),
            f.meta => d.meta.clone(),
            )
        };
        self.w()?.add_document(doc)?;
        Ok(())
    }

    pub fn clear(&mut self) -> tantivy::Result<()> {
        self.w()?.delete_all_documents()?;
        Ok(())
    }

    /// Commit pending changes; on-disk indexes release the writer lock afterwards.
    pub fn commit(&mut self) -> tantivy::Result<()> {
        self.w()?.commit()?;
        if self.persistent {
            if let Some(w) = self.writer.take() {
                let _ = w.wait_merging_threads();
            }
        }
        Ok(())
    }

    /// Release the writer lock without committing (pending changes are discarded).
    pub fn unlock(&mut self) {
        self.writer = None;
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
        // A leading '-' would make a word an exclusion ("tail -f" = "tail, NOT f"): drop it, keep
        // hyphens inside words (data-wrangling).
        let cleaned: String = query.chars().map(|c| if c.is_alphanumeric() || " _-./@#".contains(c) { c } else { ' ' }).collect();
        let cleaned: String = cleaned.split_whitespace().map(|w| w.trim_start_matches('-')).collect::<Vec<_>>().join(" ");
        if cleaned.trim().is_empty() {
            return Ok(vec![]);
        }
        let (q, _errors) = qp.parse_query_lenient(&cleaned);
        let top = searcher.search(&q, &TopDocs::with_limit(limit.max(1) * 25).order_by_score())?;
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
            meta: String,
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
            if a.meta.is_empty() || get(f.part) == "head" {
                let m = get(f.meta);
                if !m.is_empty() {
                    a.meta = m;
                }
            }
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
            .map(|(parent, a)| Hit { parent, kind: a.kind, score: a.head + a.best + 0.1 * a.second, section: a.section, snippet: a.snippet, meta: a.meta })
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
    fn command_flags_in_queries_do_not_exclude_documents() {
        let mut ix = SearchIndex::in_memory().unwrap();
        add(&mut ix, "unix", "coreutils", "Unix commands on Windows: tail -f, rm -rf", "Follow a log: tail -f f; delete: rm -rf d");
        add(&mut ix, "logs", "log-analysis", "Read log files", "Count errors in a log file");
        ix.commit().unwrap();
        // "-f" and "-rf" used to be parsed as NOT f / NOT rf, removing the document that has them.
        let h = ix.search("tail -f a log file", None, 3).unwrap();
        assert!(h.iter().any(|x| x.parent == "unix"), "{:?}", h.iter().map(|x| &x.parent).collect::<Vec<_>>());
        assert_eq!(ix.search("rm -rf a folder", None, 3).unwrap()[0].parent, "unix");
        assert_eq!(ix.search("--", None, 3).unwrap().len(), 0);
        // hyphens inside words still work
        assert_eq!(ix.search("log-analysis", None, 3).unwrap()[0].parent, "logs");
    }

    #[test]
    fn persistent_index_and_source_deletion() {
        let dir = std::env::temp_dir().join(format!("ql-ix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        {
            let (mut ix, fresh) = SearchIndex::open(&dir).unwrap();
            assert!(fresh);
            for (src, word) in [("a.jsonl", "alpha"), ("b.jsonl", "bravo")] {
                ix.add(&Doc { header: true, kind: "session".into(), parent: src.into(), title: word.into(), source: src.into(), meta: format!("{{\"w\":\"{word}\"}}"), ..Default::default() }).unwrap();
            }
            ix.commit().unwrap();
        }
        let (mut ix, fresh) = SearchIndex::open(&dir).unwrap();
        assert!(!fresh);
        let h = ix.search("alpha", None, 5).unwrap();
        assert_eq!(h[0].meta, "{\"w\":\"alpha\"}");
        ix.delete_source("a.jsonl").unwrap();
        ix.commit().unwrap();
        assert!(ix.search("alpha", None, 5).unwrap().is_empty());
        assert_eq!(ix.search("bravo", None, 5).unwrap().len(), 1);
        drop(ix);
        let _ = std::fs::remove_dir_all(&dir);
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
