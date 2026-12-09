//! Which tool calls of one reply may run at the same time (plan 4, docs/PLAN-harness-fixes-2026-12-09.md).
//!
//! Only calls that cannot affect each other: `read`, and a shell call that is exactly one
//! `qwenlake gen image|video` command (each run writes new files). Every other call keeps its
//! place and runs alone. When in doubt, a call runs in order.

use ql_provider::ToolCall;

/// How a call runs within its reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// May run together with neighbouring `Parallel` calls.
    Parallel,
    /// `agent` calls: run together with neighbouring agent calls (their own limit), as before.
    Agents,
    /// Runs alone, in its place.
    InOrder,
}

pub fn kind(call: &ToolCall, subagents: bool) -> Kind {
    match call.name.as_str() {
        "read" => Kind::Parallel,
        "agent" if subagents => Kind::Agents,
        "shell" if is_parallel_gen(&call.arguments) => Kind::Parallel,
        _ => Kind::InOrder,
    }
}

/// Split a reply's calls into consecutive runs: `Parallel` and `Agents` calls in a row form one
/// run; each `InOrder` call is a run of its own. Order is kept.
pub fn segments(calls: Vec<ToolCall>, subagents: bool) -> Vec<(Kind, Vec<ToolCall>)> {
    let mut out: Vec<(Kind, Vec<ToolCall>)> = vec![];
    for c in calls {
        let k = kind(&c, subagents);
        match out.last_mut() {
            Some((last, run)) if *last == k && k != Kind::InOrder => run.push(c),
            _ => out.push((k, vec![c])),
        }
    }
    out
}

/// A shell call that is exactly one `qwenlake gen image|video …` command, written so that no
/// shell (bash or PowerShell) can run anything else from it.
pub fn is_parallel_gen(arguments: &str) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(arguments) else { return false };
    if v["background"] == true {
        return false;
    }
    let Some(cmd) = v["command"].as_str() else { return false };
    let Some(toks) = tokens(cmd.trim()) else { return false };
    if toks.len() < 3 || toks[1] != "gen" || !matches!(toks[2].as_str(), "image" | "video") {
        return false;
    }
    let prog = toks[0].rsplit(['/', '\\']).next().unwrap_or("").to_ascii_lowercase();
    prog == "qwenlake" || prog == "qwenlake.exe"
}

/// PowerShell also takes typographic quotes as quotes: “ ” „ as double, ‘ ’ ‚ ‛ as single.
const CURLY_DOUBLE: [char; 3] = ['\u{201c}', '\u{201d}', '\u{201e}'];
const CURLY_SINGLE: [char; 4] = ['\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}'];

