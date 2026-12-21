//! The live page of lmc-sdlc. `lmc view serve` starts it.
//!
//! usage: lmc-view <lmc> <project> <record>
//!
//! It follows `lmc view --json` in <project>, and writes its address to <record>, where `lmc view`
//! finds it.

mod guard;
mod model;
mod page;

use std::{error::Error, fs, path::Path};
use topcoat::{
    asset::{AssetConfig, Manifest, ManifestEntry, RouterBuilderAssetExt},
    router::Router,
    runtime::{RuntimeLayer, SCRIPT},
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [lmc, root, record] = &args[..] else {
        return Err("usage: lmc-view <lmc> <project> <record>".into());
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let host = listener.local_addr()?.to_string();
    let prefix = format!("/{}/", guard::secret());
    let url = format!("http://{host}{prefix}");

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
    let source = model::Source {
        lmc: lmc.into(),
        root: root.into(),
    };
    let router = Router::builder()
        .assets(AssetConfig::hosted_at(prefix.clone(), manifest))
        .with(source.watch().await)
        .layer(RuntimeLayer::new())
        // The layer added last runs first: nothing answers before the guard.
        .layer(guard::Guard { host, prefix })
        .page(page::home)
        .route(page::runtime)
        .route(page::clock)
        .route(page::style)
        .build();
    publish(Path::new(record), &url)?;
    println!("{url}");
    topcoat::serve(listener, router).await?;
    Ok(())
}

/// Writes the address for `lmc view`, for this user's eyes only: it holds the secret.
fn publish(record: &Path, url: &str) -> std::io::Result<()> {
    let body = serde_json::json!({"url": url, "version": env!("CARGO_PKG_VERSION")}).to_string();
    let _ = fs::remove_file(record);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    std::io::Write::write_all(&mut options.open(record)?, body.as_bytes())
}
