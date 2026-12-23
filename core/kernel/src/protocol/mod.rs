mod idle;
mod tags;

use self::tags::{
    find_closing_tag, is_known_tag, parse_opening_tag, strip_single_outer_code_fence,
};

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

pub(super) enum State {
    Idle,
    InThink {
        closing: &'static str,
    },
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
pub(super) enum InlineTag {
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

pub(super) enum ChangeStage {
    WaitingOld,
    InOld {
        buf: String,
        has_line: bool,
    },
    WaitingNew(String),
    InNew {
        old: String,
        buf: String,
        has_line: bool,
    },
    WaitingCloseOrNextOld {
        old: String,
        new: String,
    },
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

    /// If the parser is currently inside an open `<write path="...">` or `<change path="...">` block,
    /// returns `Some((kind, path))` so the wish loop can announce the action as soon as its tag arrives.
    pub fn active_block(&self) -> Option<(&'static str, &str)> {
        match &self.state {
            State::InWrite { path, .. } => Some(("write", path.as_str())),
            State::InChange { path, .. } => Some(("change", path.as_str())),
            _ => None,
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
                        self.utf8_pending.drain(..err_len);
                        out.extend(self.feed_str("\u{FFFD}"));
                    } else {
                        break;
                    }
                }
            }
        }
        out
    }

    /// Feeds a UTF-8 string chunk of any length.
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
            State::Idle | State::InThink { .. } => {}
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
            State::InThink { closing } => {
                let close_tag = *closing;
                if let Some(idx) = find_closing_tag(line, close_tag) {
                    let after = &line[idx + close_tag.len()..];
                    self.state = State::Idle;
                    if !after.trim().is_empty() {
                        self.process_idle_line(after, events);
                    }
                }
            }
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
                    let after = &line[idx + closing.len()..];
                    self.state = State::Idle;
                    emit_inline(tag_copy, title_copy, text, events);
                    if !after.trim().is_empty() {
                        self.process_idle_line(after, events);
                    }
                } else {
                    // Guard against an unclosed <say>/<ask>/<done> swallowing a subsequent protocol tag.
                    let trimmed = line.trim_start_matches([' ', '\t']);
                    if let Some(parsed) = parse_opening_tag(trimmed)
                        && is_known_tag(&parsed.name.to_ascii_lowercase())
                    {
                        let tag_name = tag.name();
                        self.state = State::Idle;
                        events.push(ProtocolEvent::Error(format!(
                            "Unclosed <{tag_name}> tag before <{}>.",
                            parsed.name
                        )));
                        self.process_idle_line(line, events);
                        return;
                    }
                    if !buf.is_empty() {
                        buf.push('\n');
                    }
                    buf.push_str(line);
                }
            }
            State::InWrite { path, content } => {
                let trimmed = line.trim();
                if trimmed.eq_ignore_ascii_case("</write>") {
                    let path_owned = std::mem::take(path);
                    let content_owned = strip_single_outer_code_fence(std::mem::take(content));
                    self.state = State::Idle;
                    events.push(ProtocolEvent::Write {
                        path: path_owned,
                        content: content_owned,
                    });
                    return;
                }
                // Guard against a missing </write> swallowing a subsequent top-level <write path="...">!
                if line.starts_with("<write ")
                    && let Some(parsed) = parse_opening_tag(line)
                    && parsed.name.eq_ignore_ascii_case("write")
                    && parsed.attrs.contains_key("path")
                {
                    let old_path = std::mem::take(path);
                    self.state = State::Idle;
                    events.push(ProtocolEvent::Error(format!(
                        "Unclosed <write path=\"{old_path}\"> before a new <write> tag. Put </write> on its own line."
                    )));
                    self.process_idle_line(line, events);
                    return;
                }
                content.push_str(line);
                content.push('\n');
            }
            State::InChange { .. } => self.process_change_line(line, events),
        }
    }

    fn process_change_line(&mut self, line: &str, events: &mut Vec<ProtocolEvent>) {
        let State::InChange { path, stage } = &mut self.state else {
            return;
        };
        let trimmed = line.trim();
        match stage {
            ChangeStage::WaitingOld => {
                if trimmed.is_empty() {
                    return;
                }
                if trimmed.eq_ignore_ascii_case("<old>") {
                    *stage = ChangeStage::InOld {
                        buf: String::new(),
                        has_line: false,
                    };
                } else if let Some(rest) = strip_tag_prefix_ci(trimmed, "<old>")
                    && let Some(end) = find_closing_tag(rest, "</old>")
                {
                    let old = rest[..end].to_string();
                    let tail = rest[end + "</old>".len()..].trim();
                    *stage = ChangeStage::WaitingNew(old);
                    if !tail.is_empty() {
                        let tail_owned = tail.to_string();
                        self.process_change_line(&tail_owned, events);
                    }
                } else {
                    let p = std::mem::take(path);
                    self.state = State::Idle;
                    events.push(ProtocolEvent::Error(format!(
                        "Expected <old> inside <change path=\"{p}\">, found: {trimmed}"
                    )));
                }
            }
            ChangeStage::InOld { buf, has_line } => {
                if trimmed.eq_ignore_ascii_case("</old>") {
                    let old = std::mem::take(buf);
                    *stage = ChangeStage::WaitingNew(old);
                } else {
                    if *has_line {
                        buf.push('\n');
                    }
                    buf.push_str(line);
                    *has_line = true;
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
                        buf: String::new(),
                        has_line: false,
                    };
                } else if let Some(rest) = strip_tag_prefix_ci(trimmed, "<new>")
                    && let Some(end) = find_closing_tag(rest, "</new>")
                {
                    let old_owned = std::mem::take(old);
                    let new_val = rest[..end].to_string();
                    let tail = rest[end + "</new>".len()..].trim();
                    *stage = ChangeStage::WaitingCloseOrNextOld {
                        old: old_owned,
                        new: new_val,
                    };
                    if !tail.is_empty() {
                        let tail_owned = tail.to_string();
                        self.process_change_line(&tail_owned, events);
                    }
                } else {
                    let p = std::mem::take(path);
                    self.state = State::Idle;
                    events.push(ProtocolEvent::Error(format!(
                        "Expected <new> after </old> inside <change path=\"{p}\">, found: {trimmed}"
                    )));
                }
            }
            ChangeStage::InNew { old, buf, has_line } => {
                if trimmed.eq_ignore_ascii_case("</new>") {
                    let old_owned = std::mem::take(old);
                    let new_owned = std::mem::take(buf);
                    *stage = ChangeStage::WaitingCloseOrNextOld {
                        old: old_owned,
                        new: new_owned,
                    };
                } else {
                    if *has_line {
                        buf.push('\n');
                    }
                    buf.push_str(line);
                    *has_line = true;
                }
            }
            ChangeStage::WaitingCloseOrNextOld { old, new } => {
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
                } else if trimmed.eq_ignore_ascii_case("<old>")
                    || strip_tag_prefix_ci(trimmed, "<old>").is_some()
                {
                    // Support multiple <old>/<new> pairs within one <change path="..."> block.
                    let path_clone = path.clone();
                    let old_owned = std::mem::take(old);
                    let new_owned = std::mem::take(new);
                    events.push(ProtocolEvent::Change {
                        path: path_clone,
                        old: old_owned,
                        new: new_owned,
                    });
                    *stage = ChangeStage::WaitingOld;
                    let line_owned = trimmed.to_string();
                    self.process_change_line(&line_owned, events);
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

fn strip_tag_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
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
