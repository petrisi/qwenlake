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
        let reset = self.reset.as_deref().map(|r| format!(" · resets {}", reset_local(r))).unwrap_or_default();
        format!("credits {:.0}% left{reset}", self.remaining_pct)
    }
}

/// `2026-12-08T16:00:00.000Z` → local `12-08 18:00`; date-only strings stay as they are.
fn reset_local(r: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(r) {
        Ok(t) => t.with_timezone(&chrono::Local).format("%m-%d %H:%M").to_string(),
        Err(_) => r.get(..10).unwrap_or(r).to_string(),
    }
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim_end_matches('%').parse().ok()))
}

/// `qwencloud subscription status --format json`: the active individual or team Token Plan.
/// With several limit windows (tiers), the one with the least remaining is shown.
pub fn parse_subscription(v: &Value) -> Option<Quota> {
    for edition in ["individual", "team"] {
        let e = &v[edition];
        if e["status"].as_str() != Some("active") {
            continue;
        }
        let tiers: Vec<(f64, Option<String>)> = e["tiers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| {
                let rem = t.get("remainingPct").and_then(num).or_else(|| t.get("usedPct").and_then(num).map(|u| 100.0 - u))?;
                Some((rem, t["resetAt"].as_str().map(String::from)))
            })
            .collect();
        let pick = tiers.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).or_else(|| {
            let m = &e["monthlyCredits"];
            let rem = m.get("remainingPct").and_then(num).or_else(|| m.get("usedPct").and_then(num).map(|u| 100.0 - u))?;
            Some((rem, m["resetTime"].as_str().map(String::from)))
        });
        if let Some((rem, reset)) = pick {
            return Some(Quota { remaining_pct: rem.clamp(0.0, 100.0), reset });
        }
    }
    None
}

/// `qwencloud usage summary --format json` `token_plan` block (fallback). Only a subscribed plan
/// with real totals counts: an unsubscribed block reports zeros, which must not read as 100% left.
pub fn parse_usage(v: &Value) -> Option<Quota> {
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
    if tp.get("subscribed").and_then(|s| s.as_bool()) == Some(false) {
        return None;
    }
    let q = tp.get("quota").filter(|q| q.is_object()).unwrap_or(tp);
    let remaining = ["remainingCredits", "remaining", "remaining_credits"].iter().find_map(|k| q.get(*k).and_then(num));
    let total = ["totalCredits", "total", "total_credits"].iter().find_map(|k| q.get(*k).and_then(num));
    let used = ["usedPct", "used_pct", "usedPercent"].iter().find_map(|k| q.get(*k).and_then(num)).map(|u| if u <= 1.0 { u * 100.0 } else { u });
    let remaining_pct = match (remaining, total, used) {
        (Some(r), Some(t), _) if t > 0.0 => r / t * 100.0,
        (_, Some(t), _) if t <= 0.0 => return None,
        (_, None, Some(u)) => 100.0 - u,
        _ => return None,
    };
    let reset = ["resetDate", "reset_date", "resetTime", "nextCycleFlushTime"]
        .iter()
        .find_map(|k| q.get(*k).or_else(|| tp.get(*k)).and_then(|x| x.as_str()).map(String::from))
        .or_else(|| tp.pointer("/period/end").and_then(|x| x.as_str()).map(String::from));
    Some(Quota { remaining_pct: remaining_pct.clamp(0.0, 100.0), reset })
}

