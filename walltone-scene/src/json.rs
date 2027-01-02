//! JSON as Wallpaper Engine accepts it: a byte order mark, comments and stray commas are fine.

use serde_json::Value;

use crate::{Error, Result};

pub(crate) fn parse(bytes: &[u8]) -> Result<Value> {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim_start_matches('\u{feff}').trim_end_matches('\0');
    serde_json::from_str(text)
        .or_else(|e| serde_json::from_str(&tidy(text)).map_err(|_| e))
        .map_err(|e| Error::new(e.to_string()))
}

/// Drops comments, and commas with nothing behind them.
fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    // Where a comma was written that nothing has followed yet.
    let mut comma = None;
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('"', _) => {
                comma = None;
                out.push(c);
                while let Some(c) = chars.next() {
                    out.push(c);
                    match c {
                        '\\' => out.extend(chars.next()),
                        '"' => break,
                        _ => {}
                    }
                }
            }
            ('/', Some('/')) => while chars.next_if(|&c| c != '\n').is_some() {},
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if (last, c) == ('*', '/') {
                        break;
                    }
                    last = c;
                }
            }
            _ => {
                match c {
                    ',' => comma = Some(out.len()),
                    ']' | '}' => {
                        if let Some(at) = comma.take() {
                            out.remove(at);
                        }
                    }
                    c if c.is_whitespace() => {}
                    _ => comma = None,
                }
                out.push(c);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn forgives_what_wallpaper_engine_forgives() {
        let text = "\u{feff}{\"a\": [1, 2, /* three */ ], // rest\n \"b\": \"x,] // \\\" y\", }";
        assert_eq!(parse(text.as_bytes()).unwrap(), json!({"a": [1, 2], "b": "x,] // \" y"}));
        assert!(parse(b"{\"a\": ").is_err());
        assert!(parse(b"").is_err());
    }
}
