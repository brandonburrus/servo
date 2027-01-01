//! The frame that a canvas is shown in. What it holds was written by a model or a plugin, so it reaches nothing.

use std::borrow::Cow;
use tauri::{
    Url,
    http::{Request, Response, StatusCode, header},
};

/// The address of the frame, for the page of a window.
pub const SCHEME: &str = "servo-canvas";

const FRAME: &str = include_str!("../../page/public/frame.html");
/// Its policy. Only a page of this app can have it in itself, since no other knows this scheme.
const POLICY: &str = include_str!("../frame-policy.txt");

/// Runs in each frame before its own scripts, also in one that a page hides. No policy closes these.
pub const NO_DIRECT: &str = r#"if (self !== top)
  for (const name of ["RTCPeerConnection", "webkitRTCPeerConnection", "RTCDataChannel", "RTCIceTransport", "WebTransport"])
    try { Object.defineProperty(self, name, { value: undefined }); } catch {}"#;

/// The same few bytes for whoever asks. The page comes to it later, from the app around it.
pub fn frame(request: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let is_it = request.uri().path() == "/";
    let body = if is_it { FRAME } else { "" };
    let mut answer = Response::new(Cow::Borrowed(body.as_bytes()));
    if !is_it {
        *answer.status_mut() = StatusCode::NOT_FOUND;
    }
    let headers = answer.headers_mut();
    for (name, value) in [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::CONTENT_SECURITY_POLICY, POLICY.trim_ascii_end()),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
    ] {
        headers.insert(name, tauri::http::HeaderValue::from_static(value));
    }
    answer
}

/// A proxy where nobody listens. The window has all it needs in the app, so what still asks for a connection is a
/// canvas that found a way that its policy doesn't close, such as connecting ahead of time.
pub fn nowhere() -> Url {
    Url::parse("http://127.0.0.1:1").expect("it is an address")
}

/// Whether a page of the app may go there: to its own files, and a frame to what it shows canvases in.
pub fn is_own(url: &Url) -> bool {
    matches!(url.scheme(), "tauri" | SCHEME)
}
