//! Mask secrets before text is digested, indexed or committed to the knowledge repo.

use regex::Regex;
use std::sync::OnceLock;

fn patterns() -> &'static Vec<(Regex, &'static str)> {
    static P: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    P.get_or_init(|| {
        [
            // PEM private keys (whole block)
            (r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----", "[REDACTED PRIVATE KEY]"),
            // Provider / platform tokens
            (r"\bsk-(?:sp-|proj-|ant-)?[A-Za-z0-9_\-]{16,}", "[REDACTED KEY]"),
            (r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}", "[REDACTED GITHUB TOKEN]"),
            (r"\bgithub_pat_[A-Za-z0-9_]{20,}", "[REDACTED GITHUB TOKEN]"),
            (r"\bxox[baprs]-[A-Za-z0-9\-]{10,}", "[REDACTED SLACK TOKEN]"),
            (r"\bAKIA[0-9A-Z]{16}\b", "[REDACTED AWS KEY]"),
            (r"\bglpat-[A-Za-z0-9_\-]{20,}", "[REDACTED GITLAB TOKEN]"),
            // Authorization headers
            (r"(?i)\b(bearer|basic)\s+[A-Za-z0-9._~+/=\-]{16,}", "$1 [REDACTED]"),
            // key=value / key: value secrets
            (
                r#"(?i)\b((?:api[_-]?key|access[_-]?key|secret(?:[_-]?key)?|client[_-]?secret|token|auth[_-]?token|passw(?:or)?d|pwd)["']?\s*[:=]\s*)["']?[^\s"'&,;]{6,}["']?"#,
                "${1}[REDACTED]",
            ),
            // URLs with embedded credentials
            (r"(?i)\b([a-z][a-z0-9+.\-]*://[^/\s:@]+:)[^@\s/]+@", "${1}[REDACTED]@"),
        ]
        .into_iter()
        .map(|(re, rep)| (Regex::new(re).expect("valid redaction regex"), rep))
        .collect()
    })
}

pub fn redact(text: &str) -> String {
    let mut s = text.to_string();
    for (re, rep) in patterns() {
        if re.is_match(&s) {
            s = re.replace_all(&s, *rep).into_owned();
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::redact;

    #[test]
    fn masks_common_secrets() {
        let t = "export QWENLAKE_API_KEY=sk-sp-abcdef1234567890abcdef\n\
                 curl -H 'Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.abc.def' https://x\n\
                 password: hunter2hunter2\n\
                 git clone https://user:s3cretpass@github.com/x/y\n\
                 token ghp_abcdefghijklmnopqrstuvwxyz0123\n\
                 -----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\n-----END OPENSSH PRIVATE KEY-----";
        let r = redact(t);
        for leak in ["sk-sp-abcdef", "eyJhbGci", "hunter2", "s3cretpass", "ghp_abcdef", "AAAA"] {
            assert!(!r.contains(leak), "leaked {leak}: {r}");
        }
        assert!(r.contains("https://user:[REDACTED]@github.com"));
        // ordinary text untouched
        assert_eq!(redact("mount -t nfs4 nas01:/export /mnt"), "mount -t nfs4 nas01:/export /mnt");
    }
}
