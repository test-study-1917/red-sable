use sable_core::{protocol::RpcError, served_media::RegisteredMedia};
use tauri::{
    Manager, Runtime, State, UriSchemeContext, UriSchemeResponder,
    http::{Request, Response, StatusCode},
};

use crate::AppState;

pub(crate) const MEDIA_URI_SCHEME: &str = "sable-media";

#[tauri::command]
pub(crate) async fn media_url(
    state: State<'_, AppState>,
    source: String,
    width: u32,
    height: u32,
    mime: Option<String>,
) -> Result<RegisteredMedia, RpcError> {
    state.core.register_media(source, width, height, mime).await
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "tauri hands the handler both by value"
)]
pub(crate) fn respond<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let origin = request.headers().get("origin");
    let app = ctx.app_handle();
    let allowed = origin.is_none_or(|origin| {
        matches!(
            origin.as_bytes(),
            b"tauri://localhost" | b"http://tauri.localhost" | b"https://tauri.localhost"
        ) || tauri::is_dev()
            && app
                .config()
                .build
                .dev_url
                .as_ref()
                .is_some_and(|url| origin == url.origin().ascii_serialization().as_str())
    });
    if ctx.webview_label() != "main" || request.method() != tauri::http::Method::GET || !allowed {
        responder.respond(
            Response::builder()
                .status(StatusCode::FORBIDDEN)
                .body(Vec::new())
                .unwrap_or_default(),
        );
        return;
    }
    let core = app.state::<AppState>().core.clone();
    let origin = origin.cloned();
    let handle = request.uri().path().trim_start_matches('/').to_owned();
    tauri::async_runtime::spawn(async move {
        let response = match core.served_media(&handle).await {
            Ok(Some(served)) => {
                let mut response = Response::builder();
                if let Some(origin) = origin {
                    response = response.header("access-control-allow-origin", origin);
                }
                for (name, value) in served.headers {
                    response = response.header(name, value);
                }
                response.body(served.bytes)
            }
            Ok(None) => status(StatusCode::NOT_FOUND),
            Err(error) => {
                log::debug!("media for the web view failed: {error:?}");
                status(StatusCode::BAD_GATEWAY)
            }
        };
        responder.respond(response.unwrap_or_else(|_| Response::new(Vec::new())));
    });
}

fn status(status: StatusCode) -> Result<Response<Vec<u8>>, tauri::http::Error> {
    Response::builder().status(status).body(Vec::new())
}