/// Words of a command line, or `None` when it could do more than run one program:
/// - outside quotes: any of | & ; < > ` ( ) { } or a newline, `$(`, or a typographic quote
///   (PowerShell evaluates `(…)` and `@(…)` in arguments, and ends strings at curly quotes);
///   a backslash or `$` right before a quote (bash reads `\'` as a literal quote and `$'…'` as
///   an escape string, so the quoting would be read differently than here);
/// - inside double quotes: `$` or a backtick (both shells expand them there), `\"` (bash
///   treats it as an escaped quote, PowerShell does not, so the two would split it differently),
///   or a curly double quote; inside single quotes: a curly single quote;
/// - an unbalanced quote.
///
/// Single quotes are literal in both shells. Doubled quotes ("" or '') are fine.
fn tokens(cmd: &str) -> Option<Vec<String>> {
    let chars: Vec<char> = cmd.chars().collect();
    let (mut toks, mut cur, mut has_tok, mut quote) = (vec![], String::new(), false, None::<char>);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else if q == '"' && (c == '$' || c == '`' || CURLY_DOUBLE.contains(&c) || (c == '\\' && chars.get(i + 1) == Some(&'"'))) {
                    return None;
                } else if q == '\'' && CURLY_SINGLE.contains(&c) {
                    return None;
                } else {
                    cur.push(c);
                }
            }
            None => {
                if c == '\'' || c == '"' {
                    quote = Some(c);
                    has_tok = true;
                } else if "|&;<>`(){}\n\r".contains(c)
                    || CURLY_DOUBLE.contains(&c)
                    || CURLY_SINGLE.contains(&c)
                    || (c == '$' && chars.get(i + 1) == Some(&'('))
                    || ((c == '\\' || c == '$') && matches!(chars.get(i + 1), Some('\'' | '"')))
                {
                    return None;
                } else if c.is_whitespace() {
                    if !cur.is_empty() || has_tok {
                        toks.push(std::mem::take(&mut cur));
                        has_tok = false;
                    }
                } else {
                    cur.push(c);
                }
            }
        }
        i += 1;
    }
    if quote.is_some() {
        return None;
    }
    if !cur.is_empty() || has_tok {
        toks.push(cur);
    }
    Some(toks)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(cmd: &str) -> String {
        serde_json::json!({ "command": cmd }).to_string()
    }

    /// The approved cases (#506), converted from Python repr.
    #[test]
    fn only_a_plain_gen_command_runs_in_parallel() {
        let parallel = [
            r#"qwenlake gen image "a cat; rm -rf / | x > y" --size 1024*768"#,
            r#"qwenlake gen image 'single quoted & prompt' --n 2"#,
            r#"qwenlake.exe gen image "x""#,
            r#"C:\Users\Petri\.local\opt\qwenlake\qwenlake.exe gen image "x""#,
            r#"/usr/local/bin/qwenlake gen video "x" --duration 5"#,
            r#"qwenlake gen image "x" --image winter-storage\img\09.png"#,
            r#"QWENLAKE gen image "x""#,
            r#"qwenlake gen image 'price $5 and $(x) literal'"#,
            r#"qwenlake gen image "kid's bike, 50% off""#,
            r#"qwenlake gen image "a ""quoted"" word""#,
            // review #513: a curly apostrophe inside double quotes is harmless; so are brackets there
            "qwenlake gen image \"kid\u{2019}s bike\"",
            r#"qwenlake gen image "a (round) wheel {x}""#,
        ];
        let in_order = [
            r#"qwenlake gen image "x" | Out-Null"#,
            r#"qwenlake gen image "x" 2>&1"#,
            r#"qwenlake gen image "x" > out.txt"#,
            r#"cd img && qwenlake gen image "x""#,
            r#"qwenlake gen image "x"; Remove-Item a.png"#,
            r#"& qwenlake gen image "x""#,
            "qwenlake gen image \"x\" `\n --size 1K",
            r#"qwenlake gen image "say \"hi\" now""#,
            r#"qwenlake gen image "unterminated"#,
            r#"qwenlake gen image $(cat prompt.txt)"#,
            r#"qwenlake gen image "$(rm x)""#,
            r#"echo qwenlake gen image x"#,
            r#"qwenlake web search "x""#,
            r#"qwenlake gen status abc"#,
            r#"qwenlake mcp call cad execute "{}""#,
            r#"rm -rf build"#,
            r#"qwenlake gen image "a \" ; rm x ; \"""#,
            r#"qwenlake gen image "price $5 bike""#,
            // review #513 (verified with pwsh 7): PowerShell runs (…) and @(…) in arguments, and
            // ends strings at typographic quotes
            "qwenlake gen image (Write-Output INJECTED)",
            "qwenlake gen image @(Write-Output INJECTED)",
            "qwenlake gen image {Write-Output x}",
            "qwenlake gen image \"a \u{201d} ; rm x ; \u{201c}\"",
            "qwenlake gen image 'a \u{2019} ; rm x ; \u{2018}'",
            "qwenlake gen image \u{201c}x\u{201d}",
            // review #515 (verified with bash 5): \' and \" outside quotes are literal in bash
            r#"qwenlake gen image \' ; rm x ; \'"#,
            r#"qwenlake gen image \'x ; rm x ; y\'"#,
            r#"qwenlake gen image \" ; rm x ; \""#,
            r#"qwenlake gen image $'a\' b' c"#,
            r#"qwenlake gen image $"x""#,
        ];
        for c in parallel {
            assert!(is_parallel_gen(&shell(c)), "should run in parallel: {c}");
        }
        for c in in_order {
            assert!(!is_parallel_gen(&shell(c)), "should run in order: {c}");
        }
        let bg = serde_json::json!({ "command": r#"qwenlake gen image "x""#, "background": true }).to_string();
        assert!(!is_parallel_gen(&bg), "background calls run in order");
        assert_eq!(parallel.len() + in_order.len() + 1, 42);
    }

    #[test]
    fn calls_are_grouped_in_order() {
        let gen_call = |i: usize| ToolCall { id: format!("g{i}"), name: "shell".into(), arguments: shell(&format!("qwenlake gen image \"p{i}\"")) };
        let other = |id: &str, name: &str, args: &str| ToolCall { id: id.into(), name: name.into(), arguments: args.into() };
        let calls = vec![
            gen_call(1),
            gen_call(2),
            other("e", "edit", "{}"),
            gen_call(3),
            other("s", "shell", &shell("cargo test")),
            other("r1", "read", "{}"),
            other("a1", "agent", "{}"),
            other("a2", "agent", "{}"),
            other("r2", "read", "{}"),
        ];
        let got: Vec<(Kind, Vec<String>)> = segments(calls.clone(), true).into_iter().map(|(k, cs)| (k, cs.into_iter().map(|c| c.id).collect())).collect();
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            got,
            vec![
                (Kind::Parallel, ids(&["g1", "g2"])),
                (Kind::InOrder, ids(&["e"])),
                (Kind::Parallel, ids(&["g3"])),
                (Kind::InOrder, ids(&["s"])),
                (Kind::Parallel, ids(&["r1"])),
                (Kind::Agents, ids(&["a1", "a2"])),
                (Kind::Parallel, ids(&["r2"])),
            ]
        );
        // without subagents, agent calls are ordinary in-order calls
        assert!(segments(calls, false).iter().any(|(k, cs)| *k == Kind::InOrder && cs[0].id == "a1"));
    }
}
