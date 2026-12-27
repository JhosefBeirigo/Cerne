//! Abstração `SyncProvider` e implementação em memória `MockSyncProvider` para testes.

use std::collections::BTreeMap;

use crate::catalog::SyncEngineError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFileMeta {
    pub id: String,
    pub parent_id: String,
    pub name: String,
    pub created_time_ms: u64,
    pub size: u64,
    pub trashed: bool,
}

pub trait SyncProvider {
    fn list_children(&self, parent_id: &str) -> Result<Vec<RemoteFileMeta>, SyncEngineError>;
    fn download_bytes(&self, file_id: &str) -> Result<Vec<u8>, SyncEngineError>;
    fn upload_bytes(
        &mut self,
        parent_id: &str,
        existing_id: Option<&str>,
        name: &str,
        data: &[u8],
    ) -> Result<RemoteFileMeta, SyncEngineError>;
    fn trash_file(&mut self, file_id: &str) -> Result<(), SyncEngineError>;
    fn server_time_ms(&self) -> Result<u64, SyncEngineError>;
}

#[derive(Debug, Clone)]
struct MockFile {
    meta: RemoteFileMeta,
    data: Vec<u8>,
}

/// Provedor em memória para testes determinísticos de sincronização, conflitos e GC.
#[derive(Debug, Default)]
pub struct MockSyncProvider {
    next_id: u64,
    clock_ms: u64,
    files: BTreeMap<String, MockFile>,
}

impl MockSyncProvider {
    pub fn new(initial_clock_ms: u64) -> Self {
        Self {
            next_id: 1,
            clock_ms: initial_clock_ms,
            files: BTreeMap::new(),
        }
    }

    pub fn advance_clock_ms(&mut self, delta: u64) {
        self.clock_ms = self.clock_ms.saturating_add(delta);
    }

    pub fn is_trashed(&self, file_id: &str) -> Option<bool> {
        self.files.get(file_id).map(|f| f.meta.trashed)
    }
}

impl SyncProvider for MockSyncProvider {
    fn list_children(&self, parent_id: &str) -> Result<Vec<RemoteFileMeta>, SyncEngineError> {
        Ok(self
            .files
            .values()
            .filter(|f| f.meta.parent_id == parent_id && !f.meta.trashed)
            .map(|f| f.meta.clone())
            .collect())
    }

    fn download_bytes(&self, file_id: &str) -> Result<Vec<u8>, SyncEngineError> {
        let entry = self
            .files
            .get(file_id)
            .ok_or_else(|| SyncEngineError::Provider(format!("arquivo não encontrado: {file_id}")))?;
        if entry.meta.trashed {
            return Err(SyncEngineError::Provider(format!(
                "arquivo está na lixeira: {file_id}"
            )));
        }
        Ok(entry.data.clone())
    }

    fn upload_bytes(
        &mut self,
        parent_id: &str,
        existing_id: Option<&str>,
        name: &str,
        data: &[u8],
    ) -> Result<RemoteFileMeta, SyncEngineError> {
        if let Some(id) = existing_id {
            let entry = self.files.get_mut(id).ok_or_else(|| {
                SyncEngineError::Provider(format!("arquivo para update não encontrado: {id}"))
            })?;
            if entry.meta.trashed {
                return Err(SyncEngineError::Provider(format!(
                    "arquivo está na lixeira: {id}"
                )));
            }
            if entry.meta.parent_id != parent_id {
                return Err(SyncEngineError::Provider(format!(
                    "parent_id divergente para update: {id}"
                )));
            }
            entry.meta.name = name.to_string();
            entry.meta.size = u64::try_from(data.len()).unwrap_or(u64::MAX);
            entry.data = data.to_vec();
            return Ok(entry.meta.clone());
        }
        let id = format!("mock-{}", self.next_id);
        self.next_id += 1;
        let meta = RemoteFileMeta {
            id: id.clone(),
            parent_id: parent_id.to_string(),
            name: name.to_string(),
            created_time_ms: self.clock_ms,
            size: u64::try_from(data.len()).unwrap_or(u64::MAX),
            trashed: false,
        };
        self.files.insert(
            id,
            MockFile {
                meta: meta.clone(),
                data: data.to_vec(),
            },
        );
        Ok(meta)
    }

    fn trash_file(&mut self, file_id: &str) -> Result<(), SyncEngineError> {
        let entry = self
            .files
            .get_mut(file_id)
            .ok_or_else(|| SyncEngineError::Provider(format!("arquivo não encontrado: {file_id}")))?;
        entry.meta.trashed = true;
        Ok(())
    }

    fn server_time_ms(&self) -> Result<u64, SyncEngineError> {
        Ok(self.clock_ms)
    }
}
