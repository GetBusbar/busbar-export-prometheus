// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The wire golden recorder (test code; the engine's busbar-plugin-test `golden`, which this repository does not
//! link): drives this plugin's linked image through its real entries, the crossings core makes, and records every
//! answer byte for byte, one line per crossing: `<label> <status> <hex>`. Equal transcripts are identical wire bytes.
//! NEEDs are answered by the caller (`answer`); each step is recorded.

use std::fmt::Write as _;

use busbar_plugin_sdk::ffi::header::OPEN_DRY_RUN;
use busbar_plugin_sdk::ffi::host::{ChainBufs, Instance, OpenAnswer, OutLease, Resumed, Started};
use busbar_plugin_sdk::ffi::image::Admitted;
use busbar_plugin_sdk::ffi::{Kind, LinkedPlugin};
use busbar_plugin_sdk::host::Host;
use busbar_plugin_sdk::host_side::host_vt::{host, CryptoOut, HostCrypto, Req, StreamDigest};
use busbar_plugin_sdk::records::{tag, Reply, Writer};
use busbar_plugin_sdk::types::{Bytes, Call, Status};

/// Answers every crypto call "unsupported": a transcript never depends on keys or randomness.
struct NoCrypto;

impl HostCrypto for NoCrypto {
    fn crypto(_: &Req<'_>) -> CryptoOut {
        CryptoOut::written(0, |_| Err(1))
    }
    fn random(_: &mut [u8]) -> Result<(), u32> {
        Err(1)
    }
    fn hmac_sha256_parts(_: &[u8], _: &[&[u8]]) -> Result<[u8; 32], u32> {
        Err(1)
    }
    fn digest_stream(_: u32) -> Result<Box<dyn StreamDigest>, u32> {
        Err(1)
    }
}

static HOST: Host = host::<NoCrypto>();

/// The answer block every crossing writes into (16 MiB, the reply cap).
const MAX_OUT: usize = 16 << 20;

/// One crossing, recorded as a line. Returns its answer bytes.
fn cross(log: &mut String, label: &str, f: impl FnOnce(&mut OutLease) -> Status) -> Vec<u8> {
    let mut lease = OutLease::new(vec![0; MAX_OUT], MAX_OUT).expect("an out lease");
    let status = f(&mut lease);
    let bytes = lease.with_answer(<[u8]>::to_vec);
    let _ = write!(log, "{label} {} ", status.0);
    for b in &recorded(label, &bytes) {
        let _ = write!(log, "{b:02x}");
    }
    log.push('\n');
    bytes
}

/// The answer as recorded. An `open` answer's INSTANCE record body is the boxed instance's heap address (a per-run
/// handle), so it is written as a fixed zero placeholder; the records are parsed and every other byte is kept.
fn recorded(label: &str, answer: &[u8]) -> Vec<u8> {
    let mut bytes = answer.to_vec();
    if label != "open" && !label.starts_with("open.") {
        return bytes;
    }
    let mut at = 0;
    while let Some((rec_tag, len)) = record_head(&bytes, at) {
        let body = at + 8;
        if rec_tag == busbar_plugin_sdk::records::tag::INSTANCE && len == 8 {
            if let Some(inst) = bytes.get_mut(body..body + 8) {
                inst.fill(0);
            }
        }
        at = body + len.next_multiple_of(8);
    }
    bytes
}

/// The record head at `at` (tag u16, reserved u16, body length u32; native-endian): its tag and body length.
fn record_head(bytes: &[u8], at: usize) -> Option<(u16, usize)> {
    let rec_tag = u16::from_ne_bytes(bytes.get(at..at + 2)?.try_into().ok()?);
    let len = u32::from_ne_bytes(bytes.get(at + 4..at + 8)?.try_into().ok()?);
    Some((rec_tag, usize::try_from(len).ok()?))
}

