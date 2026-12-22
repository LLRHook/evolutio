use evolutio::protocol::{ProtocolEvent, ProtocolParser};

const FULL_SAMPLE: &str = r#"Thinking outside tags: if x < 5 then edit carefully.
<say>Giving creatures a soft golden shimmer.</say>
<list path="game"/>
<read path="game/main.js" lines="10-80"/>
<find text="mutation" path="game"/>
<write path="game/rules/shimmer.js">
// Closing tag inside a JS string must NOT terminate the write block:
const marker = "</write>";
export default {
  name: "shimmer — 光",
  every: 2,
  apply(world) {
    return marker + " 🌊";
  }
};
</write>
<change path="game/laws.json">
<old>
  "light": 1.0,
</old>
<new>
  "light": 1.25,
</new>
</change>
<remove path="game/rules/old.js"/>
<vendor package="three@0.170.0" file="build/three.module.js" as="game/vendor/three.js"/>
<try/>
<build/>
<ask>Should the shimmer fade quickly?</ask>
<done title="Golden shimmer">Creatures now shimmer in golden light.</done>
"#;

fn parse_in_one(input: &str) -> Vec<ProtocolEvent> {
    let mut p = ProtocolParser::new();
    let mut out = p.feed_str(input);
    out.extend(p.finish());
    out
}

#[test]
fn parses_all_tags_and_ignores_closing_tags_inside_content() {
    let events = parse_in_one(FULL_SAMPLE);
    assert_eq!(events.len(), 12, "events: {events:#?}");
    assert_eq!(
        events[0],
        ProtocolEvent::Say("Giving creatures a soft golden shimmer.".to_string())
    );
    assert_eq!(
        events[1],
        ProtocolEvent::List {
            path: "game".to_string()
        }
    );
    assert_eq!(
        events[2],
        ProtocolEvent::Read {
            path: "game/main.js".to_string(),
            lines: Some((10, 80))
        }
    );
    assert_eq!(
        events[3],
        ProtocolEvent::Find {
            text: "mutation".to_string(),
            path: "game".to_string()
        }
    );
    match &events[4] {
        ProtocolEvent::Write { path, content } => {
            assert_eq!(path, "game/rules/shimmer.js");
            assert!(content.contains(r#"const marker = "</write>";"#));
            assert!(content.contains("光"));
            assert!(content.contains("🌊"));
        }
        other => panic!("expected Write, got {other:?}"),
    }
    assert_eq!(
        events[5],
        ProtocolEvent::Change {
            path: "game/laws.json".to_string(),
            old: "  \"light\": 1.0,".to_string(),
            new: "  \"light\": 1.25,".to_string(),
        }
    );
    assert_eq!(
        events[6],
        ProtocolEvent::Remove {
            path: "game/rules/old.js".to_string()
        }
    );
    assert_eq!(
        events[7],
        ProtocolEvent::Vendor {
            package: "three@0.170.0".to_string(),
            file: "build/three.module.js".to_string(),
            as_path: "game/vendor/three.js".to_string(),
        }
    );
    assert_eq!(events[8], ProtocolEvent::Try);
    assert_eq!(events[9], ProtocolEvent::Build);
    assert_eq!(
        events[10],
        ProtocolEvent::Ask("Should the shimmer fade quickly?".to_string())
    );
    assert_eq!(
        events[11],
        ProtocolEvent::Done {
            title: "Golden shimmer".to_string(),
            summary: "Creatures now shimmer in golden light.".to_string(),
        }
    );
}

#[test]
fn streaming_split_at_every_single_byte_position_including_multibyte_unicode() {
    let expected = parse_in_one(FULL_SAMPLE);
    let raw = FULL_SAMPLE.as_bytes();

    // 1. Feed 1 byte at a time (splits every tag and every multi-byte UTF-8 sequence!).
    let mut byte_parser = ProtocolParser::new();
    let mut one_by_one = Vec::new();
    for &b in raw {
        one_by_one.extend(byte_parser.feed_bytes(&[b]));
    }
    one_by_one.extend(byte_parser.finish());
    assert_eq!(one_by_one, expected);

    // 2. Every 2-way split at every single byte offset 0..=raw.len().
    for split in 0..=raw.len() {
        let mut p = ProtocolParser::new();
        let mut got = p.feed_bytes(&raw[..split]);
        got.extend(p.feed_bytes(&raw[split..]));
        got.extend(p.finish());
        assert_eq!(got, expected, "mismatch when split at byte {split}");
    }
}

#[test]
fn generous_formatting_crlf_spaces_single_quotes_multiline() {
    let messy = "  <say>\r\nLine one\r\nLine two</say>\r\n  <try />\r\n<read path='game/laws.json' lines='1-5' />\r\n<done title='Nice'>\r\nUpdated cleanly.\r\n</done>\r\n";
    let evs = parse_in_one(messy);
    assert_eq!(
        evs,
        vec![
            ProtocolEvent::Say("Line one\nLine two".to_string()),
            ProtocolEvent::Try,
            ProtocolEvent::Read {
                path: "game/laws.json".to_string(),
                lines: Some((1, 5)),
            },
            ProtocolEvent::Done {
                title: "Nice".to_string(),
                summary: "Updated cleanly.".to_string(),
            },
        ]
    );
}

#[test]
fn malformed_and_unclosed_tags_return_errors_never_partial_writes() {
    // Unclosed <write> must NEVER emit a partial Write event.
    let unclosed = "<write path=\"game/a.js\">\nconst x = 1;\n";
    let evs = parse_in_one(unclosed);
    assert_eq!(evs.len(), 1);
    assert!(matches!(evs[0], ProtocolEvent::Error(_)));

    // Unknown tag, missing attribute, broken change block.
    let broken = "<delete path=\"x\"/>\n<read/>\n<change path=\"game/a.js\">\n<old>\na\n</old>\n<wrong>\n</change>\n</write>\n";
    let evs = parse_in_one(broken);
    assert!(evs.iter().all(|e| matches!(e, ProtocolEvent::Error(_))));
    assert!(evs.len() >= 4, "got: {evs:#?}");
}

#[test]
fn handles_very_large_files_efficiently() {
    let mut big = String::with_capacity(2_200_000);
    big.push_str("<write path=\"game/big.txt\">\n");
    for i in 0..40_000 {
        big.push_str(&format!(
            "line-{i:05}-abcdefghijklmnopqrstuvwxyz0123456789\n"
        ));
    }
    big.push_str("</write>\n");

    let mut parser = ProtocolParser::new();
    let mut events = Vec::new();
    for chunk in big.as_bytes().chunks(4096) {
        events.extend(parser.feed_bytes(chunk));
    }
    events.extend(parser.finish());

    assert_eq!(events.len(), 1);
    match &events[0] {
        ProtocolEvent::Write { path, content } => {
            assert_eq!(path, "game/big.txt");
            assert_eq!(content.lines().count(), 40_000);
        }
        other => panic!("expected Write, got {other:?}"),
    }
}
