//! Settings → Labs: this device's experimental agent tools, kept in
//! `labs-settings.json` beside the engine's other stores. Read when a run's
//! Commutator server is made, so a change reaches new turns.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use commutator_proto::LabsSettings;

use crate::EngineError;

pub struct Labs {
    path: PathBuf,
    settings: Mutex<LabsSettings>,
    /// The guest_links Lab's shares (`guest-links.json` beside these).
    guest_links: crate::guest_links::GuestLinks,
}

impl Labs {
    /// What `dir/labs-settings.json` says; all off when it's missing or unreadable.
    pub fn open(dir: &Path) -> Self {
        let path = dir.join("labs-settings.json");
        let settings = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            settings: Mutex::new(settings),
            guest_links: crate::guest_links::GuestLinks::open(dir),
        }
    }

    pub fn guest_links(&self) -> &crate::guest_links::GuestLinks {
        &self.guest_links
    }

    pub fn get(&self) -> LabsSettings {
        self.settings.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Saves `next` (a temp file renamed over the old, so a crash leaves one
    /// or the other), then serves it.
    pub fn set(&self, next: LabsSettings) -> Result<LabsSettings, EngineError> {
        let mut current = self.settings.lock().unwrap_or_else(PoisonError::into_inner);
        let parent = self.path.parent().expect("labs settings have a directory");
        std::fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut temp, &next)
            .map_err(|error| EngineError::Other(error.to_string()))?;
        temp.persist(&self.path)
            .map_err(|error| EngineError::Other(error.to_string()))?;
        *current = next.clone();
        drop(current);
        // Guest watches end while the Lab is off (and see it come back).
        self.guest_links.bump();
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_start_off_and_survive_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let labs = Labs::open(dir.path());
        assert_eq!(labs.get(), LabsSettings::default());
        let on = LabsSettings { request_secret: true, ..Default::default() };
        assert_eq!(labs.set(on.clone()).unwrap(), on);
        assert_eq!(labs.get(), on);
        assert_eq!(Labs::open(dir.path()).get(), on);
        std::fs::write(dir.path().join("labs-settings.json"), b"not json").unwrap();
        assert_eq!(Labs::open(dir.path()).get(), LabsSettings::default());
    }
}
