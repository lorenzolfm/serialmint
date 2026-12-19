pub(super) struct Held<W: crate::watch::Watch> {
    keys:
        std::collections::HashMap<W::Key, tokio::sync::watch::Sender<crate::watch::Slot<W::Value>>>,
    by_text: std::collections::HashMap<String, W::Key>,
    changed: indexmap::IndexSet<W::Key>,
}

impl<W: crate::watch::Watch> Held<W> {
    pub(super) fn new() -> Self {
        Self {
            keys: std::collections::HashMap::new(),
            by_text: std::collections::HashMap::new(),
            changed: indexmap::IndexSet::new(),
        }
    }

    pub(super) fn subscribe(
        &mut self,
        key: W::Key,
        keys_max: std::num::NonZeroUsize,
    ) -> tokio::sync::watch::Receiver<crate::watch::Slot<W::Value>> {
        let receiver = match self.keys.entry(key) {
            std::collections::hash_map::Entry::Occupied(occupied) => occupied.get().subscribe(),
            std::collections::hash_map::Entry::Vacant(vacant) => {
                let text = W::format_key(vacant.key());
                assert!(
                    !self.by_text.contains_key(&text),
                    "{text}: formatted key collides with another key of {:?}",
                    W::TOPIC
                );
                let (sender, receiver) = tokio::sync::watch::channel(crate::watch::Slot::Unread);
                self.by_text.insert(text, vacant.key().clone());
                vacant.insert(sender);
                receiver
            },
        };
        let (keys, keys_max) = (self.keys.len(), keys_max.get());
        assert_eq!(self.by_text.len(), keys, "text index out of sync with held keys");
        assert!(keys <= keys_max, "{keys} keys, past the {keys_max} watchers that hold them");
        receiver
    }

    pub(super) fn sender(
        &self,
        key: &W::Key,
    ) -> Option<&tokio::sync::watch::Sender<crate::watch::Slot<W::Value>>> {
        self.keys.get(key)
    }

    pub(super) fn release(&mut self, key: &W::Key) {
        let Some(sender) = self.keys.get(key) else {
            unreachable!("a key is held while it has a watcher: {key:?}");
        };
        if sender.receiver_count() > 0 {
            return;
        }
        self.keys.remove(key);
        let removed = self.by_text.remove(&W::format_key(key));
        assert_eq!(removed.as_ref(), Some(key), "a key's formatted text was not held: {key:?}");
        self.changed.shift_remove(key);
        assert_eq!(self.by_text.len(), self.keys.len(), "text index out of sync with held keys");
        assert!(self.changed.len() <= self.keys.len(), "a key marked and not held");
    }

    pub(super) fn mark(&mut self, key: &W::Key) {
        if self.keys.contains_key(key) {
            self.changed.insert(key.clone());
        }
        assert!(self.changed.len() <= self.keys.len(), "a key marked and not held: {key:?}");
    }

    pub(super) fn mark_text(&mut self, text: &str) {
        if let Some(key) = self.by_text.get(text) {
            self.changed.insert(key.clone());
            assert!(self.changed.len() <= self.keys.len(), "a key marked and not held: {key:?}");
        }
    }

    pub(super) fn mark_all(&mut self) {
        self.changed.extend(self.keys.keys().cloned());
        assert_eq!(self.changed.len(), self.keys.len(), "a key marked and not held");
    }

    pub(super) fn has_changed(&self) -> bool {
        !self.changed.is_empty()
    }

    pub(super) fn take(&mut self) -> Vec<W::Key> {
        let count = self.changed.len().min(crate::watch::READ_KEYS_MAX);
        self.changed.drain(..count).collect()
    }
}
