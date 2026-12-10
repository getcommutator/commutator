//! Starred models (the pickers' favorites), one row per harness + model id,
//! so two devices starring different models never overwrite each other.

use super::*;
use commutator_proto::{HarnessId, ModelFavorite};

const KIND_MODEL_FAVORITES: &str = "modelFavorites";

fn row_id(harness: HarnessId, model: &str) -> String {
    format!("{}:{model}", harness.as_str())
}

impl RegistryDoc {
    /// Starred models, oldest star first.
    pub fn model_favorites(&self) -> Vec<ModelFavorite> {
        let mut rows: Vec<(i64, String, ModelFavorite)> = self
            .overlay_rows(KIND_MODEL_FAVORITES)
            .into_iter()
            .filter(|row| row.fields.get("favorite").and_then(Value::as_bool) == Some(true))
            .filter_map(|row| {
                let harness = serde_json::from_value(row.fields.get("harness")?.clone()).ok()?;
                let model = row.fields.get("model")?.as_str()?.to_owned();
                let at = row.fields.get("starredAt").and_then(Value::as_i64).unwrap_or(0);
                Some((at, row.id, ModelFavorite { harness, model }))
            })
            .collect();
        rows.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        rows.into_iter().map(|(_, _, f)| f).collect()
    }

    pub fn set_model_favorite(
        &mut self,
        harness: HarnessId,
        model: &str,
        favorite: bool,
    ) -> Result<(), DocError> {
        if model.is_empty() || model.len() > 256 {
            return Err(DocError::Schema("Invalid model ID".into()));
        }
        let mut set = fields([
            ("harness", json!(harness)),
            ("model", json!(model)),
            ("favorite", json!(favorite)),
        ]);
        if favorite {
            set.insert("starredAt".into(), json!(Utc::now().timestamp_millis()));
        }
        self.write(KIND_MODEL_FAVORITES, &row_id(harness, model), OpKind::Upsert, set);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn star_unstar_keeps_order() {
        let mut doc = RegistryDoc::new("d1");
        doc.set_model_favorite(HarnessId::Codex, "a", true).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        doc.set_model_favorite(HarnessId::ClaudeCode, "b", true).unwrap();
        let ids = |doc: &RegistryDoc| -> Vec<String> {
            doc.model_favorites().into_iter().map(|f| f.model).collect()
        };
        assert_eq!(ids(&doc), ["a", "b"]);
        doc.set_model_favorite(HarnessId::Codex, "a", false).unwrap();
        assert_eq!(ids(&doc), ["b"]);
        assert!(doc.set_model_favorite(HarnessId::Codex, "", true).is_err());
    }
}
