//! Phone Home Screen widgets agents make on this device (Labs →
//! `set_phone_widget`), kept in `phone-widgets.json` beside the engine's
//! other stores and watched by phones (`WatchPhoneWidgets`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use chrono::Utc;
use commutator_proto::{
    PHONE_WIDGET_MAX_PER_DEVICE, PhoneWidget, PhoneWidgetAction, PhoneWidgetEdits, PhoneWidgetElement,
    check_phone_widget,
};
use tokio::sync::watch;

#[derive(Clone)]
pub struct PhoneWidgets {
    inner: Arc<Inner>,
}

struct Inner {
    path: PathBuf,
    device_id: String,
    /// Held across a read-modify-save, so two writes can't lose one.
    write: Mutex<()>,
    /// Newest first.
    tx: watch::Sender<Vec<PhoneWidget>>,
}

impl PhoneWidgets {
    /// What `dir/phone-widgets.json` holds; none when it's missing or unreadable.
    pub fn open(dir: &Path, device_id: &str) -> Self {
        let path = dir.join("phone-widgets.json");
        let widgets = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            inner: Arc::new(Inner {
                path,
                device_id: device_id.to_owned(),
                write: Mutex::new(()),
                tx: watch::channel(widgets).0,
            }),
        }
    }

    pub fn list(&self) -> Vec<PhoneWidget> {
        self.inner.tx.borrow().clone()
    }

    pub fn watch(&self) -> watch::Receiver<Vec<PhoneWidget>> {
        self.inner.tx.subscribe()
    }

    /// Makes a widget (no `id`) or replaces one's content. `Err` is for the
    /// agent to read.
    pub fn set(
        &self,
        id: Option<&str>,
        title: &str,
        elements: Vec<PhoneWidgetElement>,
        chat_id: Option<String>,
    ) -> Result<PhoneWidget, String> {
        check_phone_widget(title, &elements)?;
        let _write = self.inner.write.lock().unwrap_or_else(PoisonError::into_inner);
        let mut widgets = self.list();
        let previous = match id {
            Some(id) => {
                let at = widgets
                    .iter()
                    .position(|w| w.id == id)
                    .ok_or_else(|| format!("no phone widget {id}: see list_phone_widgets"))?;
                Some(widgets.remove(at))
            }
            None if widgets.len() >= PHONE_WIDGET_MAX_PER_DEVICE => {
                return Err(format!(
                    "this device already has {PHONE_WIDGET_MAX_PER_DEVICE} phone widgets: update or delete one"
                ));
            }
            None => None,
        };
        let widget = PhoneWidget {
            id: previous.as_ref().map_or_else(|| format!("pw-{}", crate::new_id()), |w| w.id.clone()),
            title: title.trim().to_owned(),
            elements,
            chat_id: chat_id.or_else(|| previous.and_then(|w| w.chat_id)),
            device_id: self.inner.device_id.clone(),
            updated_at: Utc::now(),
        };
        if widget.chat_id.is_none() && widget.elements.iter().any(has_prompt) {
            return Err("a prompt button sends to the chat that set the widget: set it from a chat".into());
        }
        widgets.insert(0, widget.clone());
        self.save(widgets)?;
        Ok(widget)
    }

    pub fn get(&self, id: &str) -> Option<PhoneWidget> {
        self.inner.tx.borrow().iter().find(|w| w.id == id).cloned()
    }

    /// Bakes in a phone's checks and counts (see `PhoneWidget::apply_edits`);
    /// how many applied. A widget deleted since applies none.
    pub fn apply_edits(&self, edits: &PhoneWidgetEdits) -> Result<usize, String> {
        let _write = self.inner.write.lock().unwrap_or_else(PoisonError::into_inner);
        let mut widgets = self.list();
        let Some(widget) = widgets.iter_mut().find(|w| w.id == edits.id) else {
            return Ok(0);
        };
        let applied = widget.apply_edits(edits);
        if applied > 0 {
            widget.updated_at = Utc::now();
            self.save(widgets)?;
        }
        Ok(applied)
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        let _write = self.inner.write.lock().unwrap_or_else(PoisonError::into_inner);
        let mut widgets = self.list();
        let before = widgets.len();
        widgets.retain(|w| w.id != id);
        if widgets.len() == before {
            return Err(format!("no phone widget {id}: see list_phone_widgets"));
        }
        self.save(widgets)
    }

    /// Writes `widgets` (a temp file renamed over the old, so a crash leaves
    /// one or the other), then serves them.
    fn save(&self, widgets: Vec<PhoneWidget>) -> Result<(), String> {
        let written = (|| -> std::io::Result<()> {
            let parent = self.inner.path.parent().expect("phone widgets have a directory");
            std::fs::create_dir_all(parent)?;
            let mut temp = tempfile::NamedTempFile::new_in(parent)?;
            serde_json::to_writer(&mut temp, &widgets)?;
            temp.persist(&self.inner.path)?;
            Ok(())
        })();
        written.map_err(|e| format!("phone widgets not saved: {e}"))?;
        self.inner.tx.send_replace(widgets);
        Ok(())
    }
}

