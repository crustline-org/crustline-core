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
    "/languages.js" => "languages.js", "text/javascript; charset=utf-8";
    "/logo-light.png" => "logo-light.png", "image/png";
    "/logo-dark.png" => "logo-dark.png", "image/png";
    "/favicon.png" => "favicon.png", "image/png";
    "/fonts/figtree-latin.woff2" => "fonts/figtree-latin.woff2", "font/woff2";
    "/fonts/inter-cyrillic.woff2" => "fonts/inter-cyrillic.woff2", "font/woff2";
}

#[cfg(test)]
mod tests {
    const PAGE: &str = include_str!("assets/index.html");
    const SCRIPT: &str = include_str!("assets/panel.js");
    const LANGUAGES: &str = include_str!("assets/languages.js");

    /// What the script passes to `t`, wherever the text is written out.
    fn texts_of_the_script() -> Vec<String> {
        let mut texts = Vec::new();
        for (at, _) in SCRIPT.match_indices("t(") {
            let is_other_name = SCRIPT[..at]
                .chars()
                .next_back()
                .is_some_and(|before| before.is_alphanumeric() || before == '_');
            let Some(text) = SCRIPT[at + 2..].trim_start().strip_prefix('\'') else {
                continue;
            };
            if !is_other_name {
                texts.push(text[..text.find('\'').unwrap()].to_owned());
            }
        }
        texts
    }

    /// What the page marks with `data-t`, with spaces as the script reads them.
    fn texts_of_the_page() -> Vec<String> {
        let marked = PAGE.split("data-t>").skip(1);
        marked
            .map(|rest| {
                let text = &rest[..rest.find('<').unwrap()];
                text.split_whitespace().collect::<Vec<_>>().join(" ")
            })
            .collect()
    }

    #[test]
    fn every_text_of_the_panel_has_a_translation() {
        let texts: Vec<_> = texts_of_the_script()
            .into_iter()
            .chain(texts_of_the_page())
            .collect();
        assert!(texts.len() > 150, "only {} texts were found", texts.len());
        for text in texts {
            assert!(
                LANGUAGES.contains(&format!("'{text}':")),
                "languages.js has no entry for: {text}"
            );
        }
    }
}
