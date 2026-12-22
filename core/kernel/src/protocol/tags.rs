use std::collections::BTreeMap;

pub(crate) struct ParsedTag<'a> {
    pub name: String,
    pub attrs: BTreeMap<String, String>,
    pub self_closing: bool,
    pub rest: &'a str,
}

pub(crate) fn is_known_tag(name: &str) -> bool {
    matches!(
        name,
        "say"
            | "list"
            | "read"
            | "find"
            | "write"
            | "change"
            | "remove"
            | "vendor"
            | "try"
            | "build"
            | "ask"
            | "done"
    )
}

pub(crate) fn find_closing_tag(haystack: &str, needle: &str) -> Option<usize> {
    haystack.to_ascii_lowercase().find(needle)
}

pub(crate) fn parse_opening_tag(line: &str) -> Option<ParsedTag<'_>> {
    let bytes = line.as_bytes();
    if bytes.first() != Some(&b'<') {
        return None;
    }
    let mut i = 1;
    let name_start = i;
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-')
    {
        i += 1;
    }
    if i == name_start {
        return None;
    }
    let name = line[name_start..i].to_string();
    let mut attrs = BTreeMap::new();
    let mut self_closing = false;

    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        if bytes[i] == b'>' {
            i += 1;
            break;
        }
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'>' {
            self_closing = true;
            i += 2;
            break;
        }
        let key_start = i;
        while i < bytes.len()
            && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-')
        {
            i += 1;
        }
        if i == key_start {
            return None;
        }
        let key = line[key_start..i].to_ascii_lowercase();

        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            return None;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        let quote = bytes[i];
        let val = if quote == b'"' || quote == b'\'' {
            i += 1;
            let mut out = String::new();
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == quote {
                    closed = true;
                    break;
                }
                if bytes[i] == b'\\' && i + 1 < bytes.len() && bytes[i + 1] == quote {
                    out.push(quote as char);
                    i += 2;
                    continue;
                }
                let ch = line[i..].chars().next()?;
                out.push(ch);
                i += ch.len_utf8();
            }
            if !closed {
                return None;
            }
            i += 1;
            unescape_xml_attr(&out)
        } else {
            let val_start = i;
            while i < bytes.len()
                && !bytes[i].is_ascii_whitespace()
                && bytes[i] != b'>'
                && !(bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'>')
            {
                i += 1;
            }
            unescape_xml_attr(&line[val_start..i])
        };
        attrs.insert(key, val);
    }

    Some(ParsedTag {
        name,
        attrs,
        self_closing,
        rest: &line[i..],
    })
}

fn unescape_xml_attr(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

pub(crate) fn parse_line_range(raw: &str) -> Result<(usize, usize), String> {
    let trimmed = raw.trim();
    if let Some((a, b)) = trimmed.split_once('-') {
        let start = a
            .trim()
            .parse::<usize>()
            .map_err(|_| format!("Invalid lines range '{raw}'. Use lines=\"1-200\"."))?;
        let end = b
            .trim()
            .parse::<usize>()
            .map_err(|_| format!("Invalid lines range '{raw}'. Use lines=\"1-200\"."))?;
        if start == 0 || end < start {
            return Err(format!(
                "Invalid lines range '{raw}'. Start must be >= 1 and <= end."
            ));
        }
        Ok((start, end))
    } else {
        let single = trimmed
            .parse::<usize>()
            .map_err(|_| format!("Invalid lines range '{raw}'. Use lines=\"1-200\"."))?;
        if single == 0 {
            return Err("Line numbers start at 1.".to_string());
        }
        Ok((single, single))
    }
}

/// If an entire `<write>` body is wrapped in a single Markdown fenced code block, strip the outer fences.
pub(crate) fn strip_single_outer_code_fence(content: String) -> String {
    let lines: Vec<&str> = content.lines().collect();
    if lines.len() < 2 {
        return content;
    }
    let first = lines[0].trim();
    let last = lines[lines.len() - 1].trim();
    if !first.starts_with("```") || last != "```" {
        return content;
    }
    // Only strip if there are no inner fence lines (so Markdown files with code blocks stay intact).
    if lines[1..lines.len() - 1]
        .iter()
        .any(|l| l.trim().starts_with("```"))
    {
        return content;
    }
    let mut out = lines[1..lines.len() - 1].join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

pub(crate) fn truncate_for_error(s: &str) -> String {
    if s.chars().count() > 80 {
        let head: String = s.chars().take(80).collect();
        format!("{head}...")
    } else {
        s.to_string()
    }
}
