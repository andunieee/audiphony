use jiff::{Timestamp, tz::TimeZone};

/// `1:02:03` or `2:03`.
pub fn clock(ms: u64) -> String {
    let secs = ms / 1000;
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// `1 h 5 min`.
pub fn length(ms: u64) -> String {
    let mins = (ms / 60_000).max(1);
    match (mins / 60, mins % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

pub fn bytes(n: u64) -> String {
    match n {
        0..1_000 => format!("{n} B"),
        1_000..1_000_000 => format!("{} kB", n / 1_000),
        1_000_000..1_000_000_000 => format!("{:.1} MB", n as f64 / 1e6),
        _ => format!("{:.2} GB", n as f64 / 1e9),
    }
}

/// `1.25×`.
pub fn speed(percent: u16) -> String {
    let speed = format!("{:.2}", f64::from(percent) / 100.);
    format!("{}×", speed.trim_end_matches('0').trim_end_matches('.'))
}

/// `3 Jan`, with the year when it is not this one, or `today`.
pub fn day(at: u64) -> String {
    let zone = TimeZone::system();
    let Ok(at) = Timestamp::from_second(at as i64) else {
        return String::new();
    };
    let (date, today) = (
        at.to_zoned_datetime(zone.clone()).date(),
        Timestamp::now().to_zoned_datetime(zone).date(),
    );
    if date == today {
        "Today".into()
    } else if date.tomorrow().ok() == Some(today) {
        "Yesterday".into()
    } else if date.year() == today.year() {
        date.strftime("%-d %b").to_string()
    } else {
        date.strftime("%-d %b %Y").to_string()
    }
}

pub fn time(at: u64) -> String {
    Timestamp::from_second(at as i64)
        .map(|at| {
            at.to_zoned_datetime(TimeZone::system())
                .strftime("%H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

pub fn markdown_to_text(markdown: &str) -> String {
    let mut html = String::new();
    let events = pulldown_cmark::Parser::new(markdown).map(|event| match event {
        pulldown_cmark::Event::SoftBreak => pulldown_cmark::Event::HardBreak,
        event => event,
    });
    pulldown_cmark::html::push_html(&mut html, events);
    html_to_text(&html)
}

/// The text of an HTML fragment, with its paragraphs.
pub fn html_to_text(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    // Plain text notes keep their own line breaks.
    let plain = !html.contains("<p") && !html.contains("<br") && !html.contains("<li");
    let push = |text: &str, out: &mut String| {
        for c in html_escape::decode_html_entities(text).chars() {
            if plain && c == '\n' {
                out.push('\n');
            } else if !c.is_whitespace() {
                out.push(c);
            } else if !out.ends_with([' ', '\n']) {
                out.push(' ');
            }
        }
    };
    while let Some(start) = rest.find('<') {
        push(&rest[..start], &mut out);
        let Some(end) = rest[start..].find('>') else {
            rest = "";
            break;
        };
        let tag = rest[start + 1..start + end].trim_start_matches('/');
        let name = tag.split([' ', '/', '\n']).next().unwrap_or(tag);
        rest = &rest[start + end + 1..];
        match name.to_ascii_lowercase().as_str() {
            "p" | "ul" | "ol" | "div" | "h1" | "h2" | "h3" | "h4" | "blockquote" => {
                out.push_str("\n\n")
            }
            "br" | "tr" => out.push('\n'),
            "li" if !tag.is_empty() && !out.ends_with("• ") => out.push_str("\n• "),
            "script" | "style" => {
                rest = rest.split_once("</").map_or("", |(_, rest)| {
                    rest.split_once('>').map_or("", |(_, rest)| rest)
                });
            }
            _ => {}
        }
    }
    push(rest, &mut out);
    let mut text = String::new();
    let mut blank = true;
    for line in out.lines().map(str::trim) {
        if line.is_empty() || line == "•" {
            blank = true;
            continue;
        }
        if !text.is_empty() {
            text.push_str(if blank { "\n\n" } else { "\n" });
        }
        text.push_str(line);
        blank = false;
    }
    text
}

/// Splits a text at the times in it, like `1:02:03`, which come with their milliseconds.
pub fn split_times(text: &str) -> Vec<(&str, Option<u64>)> {
    let is_part = |c: char| c.is_ascii_digit() || c == ':';
    let mut pieces = vec![];
    let (mut done, mut at) = (0, 0);
    while let Some(start) = text[at..].find(is_part).map(|i| at + i) {
        let rest = &text[start..];
        let end = start + rest.find(|c| !is_part(c)).unwrap_or(rest.len());
        let time = text[start..end].trim_end_matches(':');
        at = end;
        let before = text[..start].chars().next_back();
        let after = text[end..].trim_start().get(..2).unwrap_or("");
        let is_hour = ["am", "pm"].iter().any(|m| after.eq_ignore_ascii_case(m));
        let is_apart = before.is_none_or(|c| !c.is_alphanumeric() && !".,-+/".contains(c));
        let Some(ms) = time_ms(time).filter(|_| is_apart && !is_hour) else {
            continue;
        };
        if done < start {
            pieces.push((&text[done..start], None));
        }
        pieces.push((time, Some(ms)));
        done = start + time.len();
    }
    if done < text.len() {
        pieces.push((&text[done..], None));
    }
    pieces
}

fn time_ms(time: &str) -> Option<u64> {
    let parts: Vec<_> = time.split(':').collect();
    let (first, rest) = parts.split_first()?;
    if !(1..=2).contains(&rest.len()) || !(1..=3).contains(&first.len()) {
        return None;
    }
    let mut secs: u64 = first.parse().ok()?;
    for part in rest {
        let part = part
            .parse::<u64>()
            .ok()
            .filter(|n| part.len() == 2 && *n < 60);
        secs = secs * 60 + part?;
    }
    Some(secs * 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_times() {
        let times = |text| -> Vec<_> {
            let pieces = split_times(text);
            assert_eq!(pieces.iter().map(|(t, _)| *t).collect::<String>(), text);
            pieces.into_iter().filter_map(|(_, ms)| ms).collect()
        };
        assert_eq!(
            times("0:00 Hello\n(1:02:03) é 75:30: more"),
            [0, 3_723_000, 4_530_000]
        );
        assert_eq!(times("[12:34]–12:40"), [754_000, 760_000]);
        assert_eq!(
            times("at 10:30 am, 9:15PM, 1:2, 3:75, a1:23, 1:2:3:4, 2024-01"),
            [0; 0]
        );
        assert_eq!(times(""), [0; 0]);
    }

    #[test]
    fn formats() {
        assert_eq!(clock(3_723_000), "1:02:03");
        assert_eq!(clock(63_000), "1:03");
        assert_eq!(length(3_900_000), "1 h 5 min");
        assert_eq!(speed(100), "1×");
        assert_eq!(speed(125), "1.25×");
        assert_eq!(bytes(1_500_000), "1.5 MB");
    }

    #[test]
    fn reads_markdown() {
        assert_eq!(
            markdown_to_text("## Stories\n\nOne *two*\n[three](https://a.com) & four\n\n- a\n- b"),
            "Stories\n\nOne two\nthree & four\n\n• a\n• b"
        );
    }

    #[test]
    fn reads_html() {
        assert_eq!(
            html_to_text(
                "<p>One &amp; <b>two</b></p>\n<p>Three<br/>four</p><ul><li>a</li><li>b</li></ul>"
            ),
            "One & two\n\nThree\nfour\n\n• a\n• b"
        );
        assert_eq!(html_to_text("one\ntwo\n\n\nthree"), "one\ntwo\n\nthree");
        assert_eq!(html_to_text("a <b"), "a");
    }
}
