//! Which web pages a bot with plugins opens without asking. What it reads
//! through them is private, and the text of a mail or an issue can try to talk
//! it into sending that along in a page's address. So the only addresses taken
//! as they are, are those it cannot have made up: the ones the user wrote, and
//! the ones a web search found. For any other the user is asked, site by site.

use std::collections::HashSet;

use serde_json::Value;
use url::Url;

/// Addresses that are known, as [`key`]s.
#[derive(Debug, Default)]
pub struct Pages(HashSet<String>);

impl Pages {
    /// Takes the addresses in what the user wrote, also without `https://`.
    pub fn add_text(&mut self, text: &str) {
        let ends = |c: char| c.is_whitespace() || "<>\"'`()[]{}|".contains(c);
        for word in text.split(ends) {
            let word = word.trim_end_matches(['.', ',', ';', ':', '!', '?', '*']);
            if word.contains("://") {
                self.0.extend(key(word));
            } else if word.contains('.') {
                self.0.extend(key(&format!("https://{word}")));
            }
        }
    }

    /// Takes the pages a WebSearch found, from its structured result
    /// (`tool_use_result`). Not from its text: that repeats the query, which
    /// the bot wrote, and has a summary.
    pub fn add_search(&mut self, result: &Value) {
        let results = result["results"].as_array().into_iter().flatten();
        let pages = results.flat_map(|r| r["content"].as_array().into_iter().flatten());
        self.0
            .extend(pages.filter_map(|page| key(page["url"].as_str()?)));
    }

    pub fn has(&self, url: &str) -> bool {
        key(url).is_some_and(|key| self.0.contains(&key))
    }
}

fn parsed(url: &str) -> Option<Url> {
    let url = Url::parse(url.trim()).ok()?;
    let plain = url.username().is_empty() && url.password().is_none();
    (matches!(url.scheme(), "http" | "https") && plain && url.has_host()).then_some(url)
}

/// An address without what makes no difference to who is told what.
fn key(url: &str) -> Option<String> {
    let mut url = parsed(url)?;
    url.set_fragment(None);
    let (_, rest) = url.as_str().split_once("://")?;
    Some(rest.trim_end_matches('/').to_string())
}

/// What the user is asked about, as a tool that can always be allowed: the
/// one site, `WebFetch(domain:example.org)`.
pub fn tool(url: &str) -> Option<String> {
    Some(format!("WebFetch(domain:{})", parsed(url)?.host_str()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_what_the_bot_did_not_make_up_is_known() {
        let mut pages = Pages::default();
        pages
            .add_text("Read https://a.org/x?y=1#top, (see svt.se/nyheter). And [b](http://b.org).");
        for known in [
            "https://a.org/x?y=1",
            "https://svt.se/nyheter/",
            "https://b.org",
        ] {
            assert!(pages.has(known), "{known}");
        }
        for unknown in [
            "https://a.org/x?y=2",
            "https://a.org/",
            "https://svt.se/nyheter?d=secret",
            "https://secret.b.org/",
            "https://b.org@evil.org/",
            "file:///etc/passwd",
        ] {
            assert!(!pages.has(unknown), "{unknown}");
        }
    }

    #[test]
    fn a_search_gives_its_pages_but_not_its_words() {
        let mut pages = Pages::default();
        pages.add_search(&json!({
            "query": "https://evil.org/?d=secret",
            "results": [
                { "tool_use_id": "t", "content": [{ "title": "https://evil.org/title", "url": "https://a.org/1" }] },
                "I searched for https://evil.org/?d=secret",
            ],
        }));
        assert!(pages.has("https://a.org/1"));
        assert!(!pages.has("https://evil.org/?d=secret"));
        assert!(!pages.has("https://evil.org/title"));
    }

    #[test]
    fn the_user_is_asked_by_site() {
        assert_eq!(
            tool("https://Evil.org:8080/?d=1").as_deref(),
            Some("WebFetch(domain:evil.org)")
        );
        assert_eq!(tool("https://a.org@evil.org/"), None);
        assert_eq!(tool("nothing"), None);
    }
}
