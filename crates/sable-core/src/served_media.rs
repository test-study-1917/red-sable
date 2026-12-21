//! Images the shells serve to the web view by URL, so their bytes never become
//! blobs: `WebKit` on iOS keeps a blob's memory after its URL is revoked.

use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

use serde::Serialize;

use crate::{
    Core,
    media_kind::{MediaKind, media_kind},
    protocol::{RpcCode, RpcError},
};

const MAX_SOURCES: usize = 4096;
const MAX_RETAINED_BYTES: usize = 32 * 1024 * 1024;
const SANDBOX: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";

#[derive(Clone)]
struct Entry {
    source: String,
    width: u32,
    height: u32,
    mime: String,
    /* The registering fetch, so the first load needs no second one. */
    bytes: Option<Arc<[u8]>>,
}

#[derive(Default)]
pub(crate) struct Registry {
    entries: HashMap<String, Entry>,
    order: VecDeque<String>,
    retained: usize,
}

impl Registry {
    pub(crate) fn forget(&mut self, source: &str) {
        self.entries.retain(|_, entry| {
            if entry.source != source {
                return true;
            }
            self.retained -= entry.bytes.as_ref().map_or(0, |bytes| bytes.len());
            false
        });
        self.order
            .retain(|handle| self.entries.contains_key(handle));
    }

    fn touch(&mut self, handle: &str) {
        if let Some(index) = self.order.iter().position(|held| held == handle) {
            self.order.remove(index);
        }
        self.order.push_back(handle.to_owned());
    }

    fn insert(&mut self, handle: String, entry: Entry) {
        if let Some(previous) = self.entries.remove(&handle) {
            self.retained -= previous.bytes.map_or(0, |bytes| bytes.len());
        }
        self.retained += entry.bytes.as_ref().map_or(0, |bytes| bytes.len());
        self.touch(&handle);
        self.entries.insert(handle, entry);
        while self.order.len() > MAX_SOURCES
            && let Some(oldest) = self.order.pop_front()
        {
            if let Some(evicted) = self.entries.remove(&oldest) {
                self.retained -= evicted.bytes.map_or(0, |bytes| bytes.len());
            }
        }
        for held in &self.order {
            if self.retained <= MAX_RETAINED_BYTES {
                break;
            }
            if let Some(bytes) = self
                .entries
                .get_mut(held)
                .and_then(|entry| entry.bytes.take())
            {
                self.retained -= bytes.len();
            }
        }
    }

    fn lookup(&mut self, handle: &str) -> Option<Entry> {
        let entry = self.entries.get(handle)?.clone();
        self.touch(handle);
        Some(entry)
    }
}

#[derive(Debug, Serialize)]
pub struct RegisteredMedia {
    pub handle: String,
    pub mime: String,
    pub animated: Option<bool>,
}

pub struct ServedMedia {
    pub bytes: Vec<u8>,
    pub headers: Vec<(&'static str, String)>,
}

impl Core {
    /// Fetches the file once and hands back a handle a shell serves it under.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Core::fetch_media`].
    pub async fn register_media(
        self: &Arc<Self>,
        source: String,
        width: u32,
        height: u32,
        mime: Option<String>,
    ) -> Result<RegisteredMedia, RpcError> {
        let session = self.signed_in()?;
        let bytes: Arc<[u8]> = session
            .fetch_media(source.clone(), width, height, false)
            .await?
            .into();
        let MediaKind { mime, animated } = media_kind(mime.as_deref(), &bytes);
        // Handles are opaque, unique to this registration and lost with the login.
        let handle = ruma::TransactionId::new().to_string();
        let mut registry = session.state().served_media.lock();
        if session.has_ended() {
            return Err(RpcCode::NotLoggedIn.into());
        }
        if !mime.starts_with("image/") || mime == "image/heic" {
            return Ok(RegisteredMedia {
                handle,
                mime,
                animated,
            });
        }
        registry.insert(
            handle.clone(),
            Entry {
                source,
                width,
                height,
                mime: mime.clone(),
                bytes: Some(bytes),
            },
        );
        Ok(RegisteredMedia {
            handle,
            mime,
            animated,
        })
    }

