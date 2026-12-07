use crate::search::SearchEngine;
use url::Url;

pub fn web_url(input: &str) -> Option<Url> {
    Url::parse(input).ok().filter(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
    })
}

pub fn interpret_address(input: &str, engine: SearchEngine) -> Option<Url> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    if let Some(url) = web_url(input) {
        return Some(url);
    }
    if input.contains("://") || input.starts_with("http:") || input.starts_with("https:") {
        return None;
    }
    if !input.chars().any(char::is_whitespace) {
        let host = input.split(['/', '?', '#']).next().unwrap_or_default();
        let local = host == "localhost"
            || host.starts_with("localhost:")
            || host.starts_with("127.")
            || host.starts_with("[::1]");
        if local || host.contains('.') {
            let scheme = if local { "http" } else { "https" };
            if let Some(url) = web_url(&format!("{scheme}://{input}")) {
                return Some(url);
            }
        }
    }
    Some(engine.url(input))
}
