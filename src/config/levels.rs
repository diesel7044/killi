#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Level {
    pub id: String,
    pub label: String,
    pub thinking_tokens: Option<u64>,
}

pub fn local_ladder() -> Vec<Level> {
    [
        ("max", 20_000, "up to 20,000 tokens, hard problems"),
        (
            "xhigh",
            10_000,
            "up to 10,000 tokens, hard bugs across files",
        ),
        (
            "high",
            5_000,
            "up to 5,000 tokens, code, bug search, a plan",
        ),
        ("medium", 2_500, "up to 2,500 tokens, small change"),
        (
            "low",
            1_250,
            "up to 1,250 tokens, ordinary question, search",
        ),
        ("minimal", 625, "up to 625 tokens, simple command"),
        ("off", 0, "no thinking, answers at once"),
    ]
    .into_iter()
    .map(|(id, tokens, label)| Level {
        id: id.to_string(),
        label: label.to_string(),
        thinking_tokens: Some(tokens),
    })
    .collect()
}

pub(crate) fn level_id(id: &str) -> &str {
    match id {
        "none" => "off",
        "x-high" => "xhigh",
        other => other,
    }
}
