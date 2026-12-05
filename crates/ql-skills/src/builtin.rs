//! Skills compiled into the binary.

pub const BUILTIN: &[(&str, &str)] = &[
    ("skill-authoring", include_str!("../builtin/skill-authoring/SKILL.md")),
    ("qwenlake-config", include_str!("../builtin/qwenlake-config/SKILL.md")),
    ("session-memory", include_str!("../builtin/session-memory/SKILL.md")),
];

#[cfg(test)]
mod tests {
    #[test]
    fn builtin_skills_are_valid() {
        for (name, text) in super::BUILTIN {
            let s = crate::from_text(text, crate::Layer::Builtin, None).unwrap();
            assert_eq!(&s.name, name);
            assert!(s.problems.is_empty(), "{name}: {:?}", s.problems);
        }
    }
}
