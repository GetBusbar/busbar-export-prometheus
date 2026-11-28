// SPDX-License-Identifier: Apache-2.0
// Protocol tests transferred from the core recorder to the owning exporter.
use busbar_plugin_sdk::secure::SecureVec;
use metrics_exporter_prometheus::formatting as reference;

use super::encoding::{identifier, text, HELP, LABEL};

/// What the exposition writes for `s`: what `spell` appended, or `s` itself when it wrote nothing.
fn spelled(s: &str, spell: impl FnOnce(&mut SecureVec, &[u8]) -> bool) -> String {
    let mut out = SecureVec::new();
    let written = spell(&mut out, s.as_bytes());
    assert_eq!(written, !out.is_empty(), "wrote nothing yet answered true");
    let bytes = if written {
        out.as_slice()
    } else {
        s.as_bytes()
    };
    String::from_utf8(bytes.to_vec()).expect("text")
}

/// `s` as a metric name (`colon`) or a label key.
pub(crate) fn sanitized(s: &str, colon: bool) -> String {
    spelled(s, |out, bytes| identifier(out, bytes, colon))
}

/// `s` as a label value (`quotes`) or a help text.
pub(crate) fn escaped(s: &str, quotes: bool) -> String {
    spelled(s, |out, bytes| {
        text(out, bytes, if quotes { LABEL } else { HELP })
    })
}

// Decode the protocol grammar independently of either exporter sanitizer. Family label values
// are already escaped; a Prometheus text consumer must recover the original recorder identity.
fn decode_escaped(value: &str, quotes: bool) -> String {
    let mut decoded = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => decoded.push(match chars.next().expect("complete escape") {
                '\\' => '\\',
                'n' => '\n',
                '"' if quotes => '"',
                other => panic!("invalid escape: {other:?}"),
            }),
            '\n' => panic!("unescaped newline"),
            '"' if quotes => panic!("unescaped label quote"),
            other => decoded.push(other),
        }
    }
    decoded
}

#[test]
fn raw_values_escape_once_and_roundtrip_through_the_protocol() {
    // Explicit wire expectations cover slash runs, slash-before-quote/newline, and literal \\n.
    for (raw, label, help) in [
        ("", "", ""),
        ("plain", "plain", "plain"),
        ("a\"b", "a\\\"b", "a\"b"),
        ("a\\b", "a\\\\b", "a\\\\b"),
        ("a\\\\b", "a\\\\\\\\b", "a\\\\\\\\b"),
        ("a\\\"b", "a\\\\\\\"b", "a\\\\\"b"),
        ("a\\nb", "a\\\\nb", "a\\\\nb"),
        ("line\nfeed", "line\\nfeed", "line\\nfeed"),
        ("trailing\\", "trailing\\\\", "trailing\\\\"),
        ("\\\\\\", "\\\\\\\\\\\\", "\\\\\\\\\\\\"),
        ("\\\n", "\\\\\\n", "\\\\\\n"),
        ("ünï\"cødé\\", "ünï\\\"cødé\\\\", "ünï\"cødé\\\\"),
    ] {
        assert_eq!(escaped(raw, true), label, "label: {raw:?}");
        assert_eq!(escaped(raw, false), help, "help: {raw:?}");
        assert_eq!(decode_escaped(label, true), raw);
        assert_eq!(decode_escaped(help, false), raw);
    }
}

#[test]
fn metric_and_label_names_keep_existing_sanitization() {
    for s in [
        "busbar_ok",
        "busbar:ok",
        "9lead",
        ".1",
        "-9",
        "é1",
        "a.b-c",
        ":colon",
        "ü",
        "",
    ] {
        assert_eq!(
            sanitized(s, true),
            reference::sanitize_metric_name(s),
            "{s:?}"
        );
        assert_eq!(
            sanitized(s, false),
            reference::sanitize_label_key(s),
            "{s:?}"
        );
    }
}

#[test]
fn a_digit_after_an_invalid_first_sequence_is_kept() {
    for (raw, expected) in [
        (b"\xff9".as_slice(), "_9"),
        (b"\xff\xfe9", "__9"),
        (b".\xff9", "__9"),
    ] {
        for colon in [true, false] {
            let mut out = SecureVec::new();
            assert!(identifier(&mut out, raw, colon), "{raw:?}");
            assert_eq!(out.as_slice(), expected.as_bytes(), "{raw:?}");
        }
    }
}
