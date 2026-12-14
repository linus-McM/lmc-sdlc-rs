//! Trial of the live view: one page that shows an lmc state file and follows it.
//!
//! usage: lmc-view <state.json> [port]
//!
//! It answers any `Host` still, so it is not for use beyond the trial (DNS rebinding).

mod model;

use model::Snapshot;
use tokio::sync::watch::Receiver;
use topcoat::{
    Result,
    asset::{AssetConfig, Manifest, ManifestEntry, RouterBuilderAssetExt},
    context::{Cx, context},
    router::{
        Body, Router, page,
        response::{IntoResponse, Response},
        route,
    },
    runtime::{RuntimeLayer, SCRIPT, connected},
    view::{View, emit, live, view},
};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let port = std::env::args().nth(2).unwrap_or("0".into());
    let listener = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}"))
        .await
        .unwrap();
    println!("http://{}", listener.local_addr().unwrap());
    // Topcoat serves its browser script from an asset bundle beside the binary. Named here, it comes out
    // of the binary: `topcoat.js` is `browser/dist/index.js` of topcoat-runtime 0.12.1 (MIT), and has to
    // change with the version in Cargo.toml.
    let script = ManifestEntry {
        id: SCRIPT.id(),
        file: "topcoat.js".into(),
        hash: String::new(),
        content_type: "text/javascript".into(),
    };
    let manifest = Manifest {
        version: 1,
        assets: vec![script],
    };
    let router = Router::builder()
        .assets(AssetConfig::hosted_at("/js", manifest))
        .with(model::watch())
        .layer(RuntimeLayer::new())
        .page(home)
        .route(runtime)
        .route(clock)
        .build();
    topcoat::serve(listener, router).await.unwrap();
}

#[page("/")]
async fn home(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        <!DOCTYPE html>
        <html>
            <head>
                <title>"lmc view"</title>
                topcoat::runtime::script()
                <script src="/js/clock.js"></script>
            </head>
            <body>
                (live! {
                    let mut state = context::<Receiver<Snapshot>>(cx).clone();
                    loop {
                        let now = state.borrow_and_update().clone();
                        let token = emit! {
                            <h1>(now.title) " (" (now.phase) ")"</h1>
                            <ul>
                                for (id, status, since) in now.tasks {
                                    <li>(id) ": " (status) " " <span data-since=(since.to_string())></span></li>
                                }
                            </ul>
                        }?;
                        if !connected(cx) || state.changed().await.is_err() {
                            break Ok(token);
                        }
                    }
                })
            </body>
        </html>
    })
}

#[route(GET "/js/topcoat.js")]
async fn runtime(cx: &Cx) -> Result<Js> {
    Ok(Js(include_str!("topcoat.js")))
}

#[route(GET "/js/clock.js")]
async fn clock(cx: &Cx) -> Result<Js> {
    Ok(Js(model::CLOCK))
}

struct Js(&'static str);

impl IntoResponse for Js {
    fn into_response(self, _cx: &Cx) -> Result<Response> {
        Ok(Response::builder()
            .header("Content-Type", "text/javascript")
            .body(Body::from(self.0))?)
    }
}
