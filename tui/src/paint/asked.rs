use serde_json::Value;

pub(super) use crate::sidebar::source::ASKS;

fn questions(args: &Value) -> Vec<(&Value, &str)> {
    args["questions"].as_array().into_iter().flatten()
        .filter_map(|question| Some((question, question["prompt"].as_str()?))).collect()
}

pub(super) fn words(args: &Value) -> Option<String> {
    let asked = questions(args);
    let first = asked.first()?.1.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(if asked.len() == 1 { first } else { format!("{first} · {} more", asked.len() - 1) })
}

pub(super) fn answers(args: &Value, result: &str) -> Option<Vec<String>> {
    let result: Value = serde_json::from_str(result).ok()?;
    let asked = questions(args);
    if asked.is_empty() || !matches!(result["kind"].as_str(), Some("answers" | "refuse")) { return None; }
    let given = |question: &Value| {
        let value = result["answers"].as_array().into_iter().flatten()
            .find(|answer| answer["questionId"] == question["id"]).map_or(&Value::Null, |answer| &answer["value"]);
        let label = |id: &Value| question["input"]["options"].as_array()?.iter()
            .find(|option| option["id"] == *id)?["label"].as_str();
        let words = value["option_ids"].as_array().into_iter().flatten().filter_map(label)
            .chain(value["text"].as_str()).chain(value["note"].as_str()).collect::<Vec<_>>().join(", ");
        if words.trim().is_empty() { "No answer".to_owned() } else { words }
    };
    Some(match asked.as_slice() {
        [(question, _)] => given(question).lines().map(str::to_owned).collect(),
        asked => asked.iter().map(|(question, words)| format!("{words} → {}", given(question).split_whitespace().collect::<Vec<_>>().join(" "))).collect(),
    })
}
