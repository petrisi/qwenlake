//! Token Plan quota in the status bar, read through the official QwenCloud CLI when it is
//! installed and logged in (`qwencloud usage summary --format json`). Silent otherwise.

use serde_json::Value;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct Quota {
    /// Remaining share 0..=100.
    pub remaining_pct: f64,
    pub reset: Option<String>,
}

impl Quota {
    pub fn label(&self) -> String {
        let reset = self.reset.as_ref().map(|r| format!(" · resets {}", r.get(..10).unwrap_or(r))).unwrap_or_default();
        format!("credits {:.0}% left{reset}", self.remaining_pct)
    }
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim_end_matches('%').parse().ok()))
}

/// Find the Token Plan block and read remaining/total/usedPct/reset (field names vary by command/version).
pub fn parse(v: &Value) -> Option<Quota> {
    fn find(v: &Value, depth: usize) -> Option<&Value> {
        if depth > 4 {
            return None;
        }
        let obj = v.as_object()?;
        for k in ["token_plan", "tokenPlan", "tokenplan"] {
            if let Some(tp) = obj.get(k).filter(|t| t.is_object()) {
                return Some(tp);
            }
        }
        obj.values().find_map(|c| find(c, depth + 1))
    }
    let tp = find(v, 0)?;
    let q = tp.get("quota").filter(|q| q.is_object()).unwrap_or(tp);
    let remaining = ["remainingCredits", "remaining", "remaining_credits"].iter().find_map(|k| q.get(*k).and_then(num));
    let total = ["totalCredits", "total", "total_credits"].iter().find_map(|k| q.get(*k).and_then(num));
    let used = ["usedPct", "used_pct", "usedPercent"].iter().find_map(|k| q.get(*k).and_then(num)).map(|u| if u <= 1.0 { u * 100.0 } else { u });
    let remaining_pct = match (remaining, total, used) {
        (Some(r), Some(t), _) if t > 0.0 => r / t * 100.0,
        (_, _, Some(u)) => 100.0 - u,
        _ => return None,
    };
    let reset = ["resetDate", "reset_date", "resetTime", "nextCycleFlushTime"]
        .iter()
        .find_map(|k| q.get(*k).or_else(|| tp.get(*k)).and_then(|x| x.as_str()).map(String::from))
        .or_else(|| tp.pointer("/period/end").and_then(|x| x.as_str()).map(String::from));
    Some(Quota { remaining_pct: remaining_pct.clamp(0.0, 100.0), reset })
}

/// Run the CLI (20 s timeout). None if it is not installed, not logged in, or the output has no Token Plan.
pub async fn fetch() -> Option<Quota> {
    let out = tokio::time::timeout(
        Duration::from_secs(20),
        tokio::process::Command::new("qwencloud").args(["usage", "summary", "--format", "json"]).stdin(std::process::Stdio::null()).output(),
    )
    .await
    .ok()?
    .ok()?;
    if !out.status.success() {
        return None;
    }
    parse(&serde_json::from_slice(&out.stdout).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_known_shapes() {
        let a = json!({"data": {"token_plan": {"totalCredits": 80000, "remainingCredits": "49600.5", "usedPct": 38, "resetDate": "2027-01-03"}}});
        assert_eq!(parse(&a).unwrap().label(), "credits 62% left · resets 2027-01-03");
        let b = json!({"tokenPlan": {"plan": "standard", "period": {"start": "2026-12-03", "end": "2027-01-03T00:00:00Z"}, "quota": {"remaining": 20000, "total": 80000, "usedPct": 75}}});
        let q = parse(&b).unwrap();
        assert_eq!((q.remaining_pct.round(), q.reset.as_deref()), (25.0, Some("2027-01-03T00:00:00Z")));
        assert_eq!(q.label(), "credits 25% left · resets 2027-01-03");
        assert!(parse(&json!({"payg": {"amount": 3}})).is_none());
    }
}