/// Describe, then check and open with `settings`, each recorded: the opened instance of kind `K`, if any.
fn admit<K: Kind>(
    log: &mut String,
    plugin: &'static LinkedPlugin,
    settings: &[u8],
) -> Option<Instance<K>> {
    let image = Admitted::linked(plugin).expect("a linked image");
    cross(log, "describe", |lease| image.describe(&HOST, lease));
    let open = |flags, lease: &mut OutLease, inst: &mut Option<Instance<K>>| match image.open::<K>(
        &HOST,
        settings.to_vec(),
        flags,
        lease,
    ) {
        OpenAnswer::Done(status, opened) => {
            *inst = opened;
            status
        }
        OpenAnswer::Chain(_) => Status::FAULT,
    };
    let mut inst = None;
    cross(log, "check", |lease| open(OPEN_DRY_RUN, lease, &mut None));
    cross(log, "open", |lease| open(0, lease, &mut inst));
    inst
}

/// One async call over `bufs` and each NEED step after it (at most 16), every crossing recorded.
fn chain<K: Kind>(
    log: &mut String,
    label: &str,
    inst: &Instance<K>,
    slot: usize,
    bufs: ChainBufs,
    pack: impl FnOnce(&ChainBufs, &mut dyn FnMut(&Call<'_>) -> Status) -> Status,
    answer: &mut impl FnMut(&[u8]) -> Vec<u8>,
) {
    let mut chain = None;
    let mut need = cross(log, label, |lease| {
        match inst.start(slot, bufs, pack, lease) {
            Started::Done(status) => status,
            Started::Need(c) => {
                chain = Some(c);
                Status::NEED
            }
        }
    });
    for step in 1..=16 {
        let Some(c) = chain.as_mut() else { break };
        let results = answer(&need);
        let mut done = false;
        need = cross(log, &format!("{label}.{step}"), |lease| {
            match c.resume(results, lease) {
                Resumed::Need => Status::NEED,
                Resumed::Done(status, _) => {
                    done = true;
                    status
                }
            }
        });
        if done {
            chain = None;
        }
    }
}

/// One deliver core makes: stream, delivery id, attempt, and the batch's lines (sent as one TEXT record each, the
/// line count stated as core states it).
pub struct Deliver<'a> {
    pub stream: u32,
    pub delivery: u64,
    pub attempt: u32,
    pub lines: &'a [&'a [u8]],
}

/// An export image's transcript: describe; check, then open, with `settings`; each of `delivers` (and its NEED steps,
/// answered with `answer(need records)`); each `(scope, snapshot records)` of `renders`; each delivery id of
/// `confirms`.
pub fn export(
    plugin: &'static LinkedPlugin,
    settings: &[u8],
    delivers: &[Deliver<'_>],
    renders: &[(u32, &[u8])],
    confirms: &[u64],
    mut answer: impl FnMut(&[u8]) -> Vec<u8>,
) -> String {
    use busbar_plugin_sdk::export as kind;
    let mut log = String::new();
    let Some(inst) = admit::<kind::Marker>(&mut log, plugin, settings) else {
        return log;
    };
    for (n, d) in delivers.iter().enumerate() {
        let mut batch = Reply::new();
        for line in d.lines {
            batch.put(tag::TEXT, line).expect("a line record");
        }
        let mut bufs = ChainBufs::new();
        let at = bufs.push(batch.as_bytes().to_vec());
        let lines = u32::try_from(d.lines.len()).expect("a line count");
        let pack = |b: &ChainBufs, f: &mut dyn FnMut(&Call<'_>) -> Status| {
            kind::pack::deliver(0, d.stream, d.delivery, d.attempt, lines, b.get(at), |c| {
                f(c)
            })
        };
        chain(
            &mut log,
            &format!("deliver.{n}"),
            &inst,
            kind::slot::deliver,
            bufs,
            pack,
            &mut answer,
        );
    }
    for (n, &(scope, snapshot)) in renders.iter().enumerate() {
        cross(&mut log, &format!("render.{n}"), |lease| {
            kind::pack::render(0, scope, Bytes::new(snapshot), |c| {
                inst.call(kind::slot::render, c, lease)
            })
        });
    }
    for (n, &delivery) in confirms.iter().enumerate() {
        let pack = |_: &ChainBufs, f: &mut dyn FnMut(&Call<'_>) -> Status| {
            kind::pack::confirm(0, delivery, |c| f(c))
        };
        chain(
            &mut log,
            &format!("confirm.{n}"),
            &inst,
            kind::slot::confirm,
            ChainBufs::new(),
            pack,
            &mut answer,
        );
    }
    log
}
