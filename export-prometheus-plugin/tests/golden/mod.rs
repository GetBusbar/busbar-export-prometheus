// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Wire golden transcript recorder for driving a linked plugin image through host entries.

use std::fmt::Write as _;

use busbar_plugin_sdk::ffi::header::OPEN_DRY_RUN;
use busbar_plugin_sdk::ffi::host::{ChainBufs, Instance, OpenAnswer, OutLease, Resumed, Started};
use busbar_plugin_sdk::ffi::image::Admitted;
use busbar_plugin_sdk::ffi::{Kind, LinkedPlugin};
use busbar_plugin_sdk::host::Host;
use busbar_plugin_sdk::host_side::host_vt::{host, CryptoOut, HostCrypto, Req, StreamDigest};
use busbar_plugin_sdk::records::{tag, Reply, Writer};
use busbar_plugin_sdk::types::{Bytes, Call, Status};

/// Rejects all crypto calls so transcripts do not depend on keys or randomness.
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

const MAX_OUT: usize = 16 << 20;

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

/// Zeroes the per-run heap address inside an `open` answer's `INSTANCE` record.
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

fn record_head(bytes: &[u8], at: usize) -> Option<(u16, usize)> {
    let rec_tag = u16::from_ne_bytes(bytes.get(at..at + 2)?.try_into().ok()?);
    let len = u32::from_ne_bytes(bytes.get(at + 4..at + 8)?.try_into().ok()?);
    Some((rec_tag, usize::try_from(len).ok()?))
}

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

/// Single `deliver` invocation parameters.
pub struct Deliver<'a> {
    pub stream: u32,
    pub delivery: u64,
    pub attempt: u32,
    pub lines: &'a [&'a [u8]],
}

/// Records the wire transcript for describe, check, open, delivers, renders, and confirms.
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

/// Renders `snapshot` into an answer the host caps at `ceiling` bytes.
pub fn render_within(
    plugin: &'static LinkedPlugin,
    settings: &[u8],
    ceiling: usize,
    scope: u32,
    snapshot: &[u8],
) -> (Status, Vec<u8>) {
    use busbar_plugin_sdk::export as kind;
    let inst = admit::<kind::Marker>(&mut String::new(), plugin, settings).expect("it opens");
    let mut lease = OutLease::new(vec![0; ceiling], ceiling).expect("an out lease");
    let status = kind::pack::render(0, scope, Bytes::new(snapshot), |c| {
        inst.call(kind::slot::render, c, &mut lease)
    });
    (status, lease.with_answer(<[u8]>::to_vec))
}
