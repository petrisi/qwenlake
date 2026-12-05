//! Dense retrieval (brute-force cosine over normalized vectors) and rank fusion.

use std::collections::HashMap;

/// Chunk vectors grouped by parent. Vectors must be L2-normalized.
#[derive(Default)]
pub struct VectorIndex {
    pub dim: usize,
    parents: Vec<String>,
    texts: Vec<String>,
    data: Vec<f32>,
}

#[derive(Debug, Clone)]
pub struct DenseHit {
    pub parent: String,
    pub score: f32,
    /// Text of the best-matching chunk.
    pub text: String,
}

impl VectorIndex {
    pub fn new(dim: usize) -> Self {
        Self { dim, ..Default::default() }
    }

    pub fn push(&mut self, parent: &str, text: &str, v: &[f32]) {
        if v.len() == self.dim {
            self.parents.push(parent.to_string());
            self.texts.push(text.to_string());
            self.data.extend_from_slice(v);
        }
    }

    pub fn len(&self) -> usize {
        self.parents.len()
    }

    pub fn is_empty(&self) -> bool {
        self.parents.is_empty()
    }

    /// Best chunk per parent, top `limit` parents by cosine similarity.
    pub fn search(&self, q: &[f32], limit: usize) -> Vec<DenseHit> {
        let mut best: HashMap<&str, (f32, usize)> = HashMap::new();
        for (i, row) in self.data.chunks_exact(self.dim).enumerate() {
            let s: f32 = row.iter().zip(q).map(|(a, b)| a * b).sum();
            let e = best.entry(self.parents[i].as_str()).or_insert((f32::MIN, i));
            if s > e.0 {
                *e = (s, i);
            }
        }
        let mut v: Vec<DenseHit> = best.into_iter().map(|(p, (s, i))| DenseHit { parent: p.to_string(), score: s, text: self.texts[i].clone() }).collect();
        v.sort_by(|a, b| b.score.total_cmp(&a.score));
        v.truncate(limit);
        v
    }

    /// Best chunk text of `parent` for the query (rerank input).
    pub fn best_text(&self, parent: &str, q: &[f32]) -> Option<&str> {
        self.data
            .chunks_exact(self.dim)
            .enumerate()
            .filter(|(i, _)| self.parents[*i] == parent)
            .map(|(i, row)| (i, row.iter().zip(q).map(|(a, b)| a * b).sum::<f32>()))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| self.texts[i].as_str())
    }
}

/// Reciprocal rank fusion: score(p) = Σ_lists 1 / (k + rank). Returns parents best-first.
pub fn rrf(lists: &[Vec<String>], k: f32) -> Vec<(String, f32)> {
    let w = vec![1.0; lists.len()];
    rrf_weighted(lists, &w, k)
}

/// Weighted RRF: score(p) = Σ_i w_i / (k + rank_i).
pub fn rrf_weighted(lists: &[Vec<String>], weights: &[f32], k: f32) -> Vec<(String, f32)> {
    let mut acc: HashMap<&str, f32> = HashMap::new();
    for (l, w) in lists.iter().zip(weights) {
        for (rank, p) in l.iter().enumerate() {
            *acc.entry(p.as_str()).or_default() += w / (k + rank as f32 + 1.0);
        }
    }
    let mut v: Vec<(String, f32)> = acc.into_iter().map(|(p, s)| (p.to_string(), s)).collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_and_rrf() {
        let mut ix = VectorIndex::new(2);
        ix.push("a", "a1", &[1.0, 0.0]);
        ix.push("a", "a2", &[0.0, 1.0]);
        ix.push("b", "b1", &[0.7071, 0.7071]);
        let h = ix.search(&[0.0, 1.0], 2);
        assert_eq!((h[0].parent.as_str(), h[0].text.as_str()), ("a", "a2"));
        let f = rrf(&[vec!["x".into(), "y".into()], vec!["y".into(), "z".into()]], 60.0);
        assert_eq!(f[0].0, "y");
    }
}
