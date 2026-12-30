use anyhow::{Context, Result};
use html_escape::{encode_double_quoted_attribute, encode_text};
use quick_xml::{Reader, events::Event};

/// The feed addresses in an OPML file.
pub fn read(opml: &str) -> Result<Vec<String>> {
    let mut reader = Reader::from_str(opml.trim_start_matches('\u{feff}').trim_start());
    let mut feeds = vec![];
    let mut is_opml = false;
    loop {
        let tag = match reader.read_event().context("That is not an OPML file")? {
            Event::Start(tag) | Event::Empty(tag) => tag,
            Event::Eof => break,
            _ => continue,
        };
        is_opml |= tag.name().as_ref().eq_ignore_ascii_case(b"opml");
        for attribute in tag.html_attributes().flatten() {
            if attribute.key.as_ref().eq_ignore_ascii_case(b"xmlurl") {
                let raw = String::from_utf8_lossy(&attribute.value);
                let url = html_escape::decode_html_entities(raw.trim()).into_owned();
                if !url.is_empty() && !feeds.contains(&url) {
                    feeds.push(url);
                }
            }
        }
    }
    anyhow::ensure!(is_opml, "That is not an OPML file");
    Ok(feeds)
}

/// An OPML file of `(title, address)` feeds.
pub fn write<'a>(feeds: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">\n<head><title>{}</title></head>\n<body>\n",
        encode_text("Audiphony subscriptions")
    );
    for (title, url) in feeds {
        let title = encode_double_quoted_attribute(title);
        let url = encode_double_quoted_attribute(url);
        out += &format!(
            "<outline type=\"rss\" text=\"{title}\" title=\"{title}\" xmlUrl=\"{url}\"/>\n"
        );
    }
    out + "</body>\n</opml>\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_it_writes() {
        let url = "https://a.com/feed?a=1&b=\"2\"";
        let opml = write([("Salt & \"Pepper\" <3", url), ("Two", "https://b.com")]);
        assert_eq!(read(&opml).unwrap(), [url, "https://b.com"]);
    }

    #[test]
    fn reads_folders() {
        let opml = r#"<?xml version='1.0' encoding='UTF-8' ?>
<opml version="2.0"><head><title>x</title></head><body>
<outline text="News"><outline text="A" type="rss" xmlURL="https://a.com/feed"></outline>
<outline text="A again" xmlUrl="https://a.com/feed"/></outline></body></opml>"#;
        assert_eq!(read(opml).unwrap(), ["https://a.com/feed"]);
        assert!(read("<html></html>").is_err());
        assert!(read("hello").is_err());
    }
}