    /// `Ok(None)` for a handle this core never gave out or has forgotten.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Core::fetch_media`] when the bytes must be fetched again.
    pub async fn served_media(
        self: &Arc<Self>,
        handle: &str,
    ) -> Result<Option<ServedMedia>, RpcError> {
        let session = self.signed_in()?;
        let Some(Entry {
            source,
            width,
            height,
            mime,
            bytes,
        }) = session.state().served_media.lock().lookup(handle)
        else {
            return Ok(None);
        };
        let bytes = match bytes {
            Some(bytes) => bytes.to_vec(),
            None => session.fetch_media(source, width, height, false).await?,
        };
        if session.has_ended()
            || !session
                .state()
                .served_media
                .lock()
                .entries
                .contains_key(handle)
        {
            return Ok(None);
        }
        Ok(Some(ServedMedia {
            bytes,
            headers: headers(&mime),
        }))
    }
}

fn headers(mime: &str) -> Vec<(&'static str, String)> {
    let content_type = if mime.starts_with("image/") {
        mime
    } else {
        "application/octet-stream"
    };
    vec![
        ("content-type", content_type.to_owned()),
        ("x-content-type-options", "nosniff".to_owned()),
        /* Decrypted attachments must not reach a disk cache. */
        ("cache-control", "no-store".to_owned()),
        ("content-security-policy", SANDBOX.to_owned()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(bytes: usize) -> Entry {
        Entry {
            source: String::new(),
            width: 0,
            height: 0,
            mime: String::new(),
            bytes: Some(vec![0; bytes].into()),
        }
    }

    #[test]
    fn old_bytes_are_dropped_past_the_budget_but_the_handles_stay() {
        let mut registry = Registry::default();
        registry.insert("a".into(), entry(MAX_RETAINED_BYTES));
        registry.insert("b".into(), entry(1));
        assert!(registry.entries["a"].bytes.is_none());
        assert!(registry.entries["b"].bytes.is_some());
        assert_eq!(registry.retained, 1);
    }

    #[test]
    fn the_oldest_handles_go_past_the_limit() {
        let mut registry = Registry::default();
        for index in 0..MAX_SOURCES {
            registry.insert(index.to_string(), entry(0));
        }
        assert!(registry.lookup("0").is_some());
        registry.insert("next".into(), entry(0));
        assert!(registry.entries.contains_key("0"));
        assert!(!registry.entries.contains_key("1"));
        assert_eq!(registry.entries.len(), MAX_SOURCES);
    }

    #[tokio::test]
    async fn a_handle_is_bound_to_its_session_and_forgotten_with_the_source() {
        use matrix_sdk::{
            media::{MediaFormat, MediaRequestParameters},
            ruma::{events::room::MediaSource, owned_mxc_uri},
            test_utils::mocks::MatrixMockServer,
        };
        use matrix_sdk_base::media::store::IgnoreMediaRetentionPolicy;
        let server = MatrixMockServer::new().await;
        let client = server.client_builder().build().await;
        let first = crate::test_support::session_for(&server, client.clone()).await;
        let core = first.core();
        let uri = owned_mxc_uri!("mxc://example.org/picture");
        let image = b"GIF89a".to_vec();
        let request = MediaRequestParameters {
            source: MediaSource::Plain(uri.clone()),
            format: MediaFormat::File,
        };
        client
            .media_store()
            .lock()
            .await
            .unwrap()
            .add_media_content(&request, image.clone(), IgnoreMediaRetentionPolicy::No)
            .await
            .unwrap();
        let registered = core
            .register_media(uri.to_string(), 0, 0, None)
            .await
            .unwrap();
        let response = core
            .served_media(&registered.handle)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(response.bytes, image);
        assert_eq!(response.headers[0].1, "image/gif");
        assert!(
            response
                .headers
                .contains(&("cache-control", "no-store".to_owned()))
        );
        let second =
            crate::test_support::session_for(&server, server.client_builder().build().await).await;
        crate::test_support::set_session(core, Some(second.session().clone()));
        assert!(
            core.served_media(&registered.handle)
                .await
                .unwrap()
                .is_none()
        );
        crate::test_support::set_session(core, Some(first.session().clone()));
        core.forget_media(uri.to_string()).await.unwrap();
        assert!(
            core.served_media(&registered.handle)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(first.state().served_media.lock().retained, 0);
        let error = core
            .register_media("https://example.org/image".into(), 0, 0, None)
            .await
            .unwrap_err();
        assert!(matches!(error.code, RpcCode::InvalidMedia));
    }

    #[test]
    fn only_images_keep_their_type() {
        assert_eq!(headers("image/png")[0].1, "image/png");
        assert_eq!(headers("text/html")[0].1, "application/octet-stream");
    }
}
