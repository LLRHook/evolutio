use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolEvent {
    Say(String),
    List {
        path: String,
    },
    Read {
        path: String,
        lines: Option<(usize, usize)>,
    },
    Find {
        text: String,
        path: String,
    },
    Write {
        path: String,
        content: String,
    },
    Change {
        path: String,
        old: String,
        new: String,
    },
    Remove {
        path: String,
    },
    Vendor {
        package: String,
        file: String,
        as_path: String,
    },
    Try,
    Build,
    Ask(String),
    Done {
        title: String,
        summary: String,
    },
    Error(String),
}

enum State {
    Idle,
    InInline {
        tag: InlineTag,
        title: String,
        buf: String,
    },
    InWrite {
        path: String,
        content: String,
    },
    InChange {
        path: String,
        stage: ChangeStage,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlineTag {
    Say,
    Ask,
    Done,
}

impl InlineTag {
    fn closing(self) -> &'static str {
        match self {
            InlineTag::Say => "</say>",
            InlineTag::Ask => "</ask>",
            InlineTag::Done => "</done>",
        }
    }

    fn name(self) -> &'static str {
        match self {
            InlineTag::Say => "say",
            InlineTag::Ask => "ask",
            InlineTag::Done => "done",
        }
    }
}

enum ChangeStage {
    WaitingOld,
    InOld(String),
    WaitingNew(String),
    InNew { old: String, new: String },
    WaitingClose { old: String, new: String },
}

pub struct ProtocolParser {
    state: State,
    utf8_pending: Vec<u8>,
    line_buf: String,
}

impl Default for ProtocolParser {
    fn default() -> Self {
        Self::new()
    }
}

impl ProtocolParser {
    pub fn new() -> Self {
        Self {
            state: State::Idle,
            utf8_pending: Vec::new(),
            line_buf: String::new(),
        }
    }

    /// Feeds arbitrary bytes (even splitting multi-byte UTF-8 characters across chunks).
    pub fn feed_bytes(&mut self, bytes: &[u8]) -> Vec<ProtocolEvent> {
        let mut out = Vec::new();
        if bytes.is_empty() {
            return out;
        }
        self.utf8_pending.extend_from_slice(bytes);
        loop {
            match std::str::from_utf8(&self.utf8_pending) {
                Ok(valid) => {
                    let s = valid.to_string();
                    self.utf8_pending.clear();
                    out.extend(self.feed_str(&s));
                    break;
                }
                Err(err) => {
                    let valid_up_to = err.valid_up_to();
                    if valid_up_to > 0 {
                        let s = std::str::from_utf8(&self.utf8_pending[..valid_up_to])
                            .unwrap()
                            .to_string();
                        self.utf8_pending.drain(..valid_up_to);
                        out.extend(self.feed_str(&s));
                    }
                    if let Some(err_len) = err.error_len() {
                        // Invalid UTF-8 byte sequence: replace with U+FFFD and keep going.
                        self.utf8_pending.drain(..err_len);
                        out.extend(self.feed_str("\u{FFFD}"));
                    } else {
                        // Incomplete trailing multi-byte sequence: wait for next chunk.
                        break;
                    }
                }
            }
        }
        out
    }

    /// Feeds a UTF-8 string chunk of any length (including 1 char/byte at a time).
    pub fn feed_str(&mut self, chunk: &str) -> Vec<ProtocolEvent> {
        let mut events = Vec::new();
        let mut rest = chunk;

        while let Some(nl_idx) = rest.find('\n') {
            let segment = &rest[..nl_idx];
            if self.line_buf.is_empty() {
                let line = segment.strip_suffix('\r').unwrap_or(segment);
                self.process_line(line, &mut events);
            } else {
                self.line_buf.push_str(segment);
                let line = std::mem::take(&mut self.line_buf);
                let clean = line.strip_suffix('\r').unwrap_or(&line);
                self.process_line(clean, &mut events);
            }
            rest = &rest[nl_idx + 1..];
        }

        if !rest.is_empty() {
            self.line_buf.push_str(rest);
        }

        events
    }

