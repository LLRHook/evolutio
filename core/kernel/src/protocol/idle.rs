use super::tags::{
    find_closing_tag, is_known_tag, parse_line_range, parse_opening_tag, truncate_for_error,
};
use super::{ChangeStage, InlineTag, ProtocolEvent, ProtocolParser, State};

impl ProtocolParser {
    pub(super) fn process_idle_line(&mut self, line: &str, events: &mut Vec<ProtocolEvent>) {
        let trimmed = line.trim_start_matches([' ', '\t']);
        if !trimmed.starts_with('<') {
            return;
        }
        let second = trimmed.as_bytes().get(1).copied();
        if !matches!(second, Some(b'a'..=b'z' | b'A'..=b'Z' | b'/')) {
            return;
        }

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

        // Ignore reasoning blocks (<think>...</think> and <thinking>...</thinking>).
        if tag_name == "think" || tag_name == "thinking" {
            let closing = if tag_name == "think" {
                "</think>"
            } else {
                "</thinking>"
            };
            if self_closing {
                self.process_trailing(rest_after_open, events);
            } else if let Some(idx) = find_closing_tag(rest_after_open, closing) {
                self.process_trailing(&rest_after_open[idx + closing.len()..], events);
            } else {
                self.state = State::InThink { closing };
            }
            return;
        }

        match tag_name.as_str() {
            "say" => {
                if self_closing {
                    events.push(ProtocolEvent::Say(String::new()));
                    self.process_trailing(rest_after_open, events);
                } else if let Some(idx) = find_closing_tag(rest_after_open, "</say>") {
                    events.push(ProtocolEvent::Say(
                        rest_after_open[..idx].trim().to_string(),
                    ));
                    self.process_trailing(&rest_after_open[idx + "</say>".len()..], events);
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
                    self.process_trailing(&rest_after_open[idx + "</ask>".len()..], events);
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
                    self.process_trailing(rest_after_open, events);
                } else if let Some(idx) = find_closing_tag(rest_after_open, "</done>") {
                    events.push(ProtocolEvent::Done {
                        title,
                        summary: rest_after_open[..idx].trim().to_string(),
                    });
                    self.process_trailing(&rest_after_open[idx + "</done>".len()..], events);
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
                self.process_trailing(rest_after_open, events);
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
                self.process_trailing(rest_after_open, events);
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
                self.process_trailing(rest_after_open, events);
            }
            "remove" => {
                let Some(path) = attrs.get("path").cloned().filter(|p| !p.is_empty()) else {
                    events.push(ProtocolEvent::Error(
                        "<remove> requires a path attribute.".to_string(),
                    ));
                    return;
                };
                events.push(ProtocolEvent::Remove { path });
                self.process_trailing(rest_after_open, events);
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
                self.process_trailing(rest_after_open, events);
            }
            "try" => {
                events.push(ProtocolEvent::Try);
                self.process_trailing(rest_after_open, events);
            }
            "build" => {
                events.push(ProtocolEvent::Build);
                self.process_trailing(rest_after_open, events);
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

    fn process_trailing(&mut self, rest: &str, events: &mut Vec<ProtocolEvent>) {
        let trimmed = rest.trim_start_matches([' ', '\t']);
        if trimmed.starts_with('<') {
            self.process_idle_line(trimmed, events);
        }
    }
}
