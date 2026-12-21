//! Who may read the page. It shows plan text and paths, so an address that only the human's browser
//! gets is needed, and a page of another site must not reach it through a name of its own that points
//! at 127.0.0.1 (DNS rebinding). Topcoat itself refuses a WebSocket from another `Origin`.

use topcoat::{
    context::Cx,
    router::{
        Body, Layer, LayerFuture, Next, Path,
        error::{forbidden, not_found},
        request::{headers, uri},
    },
};

pub struct Guard {
    /// `127.0.0.1:<port>`
    pub host: String,
    /// `/<secret>/`
    pub prefix: String,
}

impl Layer for Guard {
    fn path(&self) -> Option<&Path> {
        None
    }

    fn handle<'a>(&'a self, cx: &'a Cx, body: Body, next: Next<'a>) -> LayerFuture<'a> {
        Box::pin(async move {
            let host = headers(cx).get("host").map(|h| h.as_bytes());
            if host != Some(self.host.as_bytes()) {
                return Err(forbidden().into());
            }
            if !uri(cx).path().starts_with(&self.prefix) {
                return Err(not_found().into());
            }
            next.run(cx, body).await
        })
    }
}

/// 128 random bits, in hex.
pub fn secret() -> String {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).expect("the system has random bytes");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