async fn run_cli(args: &[&str]) -> Option<Value> {
    let out = tokio::time::timeout(
        Duration::from_secs(20),
        tokio::process::Command::new(if cfg!(windows) { "qwencloud.cmd" } else { "qwencloud" }).args(args).stdin(std::process::Stdio::null()).output(),
    )
    .await
    .ok()?
    .ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

/// Read the quota through the CLI (20 s timeout per command). None if it is not installed, not
/// logged in, or no active Token Plan is reported.
pub async fn fetch() -> Option<Quota> {
    if let Some(q) = run_cli(&["subscription", "status", "--format", "json"]).await.as_ref().and_then(parse_subscription) {
        return Some(q);
    }
    run_cli(&["usage", "summary", "--format", "json"]).await.as_ref().and_then(parse_usage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn subscription_status_individual() {
        // Shape of qwencloud 1.8.0 `subscription status` (ids removed).
        let v = json!({
            "individual": {"edition": "individual", "status": "active", "type": "token_plan_individual_standard",
                "tiers": [{"tier": "standard", "windowType": "monthly", "usedPct": 62.25647450784976, "remainingPct": 37.74352549215024, "resetAt": "2026-12-08T16:00:00.000Z"}],
                "monthlyCredits": {"usedPct": 62.25647450784976, "resetTime": "2026-12-08T16:00:00.000Z", "remainingPct": 37.74352549215024}},
            "team": {"edition": "team", "status": "not_subscribed", "tiers": []}
        });
        let q = parse_subscription(&v).unwrap();
        assert_eq!(q.remaining_pct.round(), 38.0);
        let local = chrono::DateTime::parse_from_rfc3339("2026-12-08T16:00:00.000Z").unwrap().with_timezone(&chrono::Local).format("%m-%d %H:%M").to_string();
        assert_eq!(q.label(), format!("credits 38% left · resets {local}"));
        // several windows: the tightest one is shown
        let w = json!({"individual": {"status": "active", "tiers": [
            {"windowType": "monthly", "remainingPct": 70, "resetAt": "2026-12-08T16:00:00Z"},
            {"windowType": "5h", "remainingPct": 12, "resetAt": "2026-12-06T12:00:00Z"}]}});
        assert_eq!(parse_subscription(&w).unwrap().remaining_pct, 12.0);
        // monthlyCredits only
        let m = json!({"individual": {"status": "active", "monthlyCredits": {"usedPct": 25}}});
        assert_eq!(parse_subscription(&m).unwrap().remaining_pct, 75.0);
        assert!(parse_subscription(&json!({"individual": {"status": "expired"}, "team": {"status": "not_subscribed"}})).is_none());
    }

    #[test]
    fn usage_summary_unsubscribed_is_not_100_percent() {
        // qwencloud 1.8.0 `usage summary` for an Individual plan: the token_plan block is empty.
        let v = json!({"free_tier": [{"model_id": "qwen4-max", "quota": {"remaining": 1000000, "total": 1000000, "used_pct": 0}}],
            "token_plan": {"subscribed": false, "planName": "Token Plan", "totalCredits": 0, "remainingCredits": 0, "usedPct": 0}});
        assert!(parse_usage(&v).is_none());
        assert!(parse_usage(&json!({"token_plan": {"totalCredits": 0, "remainingCredits": 0, "usedPct": 0}})).is_none());
    }

    #[test]
    fn parses_known_shapes() {
        let a = json!({"data": {"token_plan": {"totalCredits": 80000, "remainingCredits": "49600.5", "usedPct": 38, "resetDate": "2027-01-03"}}});
        assert_eq!(parse_usage(&a).unwrap().label(), "credits 62% left · resets 2027-01-03");
        let b = json!({"tokenPlan": {"plan": "standard", "period": {"start": "2026-12-03", "end": "2027-01-03T00:00:00Z"}, "quota": {"remaining": 20000, "total": 80000, "usedPct": 75}}});
        let q = parse_usage(&b).unwrap();
        assert_eq!((q.remaining_pct.round(), q.reset.as_deref()), (25.0, Some("2027-01-03T00:00:00Z")));
        let local = chrono::DateTime::parse_from_rfc3339("2027-01-03T00:00:00Z").unwrap().with_timezone(&chrono::Local).format("%m-%d %H:%M").to_string();
        assert_eq!(q.label(), format!("credits 25% left · resets {local}"));
        assert!(parse_usage(&json!({"payg": {"amount": 3}})).is_none());
    }
}
