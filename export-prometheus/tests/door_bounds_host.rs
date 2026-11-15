// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The door's scrape bounds, driven through the real export door on the safe test host
//! (SDK-SAFE-TEST-HOST): `scrape` refuses a rendering past the export answer limit and a snapshot
//! missing a required text with words, and renders a present but empty text as empty. The serve
//! read hints stay in `door_bounds.rs` (they script the raw `snapshot.read` host slot).

use busbar_contract::abi::export::{self, ScrapeFamily, ScrapeIn};
use busbar_contract::abi::mechanism::call::Outcome;
use busbar_plugin_test::{Called, Export, Host, Image, List, Loans, Opened};

/// One label as the host lends it: `None` is an absent text, `Some(b"")` a present empty one.
#[derive(Clone, Copy)]
struct Label<'a> {
    key: Option<&'a [u8]>,
    value: Option<&'a [u8]>,
}

/// One sample as the host lends it.
#[derive(Clone)]
struct Sample<'a> {
    name: Option<&'a [u8]>,
    labels: Vec<Label<'a>>,
    value: Option<&'a [u8]>,
}

/// One counter family as the host lends it.
#[derive(Clone)]
struct Family<'a> {
    name: Option<&'a [u8]>,
    help: Option<&'a [u8]>,
    samples: Vec<Sample<'a>>,
}

/// A present text.
fn text(s: &[u8]) -> Option<&[u8]> {
    Some(s)
}

fn family<'a>(name: Option<&'a [u8]>, samples: &[Sample<'a>]) -> Family<'a> {
    Family {
        name,
        help: None,
        samples: samples.to_vec(),
    }
}

/// Lends `families` (each a counter) into the scrape's `in`.
fn lend(list: &mut List<ScrapeFamily>, families: &[Family<'_>]) {
    for f in families {
        list.push(|lf| {
            if let Some(name) = f.name {
                lf.name(name);
            }
            if let Some(help) = f.help {
                lf.help(help);
            }
            lf.kind(export::SCRAPE_KIND_COUNTER);
            lf.samples(|ls| {
                for s in &f.samples {
                    ls.push(|sample| {
                        if let Some(name) = s.name {
                            sample.name(name);
                        }
                        if let Some(value) = s.value {
                            sample.value(value);
                        }
                        sample.labels(|ll| {
                            for l in &s.labels {
                                ll.push(|label| {
                                    if let Some(key) = l.key {
                                        label.key(key);
                                    }
                                    if let Some(value) = l.value {
                                        label.value(value);
                                    }
                                });
                            }
                        });
                    });
                }
            });
        });
    }
}

/// An instance opened on its settings over a host that serves nothing; CLOSE runs on drop.
fn opened(host: &Host) -> Opened<Export> {
    host.open(
        Image::<Export>::linked(busbar_export_prometheus::door),
        "export.metrics",
        br#"{"buffer_seconds":60}"#,
    )
    .unwrap_or_else(|e| panic!("the instance opens: {e:?}"))
}

fn host() -> Host {
    Host::new(busbar_contract::services::test_caller_binding())
}

/// `scrape` of `families` into a `cap`-byte buffer on a fresh instance: the outcome, `written`,
/// `needed`, the error text, and the bytes the buffer holds after the call.
fn scrape(families: &[Family<'_>], cap: usize) -> (Outcome, usize, usize, String, Vec<u8>) {
    let host = host();
    let mut t = opened(&host);
    let mut input = Loans::<ScrapeIn>::new();
    input.families(|l| lend(l, families));
    let buf = input.buf(cap);
    let answered = match t.call::<{ export::slot::SCRAPE }>(input) {
        Called::Ready(a) => (
            a.outcome(),
            a.get(|o| o.written),
            a.get(|o| o.needed),
            a.error()
                .map(|e| String::from_utf8_lossy(e).into_owned())
                .unwrap_or_default(),
            a.read(&buf).to_vec(),
        ),
        Called::Pending(p) => {
            p.leak_loans();
            panic!("a scrape with no short answer is never re-called");
        }
    };
    answered
}

#[test]
fn a_scrape_past_the_export_answer_limit_is_failed_with_words_not_answered_short() {
    let value = vec![b'1'; 17 * 1024 * 1024];
    let samples = [Sample {
        name: text(b"big_total"),
        labels: Vec::new(),
        value: text(&value),
    }];
    let families = [family(text(b"big_total"), &samples)];
    let (outcome, written, needed, error, _) = scrape(&families, 64 * 1024);
    assert_eq!(outcome, Outcome::Failed);
    assert_eq!(
        (written, needed),
        (0, 0),
        "never a short answer past the limit"
    );
    assert_eq!(
        error,
        "the rendered snapshot exceeds the export answer limit"
    );
}

#[test]
fn a_scrape_snapshot_missing_a_required_text_is_failed_with_words() {
    let unnamed =
        "the host's scrape snapshot lacks a family name, sample name, label or sample value";
    let label = vec![Label {
        key: text(b"pool"),
        value: None,
    }];
    let keyless = vec![Label {
        key: None,
        value: text(b"a"),
    }];
    let named = [Sample {
        name: text(b"m"),
        labels: Vec::new(),
        value: text(b"1"),
    }];
    let no_name = [Sample {
        name: None,
        ..named[0].clone()
    }];
    let no_value = [Sample {
        value: None,
        ..named[0].clone()
    }];
    let no_label_value = [Sample {
        labels: label,
        ..named[0].clone()
    }];
    let no_label_key = [Sample {
        labels: keyless,
        ..named[0].clone()
    }];
    let cases = [
        family(None, &named),
        family(text(b"m"), &no_name),
        family(text(b"m"), &no_value),
        family(text(b"m"), &no_label_value),
        family(text(b"m"), &no_label_key),
    ];
    for (index, case) in cases.iter().enumerate() {
        let (outcome, written, needed, error, _) = scrape(std::slice::from_ref(case), 64 * 1024);
        assert_eq!(outcome, Outcome::Failed, "case {index}");
        assert_eq!((written, needed), (0, 0), "case {index}");
        assert_eq!(error, unnamed, "case {index}");
    }
    let (outcome, written, _, error, _) = scrape(&[family(text(b"m"), &named)], 64);
    assert_eq!(outcome, Outcome::Ready, "{error}");
    assert_eq!(written, "# TYPE m counter\nm 1\n\n".len());
}

#[test]
fn present_but_empty_texts_render_as_empty_not_as_absent() {
    let empty = vec![Label {
        key: text(b"pool"),
        value: text(b""),
    }];
    let samples = [Sample {
        name: text(b"m"),
        labels: empty,
        value: text(b"1"),
    }];
    let families = [Family {
        help: text(b""),
        ..family(text(b"m"), &samples)
    }];
    let (outcome, written, _, error, buf) = scrape(&families, 64 * 1024);
    assert_eq!(outcome, Outcome::Ready, "{error}");
    assert_eq!(
        &buf[..written],
        b"# HELP m \n# TYPE m counter\nm{pool=\"\"} 1\n\n",
        "an empty label value and an empty HELP are text the host gave, not missing text"
    );
}
