//! Lenient JSON reading for hand-edited configuration files.
//!
//! Files such as WindTerm's `user.sessions` are plain JSON, but people edit
//! them by hand and leave `//` comments or trailing commas behind. Strict
//! parsing is tried first; only when it fails are comments, trailing commas
//! and a UTF-8 byte-order mark removed (never inside strings) and the text
//! parsed again. If that also fails, the *original* error is returned so the
//! reported line/column match the file.

use serde_json::Value;

pub fn parse_lenient(text: &str) -> Result<Value, serde_json::Error> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    match serde_json::from_str(text) {
        Ok(v) => Ok(v),
        Err(original) => serde_json::from_str(&clean(text)).map_err(|_| original),
    }
}

/// Removes `//` and `/* */` comments and commas directly before `]` / `}`.
fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            '/' if chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = '\0';
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push('\n');
                    }
                    if prev == '*' && c == '/' {
                        break;
                    }
                    prev = c;
                }
                out.push(' ');
            }
            ']' | '}' => {
                // Drop a trailing comma (and the whitespace after it).
                let trimmed = out.trim_end_matches(|c: char| c.is_whitespace());
                if trimmed.ends_with(',') {
                    let keep = trimmed.len() - 1;
                    let tail: String = out[trimmed.len()..].to_string();
                    out.truncate(keep);
                    out.push_str(&tail);
                }
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_json_is_unchanged() {
        let v = parse_lenient(r#"[{"a": "x // not a comment", "b": 1}]"#).unwrap();
        assert_eq!(v[0]["a"], "x // not a comment");
    }

    #[test]
    fn comments_trailing_commas_and_bom() {
        let text = "\u{feff}[\n  // first\n  {\"a\": 1, /* inline */ \"b\": \"/*kept*/\",},\n]";
        let v = parse_lenient(text).unwrap();
        assert_eq!(v[0]["a"], 1);
        assert_eq!(v[0]["b"], "/*kept*/");
    }

    #[test]
    fn invalid_json_reports_original_position() {
        let err = parse_lenient("[\n{\"a\": }\n]").unwrap_err();
        assert_eq!(err.line(), 2);
    }
}
