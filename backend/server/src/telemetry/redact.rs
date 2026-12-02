//! Shortened forms of values that would identify a user or their machine.
//!
//! ```ignore
//! tracing::info!(file = %redact::path(&path), "saved");   // file=…/secrets.toml
//! tracing::info!(url = %redact::url(&url), "downloading"); // url=https://example.com/…
//! ```

use std::{fmt, path::Path};

/// Shows only a path's file name: `/home/ada/lorealm/config.yaml` becomes
/// `…/config.yaml`.
pub fn path(path: &Path) -> impl fmt::Display + '_ {
    Redacted(move |f: &mut fmt::Formatter<'_>| match path.file_name() {
        Some(name) => write!(f, "…/{}", name.to_string_lossy()),
        None => f.write_str("<path>"),
    })
}

/// Shows only a URL's scheme and host: `https://example.com/u/ada?token=x`
/// becomes `https://example.com/…`. Credentials and ports are dropped.
pub fn url(url: &str) -> impl fmt::Display + '_ {
    Redacted(
        move |f: &mut fmt::Formatter<'_>| match reqwest::Url::parse(url) {
            Ok(parsed) => match parsed.host_str() {
                Some(host) => write!(f, "{}://{host}/…", parsed.scheme()),
                None => write!(f, "{}:…", parsed.scheme()),
            },
            Err(_) => f.write_str("<url>"),
        },
    )
}

/// Shortens every URL inside `text` the way [`url`] does. Use it on error
/// messages, which often quote the URL they failed on.
pub fn urls(text: &str) -> std::borrow::Cow<'_, str> {
    static URL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"[a-zA-Z][a-zA-Z0-9+.-]*://[^\s)\]}>"']+"#).expect("valid regex")
    });
    URL.replace_all(text, |caps: &regex::Captures<'_>| url(&caps[0]).to_string())
}

struct Redacted<F>(F);

impl<F: Fn(&mut fmt::Formatter<'_>) -> fmt::Result> fmt::Display for Redacted<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (self.0)(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_keep_only_the_file_name() {
        assert_eq!(
            path(Path::new("/home/ada/lorealm/config.yaml")).to_string(),
            "…/config.yaml"
        );
        assert_eq!(path(Path::new("/")).to_string(), "<path>");
    }

    #[test]
    fn urls_keep_only_scheme_and_host() {
        assert_eq!(
            url("https://user:pw@example.com:8443/u/ada?token=x").to_string(),
            "https://example.com/…"
        );
        assert_eq!(
            url("postgresql://u:p@db/lorealm").to_string(),
            "postgresql://db/…"
        );
        assert_eq!(url("not a url").to_string(), "<url>");
    }

    #[test]
    fn urls_inside_text_are_shortened() {
        assert_eq!(
            urls("error sending request for url (http://192.168.1.5:5001/v1/chat): refused"),
            "error sending request for url (http://192.168.1.5/…): refused"
        );
        assert_eq!(urls("no links here"), "no links here");
    }
}