    /// Call at end of stream to flush the final line and detect any unclosed tags.
    pub fn finish(&mut self) -> Vec<ProtocolEvent> {
        let mut events = Vec::new();
        if !self.utf8_pending.is_empty() {
            let lossy = String::from_utf8_lossy(&self.utf8_pending).into_owned();
            self.utf8_pending.clear();
            events.extend(self.feed_str(&lossy));
        }
        if !self.line_buf.is_empty() {
            let line = std::mem::take(&mut self.line_buf);
            let clean = line.strip_suffix('\r').unwrap_or(&line);
            self.process_line(clean, &mut events);
        }

        match std::mem::replace(&mut self.state, State::Idle) {
            State::Idle => {}
            State::InInline { tag, .. } => {
                events.push(ProtocolEvent::Error(format!(
                    "Unclosed <{}> tag before end of reply.",
                    tag.name()
                )));
            }
            State::InWrite { path, .. } => {
                events.push(ProtocolEvent::Error(format!(
                    "Unclosed <write path=\"{path}\"> tag before end of reply. Put </write> on its own line."
                )));
            }
            State::InChange { path, .. } => {
                events.push(ProtocolEvent::Error(format!(
                    "Unclosed <change path=\"{path}\"> tag before end of reply. Put </old>, </new> and </change> on their own lines."
                )));
            }
        }
        events
    }

    fn process_line(&mut self, line: &str, events: &mut Vec<ProtocolEvent>) {
        match &mut self.state {
            State::Idle => self.process_idle_line(line, events),
            State::InInline { tag, title, buf } => {
                let closing = tag.closing();
                if let Some(idx) = find_closing_tag(line, closing) {
                    if !buf.is_empty() {
                        buf.push('\n');
                    }
                    buf.push_str(&line[..idx]);
                    let text = buf.trim().to_string();
                    let tag_copy = *tag;
                    let title_copy = std::mem::take(title);
                    self.state = State::Idle;
                    emit_inline(tag_copy, title_copy, text, events);
                } else {
                    if !buf.is_empty() {
                        buf.push('\n');
                    }
                    buf.push_str(line);
                }
            }
            State::InWrite { path, content } => {
                if line.trim().eq_ignore_ascii_case("</write>") {
                    let path_owned = std::mem::take(path);
                    let content_owned = std::mem::take(content);
                    self.state = State::Idle;
                    events.push(ProtocolEvent::Write {
                        path: path_owned,
                        content: content_owned,
                    });
                } else {
                    content.push_str(line);
                    content.push('\n');
                }
            }
            State::InChange { path, stage } => {
                let trimmed = line.trim();
                match stage {
                    ChangeStage::WaitingOld => {
                        if trimmed.is_empty() {
                            return;
                        }
                        if trimmed.eq_ignore_ascii_case("<old>") {
                            *stage = ChangeStage::InOld(String::new());
                        } else {
                            let p = std::mem::take(path);
                            self.state = State::Idle;
                            events.push(ProtocolEvent::Error(format!(
                                "Expected <old> inside <change path=\"{p}\">, found: {trimmed}"
                            )));
                        }
                    }
                    ChangeStage::InOld(buf) => {
                        if trimmed.eq_ignore_ascii_case("</old>") {
                            let old = std::mem::take(buf);
                            *stage = ChangeStage::WaitingNew(old);
                        } else {
                            if !buf.is_empty() {
                                buf.push('\n');
                            }
                            buf.push_str(line);
                        }
                    }
                    ChangeStage::WaitingNew(old) => {
                        if trimmed.is_empty() {
                            return;
                        }
                        if trimmed.eq_ignore_ascii_case("<new>") {
                            let old_owned = std::mem::take(old);
                            *stage = ChangeStage::InNew {
                                old: old_owned,
                                new: String::new(),
                            };
                        } else {
                            let p = std::mem::take(path);
                            self.state = State::Idle;
                            events.push(ProtocolEvent::Error(format!(
                                "Expected <new> after </old> inside <change path=\"{p}\">, found: {trimmed}"
                            )));
                        }
                    }
                    ChangeStage::InNew { old, new } => {
                        if trimmed.eq_ignore_ascii_case("</new>") {
                            let old_owned = std::mem::take(old);
                            let new_owned = std::mem::take(new);
                            *stage = ChangeStage::WaitingClose {
                                old: old_owned,
                                new: new_owned,
                            };
                        } else {
                            if !new.is_empty() {
                                new.push('\n');
                            }
                            new.push_str(line);
                        }
                    }
                    ChangeStage::WaitingClose { old, new } => {
                        if trimmed.is_empty() {
                            return;
                        }
                        if trimmed.eq_ignore_ascii_case("</change>") {
                            let path_owned = std::mem::take(path);
                            let old_owned = std::mem::take(old);
                            let new_owned = std::mem::take(new);
                            self.state = State::Idle;
                            events.push(ProtocolEvent::Change {
                                path: path_owned,
                                old: old_owned,
                                new: new_owned,
                            });
                        } else {
                            let p = std::mem::take(path);
                            self.state = State::Idle;
                            events.push(ProtocolEvent::Error(format!(
                                "Expected </change> after </new> inside <change path=\"{p}\">, found: {trimmed}"
                            )));
                        }
                    }
                }
            }
        }
    }

