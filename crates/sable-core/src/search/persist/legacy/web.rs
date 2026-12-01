use matrix_indexed_db_futures::database::Database;
use matrix_indexed_db_futures::factory::DBFactory;
use matrix_indexed_db_futures::prelude::*;
use matrix_indexed_db_futures::transaction::TransactionMode;
use matrix_indexed_db_futures::typed_array::TypedArray;

use super::matches_hash;
use crate::store::StoreError;

const STORE: &str = "values";
const VERSION: u32 = 1;

pub(super) struct LegacyDatabase(Database);

impl Drop for LegacyDatabase {
    fn drop(&mut self) {
        self.0.clone().close();
    }
}

fn failure(error: impl std::fmt::Display) -> StoreError {
    StoreError::Message(error.to_string())
}

impl LegacyDatabase {
    pub(super) async fn open(store_id: &str) -> Result<Option<Self>, StoreError> {
        let name = format!("{store_id}::sable-search");
        let factory = DBFactory::new().map_err(failure)?;
        let databases = factory
            .databases()
            .map_err(failure)?
            .await
            .map_err(failure)?;
        for entry in databases {
            let entry = entry.map_err(failure)?;
            if entry.name() == name {
                let database = factory
                    .open_db(&name)
                    .with_version(VERSION)
                    .await
                    .map_err(failure)?;
                return Ok(Some(Self(database)));
            }
        }
        Ok(None)
    }

    pub(super) async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        let transaction = self.0.transaction(STORE).build().map_err(failure)?;
        let store = transaction.object_store(STORE).map_err(failure)?;
        let request = store
            .get::<TypedArray<u8>, _, _>(key)
            .primitive()
            .map_err(failure)?;
        transaction.commit().await.map_err(failure)?;
        request
            .await
            .map(|bytes| bytes.map(Into::into))
            .map_err(failure)
    }

    pub(super) async fn keys(&self) -> Result<Vec<String>, StoreError> {
        let transaction = self.0.transaction(STORE).build().map_err(failure)?;
        let store = transaction.object_store(STORE).map_err(failure)?;
        let request = store
            .get_all_keys::<String>()
            .primitive()
            .map_err(failure)?;
        transaction.commit().await.map_err(failure)?;
        request
            .await
            .map_err(failure)?
            .map(|key| key.map_err(failure))
            .collect()
    }

    pub(super) async fn remove(&self, key: &str, hash: &[u8; 32]) -> Result<(), StoreError> {
        let transaction = self
            .0
            .transaction(STORE)
            .with_mode(TransactionMode::Readwrite)
            .build()
            .map_err(failure)?;
        let store = transaction.object_store(STORE).map_err(failure)?;
        let value = store
            .get::<TypedArray<u8>, _, _>(key)
            .primitive()
            .map_err(failure)?
            .await
            .map_err(failure)?;
        if let Some(bytes) = value
            && matches_hash(&Vec::from(bytes), hash)
        {
            store.delete(key).primitive().map_err(failure)?;
        }
        transaction.commit().await.map_err(failure)
    }
}
