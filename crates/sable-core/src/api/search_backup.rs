use serde::{Deserialize, Serialize};

use super::SessionHandler;
use crate::SignedIn;
use crate::protocol::RpcError;
use crate::search::backup::BackupRequestView;

domain! {
    export_start,
    export_next,
    inspect,
    import_start,
    import_chunk,
    import_check,
    import_finish,
    cancel,
    request,
    requests,
    respond,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type), specta(inline))]
pub struct ExportStartParams {}

#[derive(Serialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type))]
pub struct ExportStartOk {
    pub operation_id: String,
    pub header: String,
    pub recovery_key: String,
}

impl SessionHandler for ExportStartParams {
    type Ok = ExportStartOk;

    async fn run(self, session: &SignedIn) -> Result<Self::Ok, RpcError> {
        session.start_search_backup_export().await
    }
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type), specta(inline))]
pub struct ExportNextParams {
    pub operation_id: String,
}

#[derive(Serialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type))]
pub struct ExportNextOk {
    pub chunk: String,
    pub done: bool,
}

impl SessionHandler for ExportNextParams {
    type Ok = ExportNextOk;
    const ENDS_WITH_SESSION: bool = true;

    async fn run(self, session: &SignedIn) -> Result<Self::Ok, RpcError> {
        session.next_search_backup_chunk(&self.operation_id).await
    }
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type), specta(inline))]
pub struct InspectParams {
    pub header: String,
}

#[derive(Serialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type))]
pub struct InspectOk {
    pub source_device_id: String,
    pub backup_id: String,
}

impl SessionHandler for InspectParams {
    type Ok = InspectOk;

    fn run(self, session: &SignedIn) -> impl Future<Output = Result<Self::Ok, RpcError>> {
        std::future::ready(session.inspect_search_backup(&self.header))
    }
}

#[derive(Deserialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type), specta(inline))]
pub struct ImportStartParams {
    pub header: String,
    pub recovery_key: Option<String>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type))]
pub struct ImportStartOk {
    pub operation_id: String,
}

impl SessionHandler for ImportStartParams {
    type Ok = ImportStartOk;

    async fn run(self, session: &SignedIn) -> Result<Self::Ok, RpcError> {
        session
            .start_search_backup_import(&self.header, self.recovery_key)
            .await
    }
}

#[derive(Deserialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type), specta(inline))]
pub struct ImportChunkParams {
    pub operation_id: String,
    pub chunk: String,
}

impl SessionHandler for ImportChunkParams {
    type Ok = ();

    async fn run(self, session: &SignedIn) -> Result<Self::Ok, RpcError> {
        session
            .import_search_backup_chunk(&self.operation_id, &self.chunk)
            .await
    }
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type), specta(inline))]
pub struct ImportCheckParams {
    pub operation_id: String,
}

impl SessionHandler for ImportCheckParams {
    type Ok = ();

    async fn run(self, session: &SignedIn) -> Result<Self::Ok, RpcError> {
        session.check_search_backup_import(&self.operation_id).await
    }
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type), specta(inline))]
pub struct ImportFinishParams {
    pub operation_id: String,
}

impl SessionHandler for ImportFinishParams {
    type Ok = ();

    async fn run(self, session: &SignedIn) -> Result<Self::Ok, RpcError> {
        session
            .finish_search_backup_import(&self.operation_id)
            .await
    }
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type), specta(inline))]
pub struct CancelParams {
    pub operation_id: String,
}

impl SessionHandler for CancelParams {
    type Ok = ();

    async fn run(self, session: &SignedIn) -> Result<Self::Ok, RpcError> {
        session.cancel_search_backup(&self.operation_id).await;
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type), specta(inline))]
pub struct RequestParams {
    pub header: String,
}

impl SessionHandler for RequestParams {
    type Ok = ();

    async fn run(self, session: &SignedIn) -> Result<Self::Ok, RpcError> {
        session.request_search_backup_key(&self.header).await
    }
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type), specta(inline))]
pub struct RequestsParams {}

#[derive(Serialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type))]
pub struct RequestsOk {
    pub requests: Vec<BackupRequestView>,
}

impl SessionHandler for RequestsParams {
    type Ok = RequestsOk;

    fn run(self, session: &SignedIn) -> impl Future<Output = Result<Self::Ok, RpcError>> {
        std::future::ready(Ok(RequestsOk {
            requests: session.search_backup_requests(),
        }))
    }
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type), specta(inline))]
pub struct RespondParams {
    pub request_id: String,
    pub approved: bool,
}

impl SessionHandler for RespondParams {
    type Ok = ();

    async fn run(self, session: &SignedIn) -> Result<Self::Ok, RpcError> {
        session
            .respond_to_search_backup_request(&self.request_id, self.approved)
            .await
    }
}