    fn process_idle_line(&mut self, line: &str, events: &mut Vec<ProtocolEvent>) {
        let trimmed = line.trim_start_matches([' ', '\t']);
        if !trimmed.starts_with('<') {
            return;
        }
        // Only treat `<` followed by ASCII alphabetic char or `/` as a protocol tag candidate.
        let second = trimmed.as_bytes().get(1).copied();
        if !matches!(second, Some(b'a'..=b'z' | b'A'..=b'Z' | b'/')) {
            return;
        }

        // Stray closing tags at top level.
        if let Some(rest) = trimmed.strip_prefix("</") {
            let name = rest
                .split(['>', ' ', '\t'])
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if is_known_tag(&name) || matches!(name.as_str(), "old" | "new") {
                events.push(ProtocolEvent::Error(format!(
                    "Unexpected closing tag </{name}> with no matching opening tag."
                )));
            }
            return;
        }

        let Some(parsed) = parse_opening_tag(trimmed) else {
            events.push(ProtocolEvent::Error(format!(
                "Malformed tag syntax: {}",
                truncate_for_error(trimmed)
            )));
            return;
        };

        let tag_name = parsed.name.to_ascii_lowercase();
        let attrs = parsed.attrs;
        let self_closing = parsed.self_closing;
        let rest_after_open = parsed.rest;

        match tag_name.as_str() {
            "say" => {
                if self_closing {
                    events.push(ProtocolEvent::Say(String::new()));
                } else if let Some(idx) = find_closing_tag(rest_after_open, "</say>") {
                    events.push(ProtocolEvent::Say(
                        rest_after_open[..idx].trim().to_string(),
                    ));
                } else {
                    self.state = State::InInline {
                        tag: InlineTag::Say,
                        title: String::new(),
                        buf: rest_after_open.to_string(),
                    };
                }
            }
            "ask" => {
                if self_closing {
                    events.push(ProtocolEvent::Error(
                        "<ask> needs a question inside it.".to_string(),
                    ));
                } else if let Some(idx) = find_closing_tag(rest_after_open, "</ask>") {
                    events.push(ProtocolEvent::Ask(
                        rest_after_open[..idx].trim().to_string(),
                    ));
                } else {
                    self.state = State::InInline {
                        tag: InlineTag::Ask,
                        title: String::new(),
                        buf: rest_after_open.to_string(),
                    };
                }
            }
            "done" => {
                let title = attrs
                    .get("title")
                    .cloned()
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| "New version".to_string());
                if self_closing {
                    events.push(ProtocolEvent::Done {
                        title,
                        summary: String::new(),
                    });
                } else if let Some(idx) = find_closing_tag(rest_after_open, "</done>") {
                    events.push(ProtocolEvent::Done {
                        title,
                        summary: rest_after_open[..idx].trim().to_string(),
                    });
                } else {
                    self.state = State::InInline {
                        tag: InlineTag::Done,
                        title,
                        buf: rest_after_open.to_string(),
                    };
                }
            }
            "list" => {
                let path = attrs.get("path").cloned().unwrap_or_default();
                events.push(ProtocolEvent::List { path });
            }
            "read" => {
                let Some(path) = attrs.get("path").cloned().filter(|p| !p.is_empty()) else {
                    events.push(ProtocolEvent::Error(
                        "<read> requires a path attribute.".to_string(),
                    ));
                    return;
                };
                let lines = match attrs.get("lines") {
                    None => None,
                    Some(raw) => match parse_line_range(raw) {
                        Ok(r) => Some(r),
                        Err(msg) => {
                            events.push(ProtocolEvent::Error(msg));
                            return;
                        }
                    },
                };
                events.push(ProtocolEvent::Read { path, lines });
            }
            "find" => {
                let Some(text) = attrs.get("text").cloned().filter(|t| !t.is_empty()) else {
                    events.push(ProtocolEvent::Error(
                        "<find> requires a text attribute.".to_string(),
                    ));
                    return;
                };
                let path = attrs.get("path").cloned().unwrap_or_default();
                events.push(ProtocolEvent::Find { text, path });
            }
            "remove" => {
                let Some(path) = attrs.get("path").cloned().filter(|p| !p.is_empty()) else {
                    events.push(ProtocolEvent::Error(
                        "<remove> requires a path attribute.".to_string(),
                    ));
                    return;
                };
                events.push(ProtocolEvent::Remove { path });
            }
            "vendor" => {
                let package = attrs.get("package").cloned().unwrap_or_default();
                let file = attrs.get("file").cloned().unwrap_or_default();
                let as_path = attrs.get("as").cloned().unwrap_or_default();
                if package.is_empty() || file.is_empty() || as_path.is_empty() {
                    events.push(ProtocolEvent::Error(
                        "<vendor> requires package, file, and as attributes.".to_string(),
                    ));
                    return;
                }
                events.push(ProtocolEvent::Vendor {
                    package,
                    file,
                    as_path,
                });
            }
            "try" => {
                events.push(ProtocolEvent::Try);
            }
            "build" => {
                events.push(ProtocolEvent::Build);
            }
            "write" => {
                if self_closing {
                    events.push(ProtocolEvent::Error(
                        "<write> cannot be self-closing; put file contents between <write path=\"...\"> and </write>."
                            .to_string(),
                    ));
                    return;
                }
                let Some(path) = attrs.get("path").cloned().filter(|p| !p.is_empty()) else {
                    events.push(ProtocolEvent::Error(
                        "<write> requires a path attribute.".to_string(),
                    ));
                    return;
                };
                // Generous: if the model placed content on the same line after <write path="...">, keep it.
                let mut content = String::new();
                if !rest_after_open.is_empty() {
                    if let Some(idx) = find_closing_tag(rest_after_open, "</write>") {
                        events.push(ProtocolEvent::Write {
                            path,
                            content: rest_after_open[..idx].to_string(),
                        });
                        return;
                    }
                    content.push_str(rest_after_open);
                    content.push('\n');
                }
                self.state = State::InWrite { path, content };
            }
            "change" => {
                if self_closing {
                    events.push(ProtocolEvent::Error(
                        "<change> cannot be self-closing; include <old>...</old> and <new>...</new>."
                            .to_string(),
                    ));
                    return;
                }
                let Some(path) = attrs.get("path").cloned().filter(|p| !p.is_empty()) else {
                    events.push(ProtocolEvent::Error(
                        "<change> requires a path attribute.".to_string(),
                    ));
                    return;
                };
                self.state = State::InChange {
                    path,
                    stage: ChangeStage::WaitingOld,
                };
            }
            other => {
                events.push(ProtocolEvent::Error(format!(
                    "Unknown tag <{other}>. Supported tags: say, list, read, find, write, change, remove, vendor, try, build, ask, done."
                )));
            }
        }
    }
}

