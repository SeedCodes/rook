use crate::{
    backend::{Backend, Result},
    state::{read_json, write_json, Config},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, env, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Ollama,
    Groq,
    Compatible,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Profile {
    pub kind: Kind,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_env: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Profiles {
    active: Option<String>,
    entries: BTreeMap<String, Profile>,
}

impl Profiles {
    const FILE: &'static str = "providers.json";

    pub fn load(dir: &Path) -> Result<Self> {
        Ok(read_json(dir.join(Self::FILE).as_path())?.unwrap_or_default())
    }

    pub fn active_name(&self) -> &str {
        self.active.as_deref().unwrap_or("ollama")
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, &Profile)> {
        self.entries
            .iter()
            .map(|(name, value)| (name.as_str(), value))
    }

    pub fn add(&mut self, dir: &Path, name: String, profile: Profile) -> Result<()> {
        if name.is_empty()
            || name.len() > 32
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(
                "profile names must be 1–32 characters: letters, numbers, hyphens or underscores"
                    .into(),
            );
        }
        if name == "ollama" || self.entries.contains_key(&name) {
            return Err("profile name already exists; choose a different name".into());
        }
        let _ = Backend::for_profile(profile.clone(), Config::load(dir)?)?;
        self.entries.insert(name, profile);
        self.save(dir)
    }

    pub fn activate(&mut self, dir: &Path, name: &str) -> Result<()> {
        if name != "ollama" && !self.entries.contains_key(name) {
            return Err(format!("unknown profile: {name}").into());
        }
        self.active = if name == "ollama" {
            None
        } else {
            Some(name.into())
        };
        self.save(dir)
    }

    pub fn choose_model(&mut self, dir: &Path, name: &str, model: String) -> Result<()> {
        if name == "ollama" {
            let mut config = Config::load(dir)?;
            config.model = model;
            let _ = Backend::new(config.clone())?;
            return Ok(write_json(dir, "config.json", &config)?);
        }
        let profile = self.entries.get_mut(name).ok_or("unknown profile")?;
        let mut candidate = profile.clone();
        candidate.model = model;
        let _ = Backend::for_profile(candidate.clone(), Config::load(dir)?)?;
        *profile = candidate;
        self.save(dir)
    }

    pub fn remove(&mut self, dir: &Path, name: &str) -> Result<()> {
        if name == self.active_name() {
            return Err("switch to another profile before removing this one".into());
        }
        if self.entries.remove(name).is_none() {
            return Err(format!("unknown profile: {name}").into());
        }
        self.save(dir)
    }

    fn save(&self, dir: &Path) -> Result<()> {
        write_json(dir, Self::FILE, self)?;
        Ok(())
    }

    pub fn backend(&self, dir: &Path, selected: Option<&str>) -> Result<Backend> {
        let cfg = Config::load(dir)?;
        let override_name = env::var("ROOK_PROFILE").ok();
        let name = selected
            .or(override_name.as_deref())
            .unwrap_or(self.active_name());
        if name == "ollama" {
            return Backend::new(cfg);
        }
        let profile = self
            .entries
            .get(name)
            .ok_or_else(|| format!("unknown provider profile: {name}"))?;
        Backend::for_profile(profile.clone(), cfg)
    }
}
