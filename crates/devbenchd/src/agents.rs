//! Choosing the agent for a session: which programs the user turned on, their models (favourite,
//! hidden), and the command line of a session with a chosen model and effort.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use devbench_proto::{ProviderId, ProviderModel, ProviderSettings};
use devbench_providers::programs::models::{CLAUDE_EFFORTS, list_models, mark};
use serde::{Deserialize, Serialize};

use crate::daemon::Daemon;

/// How long a program's model list is kept.
const MODELS_TTL: Duration = Duration::from_secs(10 * 60);

/// Models as the programs last listed them.
pub(crate) type ModelCache = std::sync::Mutex<HashMap<ProviderId, (Instant, Vec<ProviderModel>)>>;

/// A session's chosen model and effort, kept in its folder so a resumed session gets them again.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Choice {
    pub model: Option<String>,
    pub effort: Option<String>,
}

const CHOICE_FILE: &str = "agent.json";

impl Choice {
    pub(crate) fn save(&self, session_dir: &Path) -> Result<()> {
        std::fs::create_dir_all(session_dir)?;
        std::fs::write(session_dir.join(CHOICE_FILE), serde_json::to_vec(self)?)?;
        Ok(())
    }

    pub(crate) fn load(session_dir: &Path) -> Choice {
        std::fs::read(session_dir.join(CHOICE_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Claude Code's flags for it.
    pub(crate) fn claude_flags(&self) -> Vec<String> {
        let mut flags = vec![];
        if let Some(m) = &self.model {
            flags.extend(["--model".to_string(), m.clone()]);
        }
        if let Some(e) = &self.effort {
            flags.extend(["--effort".to_string(), e.clone()]);
        }
        flags
    }
}

fn name(provider: ProviderId) -> &'static str {
    match provider {
        ProviderId::Claude => "Claude Code",
        ProviderId::Codex => "Codex",
        ProviderId::Opencode => "OpenCode",
    }
}

/// A chosen value, without surrounding space; empty is no choice.
fn chosen(value: &Option<String>) -> Option<String> {
    value.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string)
}

impl Daemon {
    /// Every program's settings; one the user never changed is on, with no marks.
    pub(crate) fn provider_settings(&self) -> Result<Vec<ProviderSettings>> {
        let saved = self.store.provider_settings()?;
        Ok(ProviderId::ALL
            .iter()
            .map(|p| {
                saved.iter().find(|s| s.provider == *p).cloned().unwrap_or_else(|| ProviderSettings::default_for(*p))
            })
            .collect())
    }

    fn settings_of(&self, provider: ProviderId) -> Result<ProviderSettings> {
        self.provider_settings()?.into_iter().find(|s| s.provider == provider).ok_or_else(|| anyhow!("no such program"))
    }

    pub(crate) fn set_provider_settings(&self, settings: ProviderSettings) -> Result<Vec<ProviderSettings>> {
        let clean = |ids: &[String]| {
            let mut out: Vec<String> = vec![];
            for id in ids.iter().map(|i| i.trim()).filter(|i| !i.is_empty()) {
                if !out.iter().any(|o| o == id) {
                    out.push(id.to_string());
                }
            }
            out
        };
        let settings =
            ProviderSettings { favorites: clean(&settings.favorites), hidden: clean(&settings.hidden), ..settings };
        self.store.set_provider_settings(&settings)?;
        self.provider_settings()
    }

    /// A program's models with the user's marks; asked of the program at most every 10 minutes
    /// unless `fresh`.
    pub(crate) fn provider_models(&self, provider: ProviderId, fresh: bool) -> Result<Vec<ProviderModel>> {
        let cached = self
            .models
            .lock()
            .unwrap()
            .get(&provider)
            .filter(|(at, _)| !fresh && at.elapsed() < MODELS_TTL)
            .map(|(_, list)| list.clone());
        let list = match cached {
            Some(list) => list,
            None => {
                let list = list_models(self.programs.search(), provider).map_err(anyhow::Error::msg)?;
                self.models.lock().unwrap().insert(provider, (Instant::now(), list.clone()));
                list
            }
        };
        Ok(mark(list, &self.settings_of(provider)?))
    }

    /// Checks a new agent session's choice: the program is on, the model is not hidden, the
    /// effort is one the program takes. Returns the choice, cleaned.
    pub(crate) fn check_choice(
        &self,
        provider: ProviderId,
        model: &Option<String>,
        effort: &Option<String>,
    ) -> Result<Choice> {
        let settings = self.settings_of(provider)?;
        let program = name(provider);
        if !settings.enabled {
            bail!("{program} is turned off in DevBench's providers. Turn it on to start a session with it.");
        }
        let choice = Choice { model: chosen(model), effort: chosen(effort) };
        if let Some(m) = &choice.model
            && settings.hidden.contains(m)
        {
            bail!("The model {m} is hidden in DevBench's providers. Show it again to use it.");
        }
        if let Some(e) = &choice.effort {
            match provider {
                ProviderId::Claude if !CLAUDE_EFFORTS.contains(&e.as_str()) => {
                    bail!("Claude Code takes the effort levels {}, not {e}.", CLAUDE_EFFORTS.join(", "))
                }
                ProviderId::Opencode => bail!("OpenCode takes no effort level here; choose a model only."),
                _ => {}
            }
        }
        Ok(choice)
    }

    /// The command line of a Codex or OpenCode session.
    pub(crate) fn program_argv(
        &self,
        provider: ProviderId,
        choice: &Choice,
        prompt: Option<&str>,
    ) -> Result<Vec<String>> {
        let command = match provider {
            ProviderId::Codex => "codex",
            ProviderId::Opencode => "opencode",
            ProviderId::Claude => bail!("Claude Code runs as a Claude session"),
        };
        let program = self.programs.search().startable(command).ok_or_else(|| {
            anyhow!("{} is not installed here (the providers page says how to install it).", name(provider))
        })?;
        let mut argv = vec![program.display().to_string()];
        if let Some(m) = &choice.model {
            argv.extend(["-m".to_string(), m.clone()]);
        }
        let prompt = prompt.map(str::trim).filter(|p| !p.is_empty());
        match provider {
            ProviderId::Codex => {
                if let Some(e) = &choice.effort {
                    argv.extend(["-c".to_string(), format!("model_reasoning_effort=\"{e}\"")]);
                }
                if let Some(p) = prompt {
                    argv.push(p.to_string());
                }
            }
            _ => {
                if let Some(p) = prompt {
                    argv.extend(["--prompt".to_string(), p.to_string()]);
                }
            }
        }
        Ok(argv)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_becomes_claudes_flags_and_outlives_the_session() {
        let dir = std::env::temp_dir().join(format!("devbench-choice-{}", std::process::id()));
        let choice = Choice { model: Some("opus".into()), effort: Some("high".into()) };
        choice.save(&dir).unwrap();
        assert_eq!(Choice::load(&dir), choice);
        assert_eq!(choice.claude_flags(), ["--model", "opus", "--effort", "high"]);
        assert!(Choice::load(&dir.join("none")).claude_flags().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
