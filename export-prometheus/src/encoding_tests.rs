// SPDX-License-Identifier: Apache-2.0
// Protocol tests transferred from the core recorder to the owning exporter.
use busbar_plugin_sdk::secure::SecureVec;
use metrics_exporter_prometheus::formatting as reference;

use super::encoding::{identifier, number, text, HELP, LABEL};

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

#[test]
fn number_formats_special_and_finite_values() {
    let fmt = |v: f64| {
        let mut out = SecureVec::new();
        number(&mut out, v);
        String::from_utf8(out.as_slice().to_vec()).expect("number is UTF-8")
    };
    for (v, expected) in [
        (f64::NAN, "NaN"),
        (-f64::NAN, "NaN"),
        (f64::from_bits(0x7ff8_0000_0000_0001), "NaN"),
        (f64::INFINITY, "+Inf"),
        (f64::NEG_INFINITY, "-Inf"),
        (0.0, "0"),
        (-0.0, "-0"),
        (1.0, "1"),
        (-42.0, "-42"),
        (0.5, "0.5"),
        (-1.25, "-1.25"),
        (0.1, "0.1"),
        (9_007_199_254_740_991.0, "9007199254740991"),
        (-9_007_199_254_740_991.0, "-9007199254740991"),
        (9_007_199_254_740_992.0, "9007199254740992"),
        (9_007_199_254_740_994.0, "9007199254740994"),
        (-9_007_199_254_740_992.0, "-9007199254740992"),
        (1e21, "1000000000000000000000"),
        (1.5e-7, "0.00000015"),
        (1e300, "1e300"),
        (-1e300, "-1e300"),
        (f64::MAX, "1.7976931348623157e308"),
        (f64::MIN_POSITIVE, "2.2250738585072014e-308"),
        (f64::from_bits(1), "5e-324"),
    ] {
        assert_eq!(fmt(v), expected, "{v:?}");
    }

    let mut out = SecureVec::new();
    out.extend_from_slice(b"val=");
    number(&mut out, 3.5);
    assert_eq!(out.as_slice(), b"val=3.5");
}

#[test]
fn non_utf8_text_replaces_invalid_sequences_and_escapes_valid_bytes() {
    for (raw, label_expected, help_expected) in [
        (b"\xff".as_slice(), "\u{fffd}", "\u{fffd}"),
        (b"a\xffb", "a\u{fffd}b", "a\u{fffd}b"),
        (b"\xc3(", "\u{fffd}(", "\u{fffd}("),
        (b"\xe2\x82", "\u{fffd}", "\u{fffd}"),
        (b"\xff\xfe", "\u{fffd}\u{fffd}", "\u{fffd}\u{fffd}"),
        (
            b"a\xff\"b\\c\nd",
            "a\u{fffd}\\\"b\\\\c\\nd",
            "a\u{fffd}\"b\\\\c\\nd",
        ),
    ] {
        let mut label_out = SecureVec::new();
        assert!(text(&mut label_out, raw, LABEL), "label {raw:?}");
        assert_eq!(label_out.as_slice(), label_expected.as_bytes());

        let mut help_out = SecureVec::new();
        assert!(text(&mut help_out, raw, HELP), "help {raw:?}");
        assert_eq!(help_out.as_slice(), help_expected.as_bytes());
    }
}

#[test]
fn clean_ascii_inputs_use_zero_copy_fast_path() {
    for s in [
        b"".as_slice(),
        b"a",
        b"busbar_ok",
        b"busbar:ok",
        b":colon",
        b"_9",
    ] {
        let mut out = SecureVec::new();
        assert!(!identifier(&mut out, s, true), "metric {s:?}");
        assert!(out.is_empty());
    }
    for s in [b"".as_slice(), b"a", b"busbar_ok", b"_9"] {
        let mut out = SecureVec::new();
        assert!(!identifier(&mut out, s, false), "label key {s:?}");
        assert!(out.is_empty());
    }
    let mut out = SecureVec::new();
    assert!(identifier(&mut out, b"busbar:ok", false));
    assert_eq!(out.as_slice(), b"busbar_ok");

    for s in [b"".as_slice(), b"plain", b"abc_123:/-."] {
        let mut out = SecureVec::new();
        assert!(!text(&mut out, s, LABEL), "label {s:?}");
        assert!(out.is_empty());
    }
    for s in [b"".as_slice(), b"plain", b"quoted \"ok\""] {
        let mut out = SecureVec::new();
        assert!(!text(&mut out, s, HELP), "help {s:?}");
        assert!(out.is_empty());
    }
}
