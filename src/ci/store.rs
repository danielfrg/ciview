use std::collections::BTreeMap;
use std::sync::RwLock;

use super::{RepositoryKey, RepositorySnapshot};

/// One replaceable snapshot per repository, kept in memory. Readers get their own copy.
#[derive(Debug, Default)]
pub struct Memory {
    values: RwLock<BTreeMap<RepositoryKey, RepositorySnapshot>>,
}

impl Memory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn read(&self, key: &str) -> Option<RepositorySnapshot> {
        self.values
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(key)
            .cloned()
    }

    pub fn write(&self, value: RepositorySnapshot) {
        self.values
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(value.repository.key.clone(), value);
    }

    /// Every snapshot, ordered by repository key.
    pub fn list(&self) -> Vec<RepositorySnapshot> {
        self.values
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .cloned()
            .collect()
    }
}
