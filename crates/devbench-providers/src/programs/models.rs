//! The models each program offers, for choosing one when a session is made:
//! - Claude Code: its aliases for the latest models (it has no list to ask); a full model name the
//!   user marks as a favourite is offered too.
//! - Codex: `model/list` of `codex app-server`, with the effort levels each model takes.
//! - OpenCode: `opencode models`, one `provider/model` per line.

use std::time::Duration;

use devbench_proto::{ProviderId, ProviderModel, ProviderSettings};
use serde_json::{Value, json};

use super::Search;
use super::app_server::with_codex;
use super::run::capture;
use crate::usage::val;

/// Claude Code's effort levels (`--effort`).
pub const CLAUDE_EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

fn model(id: &str, name: &str, description: Option<&str>, efforts: &[&str]) -> ProviderModel {
    ProviderModel {
        id: id.into(),
        name: name.into(),
        description: description.map(str::to_string),
        efforts: efforts.iter().map(|e| e.to_string()).collect(),
        default_effort: None,
        is_default: false,
        favorite: false,
        hidden: false,
    }
}

/// Claude Code's aliases: each stands for the latest model of its family.
pub fn claude_models() -> Vec<ProviderModel> {
    [
        ("fable", "Fable", "The latest Fable model."),
        ("opus", "Opus", "The latest Opus model."),
        ("sonnet", "Sonnet", "The latest Sonnet model."),
        ("haiku", "Haiku", "The latest Haiku model."),
    ]
    .iter()
    .map(|(id, name, about)| model(id, name, Some(about), &CLAUDE_EFFORTS))
    .collect()
}

/// The answer to Codex's `model/list`; models Codex itself hides are left out.
pub fn codex_models(answer: &Value) -> Vec<ProviderModel> {
    let list = answer.get("data").and_then(Value::as_array).cloned().unwrap_or_default();
    list.iter()
        .filter(|m| m.get("hidden") != Some(&Value::Bool(true)))
        .filter_map(|m| {
            let id = val::string(m.get("model")).or_else(|| val::string(m.get("id")))?;
            let efforts: Vec<&str> = m
                .get("supportedReasoningEfforts")
                .and_then(Value::as_array)
                .map(|all| all.iter().filter_map(|e| val::string(e.get("reasoningEffort"))).collect())
                .unwrap_or_default();
            let mut found =
                model(id, val::string(m.get("displayName")).unwrap_or(id), val::string(m.get("description")), &efforts);
            found.default_effort = val::string(m.get("defaultReasoningEffort")).map(str::to_string);
            found.is_default = m.get("isDefault") == Some(&Value::Bool(true));
            Some(found)
        })
        .collect()
}

/// `opencode models`: one `provider/model` per line, perhaps coloured.
pub fn opencode_models(text: &str) -> Vec<ProviderModel> {
    super::plain(text)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.contains(char::is_whitespace) && line.contains('/'))
        .map(|id| model(id, id, None, &[]))
        .collect()
}

/// Asks the program for its models.
pub fn list_models(search: &Search, provider: ProviderId) -> Result<Vec<ProviderModel>, String> {
    match provider {
        ProviderId::Claude => Ok(claude_models()),
        ProviderId::Codex => {
            let program = search.which("codex").ok_or("Codex is not installed.")?;
            with_codex(&program, |codex| codex.request("model/list", json!({}))).map(|answer| codex_models(&answer))
        }
        ProviderId::Opencode => {
            let program = search.which("opencode").ok_or("OpenCode is not installed.")?;
            let (code, out) =
                capture(&program, &["models"], Duration::from_secs(20)).ok_or("OpenCode did not answer.")?;
            if code != Some(0) {
                return Err(format!("OpenCode could not list its models: {}", out.lines().last().unwrap_or("")));
            }
            Ok(opencode_models(&out))
        }
    }
}

/// The models with the user's marks: favourites first, in the user's order (a favourite the
/// program does not list, like a full model name, is added), then the rest as the program lists them.
pub fn mark(models: Vec<ProviderModel>, settings: &ProviderSettings) -> Vec<ProviderModel> {
    let efforts: Vec<String> = models.first().map(|m| m.efforts.clone()).unwrap_or_default();
    let mut rest = models;
    let mut out = vec![];
    for id in &settings.favorites {
        let found = match rest.iter().position(|m| &m.id == id) {
            Some(i) => rest.remove(i),
            // Claude's full names take the same efforts as its aliases
            None => ProviderModel { efforts: efforts.clone(), ..model(id, id, None, &[]) },
        };
        out.push(ProviderModel { favorite: true, ..found });
    }
    out.extend(rest);
    for m in &mut out {
        m.hidden = settings.hidden.contains(&m.id);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_lists_its_models_with_their_efforts() {
        let answer = json!({ "data": [
            { "id": "gpt-a", "model": "gpt-a", "displayName": "GPT-A", "description": "Fast.", "hidden": false,
              "supportedReasoningEfforts": [{ "reasoningEffort": "low" }, { "reasoningEffort": "high" }],
              "defaultReasoningEffort": "low", "isDefault": true },
            { "id": "gpt-old", "model": "gpt-old", "hidden": true },
            { "id": "gpt-b", "model": "gpt-b" },
        ] });
        let models = codex_models(&answer);
        assert_eq!(models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["gpt-a", "gpt-b"]);
        assert_eq!((models[0].name.as_str(), models[0].is_default), ("GPT-A", true));
        assert_eq!(models[0].efforts, ["low", "high"]);
        assert_eq!(models[0].default_effort.as_deref(), Some("low"));
        assert_eq!(models[1].name, "gpt-b");
    }

    #[test]
    fn opencode_lists_one_model_per_line() {
        let text = "\u{1b}[0mopencode/big-pickle\nopenai/gpt-x\n\nsome note here\n";
        let ids: Vec<_> = opencode_models(text).into_iter().map(|m| m.id).collect();
        assert_eq!(ids, ["opencode/big-pickle", "openai/gpt-x"]);
    }

    #[test]
    fn favourites_come_first_and_hidden_ones_are_marked() {
        let settings = ProviderSettings {
            provider: ProviderId::Claude,
            enabled: true,
            favorites: vec!["claude-full-name-1".into(), "sonnet".into()],
            hidden: vec!["haiku".into()],
        };
        let marked = mark(claude_models(), &settings);
        let rows: Vec<_> = marked.iter().map(|m| (m.id.as_str(), m.favorite, m.hidden)).collect();
        assert_eq!(
            rows,
            [
                ("claude-full-name-1", true, false),
                ("sonnet", true, false),
                ("fable", false, false),
                ("opus", false, false),
                ("haiku", false, true),
            ]
        );
        assert_eq!(marked[0].efforts.len(), CLAUDE_EFFORTS.len(), "a full Claude name takes the same efforts");
    }
}
