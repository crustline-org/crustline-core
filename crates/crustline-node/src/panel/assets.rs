//! The files of the page, which are part of the program.

use std::sync::Arc;

use axum::Router;
use axum::http::header;
use axum::routing::get;

use super::Panel;

macro_rules! assets {
    ($($path:literal => $file:literal, $kind:literal;)*) => {
        pub fn router() -> Router<Arc<Panel>> {
            Router::new()$(.route($path, get(|| async {
                let bytes: &'static [u8] = include_bytes!(concat!("assets/", $file));
                ([(header::CONTENT_TYPE, $kind)], bytes)
            })))*
        }
    };
}

assets! {
    "/" => "index.html", "text/html; charset=utf-8";
    "/panel.css" => "panel.css", "text/css; charset=utf-8";
    "/panel.js" => "panel.js", "text/javascript; charset=utf-8";
    "/logo-light.png" => "logo-light.png", "image/png";
    "/logo-dark.png" => "logo-dark.png", "image/png";
    "/favicon.png" => "favicon.png", "image/png";
    "/fonts/figtree-latin.woff2" => "fonts/figtree-latin.woff2", "font/woff2";
    "/fonts/inter-cyrillic.woff2" => "fonts/inter-cyrillic.woff2", "font/woff2";
}