fn has_prompt(element: &PhoneWidgetElement) -> bool {
    match element {
        PhoneWidgetElement::Button { action: PhoneWidgetAction::Prompt { .. }, .. } => true,
        PhoneWidgetElement::Row { items } => items.iter().any(has_prompt),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn elements() -> Vec<PhoneWidgetElement> {
        serde_json::from_value(json!([{"type": "text", "text": "3 open"}])).unwrap()
    }

    #[test]
    fn set_replace_delete_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let store = PhoneWidgets::open(dir.path(), "dev1");
        let made = store.set(None, " PRs ", elements(), Some("c1".into())).unwrap();
        assert_eq!((made.title.as_str(), made.device_id.as_str()), ("PRs", "dev1"));
        // Replacing keeps the id and, set from no chat, the chat it had.
        let replaced = store.set(Some(&made.id), "PRs today", elements(), None).unwrap();
        assert_eq!((replaced.id.as_str(), replaced.chat_id.as_deref()), (made.id.as_str(), Some("c1")));
        assert_eq!(PhoneWidgets::open(dir.path(), "dev1").list(), vec![replaced.clone()]);
        assert!(store.set(Some("pw-nope"), "x", elements(), None).is_err());
        assert!(store.set(None, "", elements(), None).is_err());
        store.delete(&made.id).unwrap();
        assert!(store.list().is_empty());
        assert!(store.delete(&made.id).is_err());
    }

    #[test]
    fn prompt_buttons_need_a_chat_and_edits_save() {
        let dir = tempfile::tempdir().unwrap();
        let store = PhoneWidgets::open(dir.path(), "dev1");
        let prompt: Vec<PhoneWidgetElement> = serde_json::from_value(json!([
            {"type": "row", "items": [{"type": "button", "label": "Go", "action": {"type": "prompt", "text": "hi"}}]}
        ]))
        .unwrap();
        assert!(store.set(None, "W", prompt.clone(), None).unwrap_err().contains("chat"));
        store.set(None, "W", prompt, Some("c1".into())).unwrap();

        let counter: Vec<PhoneWidgetElement> =
            serde_json::from_value(json!([{"type": "counter", "label": "Cups", "value": 1}])).unwrap();
        let made = store.set(None, "C", counter, None).unwrap();
        let mut edits = PhoneWidgetEdits { id: made.id.clone(), ..Default::default() };
        edits.counters.push(commutator_proto::PhoneWidgetCounterEdit { element: 0, label: "Cups".into(), value: 4 });
        let mut watch = store.watch();
        watch.mark_unchanged();
        assert_eq!(store.apply_edits(&edits), Ok(1));
        assert!(watch.has_changed().unwrap());
        let saved = PhoneWidgets::open(dir.path(), "dev1").get(&made.id).unwrap();
        assert_eq!(serde_json::to_value(&saved.elements).unwrap()[0]["value"], json!(4));
        edits.id = "pw-gone".into();
        assert_eq!(store.apply_edits(&edits), Ok(0));
    }
}
