//! The web console is embedded from `ui/dist`. A release build runs
//! `npm run build` in `ui/` first; this placeholder only keeps `cargo build`
//! working on a checkout where that has not happened yet.

use std::path::Path;

fn main() {
    let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui/dist");
    println!("cargo:rerun-if-changed={}", dist.display());
    let index = dist.join("index.html");
    if !index.exists() {
        std::fs::create_dir_all(&dist).expect("creating ui/dist");
        std::fs::write(
            &index,
            "<!doctype html><meta charset=utf-8><title>Lignite</title><body style=\"font:16px system-ui;margin:3rem\">\
             <h1>Lignite</h1><p>The web console was not built into this binary. Run <code>npm ci &amp;&amp; npm run build</code> in <code>ui/</code> and rebuild.</p>\
             <p>The API is available under <code>/api/</code>.</p>",
        )
        .expect("writing placeholder console");
    }
}