fn emit_inline(tag: InlineTag, title: String, text: String, events: &mut Vec<ProtocolEvent>) {
    match tag {
        InlineTag::Say => events.push(ProtocolEvent::Say(text)),
        InlineTag::Ask => events.push(ProtocolEvent::Ask(text)),
        InlineTag::Done => events.push(ProtocolEvent::Done {
            title,
            summary: text,
        }),
    }
}

fn is_known_tag(name: &str) -> bool {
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

fn find_closing_tag(haystack: &str, needle: &str) -> Option<usize> {
    let lower = haystack.to_ascii_lowercase();
    lower.find(needle)
}

struct ParsedTag<'a> {
    name: String,
    attrs: BTreeMap<String, String>,
    self_closing: bool,
    rest: &'a str,
}

fn parse_opening_tag(line: &str) -> Option<ParsedTag<'_>> {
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
        // Parse attribute name.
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
            let val_start = i;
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
            let _ = val_start;
            i += 1;
            unescape_xml_attr(&out)
        } else {
            // Unquoted attribute value (generous for weaker models).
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

fn parse_line_range(raw: &str) -> Result<(usize, usize), String> {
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

fn truncate_for_error(s: &str) -> String {
    if s.chars().count() > 80 {
        let head: String = s.chars().take(80).collect();
        format!("{head}...")
    } else {
        s.to_string()
    }
}
