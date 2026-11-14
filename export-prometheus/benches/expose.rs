// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The exposition hot paths through the real export door: `serve` of `/metrics` and
//! `/metrics/hooks` over a stub `snapshot.read` that lays out a realistic recorder snapshot, and
//! `scrape` of the same snapshot lent as `ScrapeIn`. Reports per call: thread-CPU p50 / p99 /
//! min, allocations and bytes allocated (a counting global allocator), plus the stub host's own
//! layout cost so the plugin's share can be read off. `cargo bench -p busbar-export-prometheus
//! --bench expose`; `BENCH_CASE=<name> BENCH_REPS=<n>` runs one case for a profiler.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::{align_of, size_of};
use std::sync::atomic::{AtomicU64, Ordering};

use busbar_contract::abi::export::{
    self, Ops, ScrapeFamily, ScrapeIn, ScrapeLabel, ScrapeOut, ScrapeSample, ServeIn, ServeOut,
};
use busbar_contract::abi::host::service::{
    HostSlots, ServiceOut, SnapshotReadIn, SERVICES, SNAPSHOT_SCOPE_HOOKS,
};
use busbar_contract::abi::mechanism::call::{
    AbiStr, Blob, InHead, OutHead, Outcome, RawOutcome, BLOB_JSON,
};
use busbar_contract::abi::mechanism::lifecycle::{slot, OpenIn, OpenOut, ReleaseIn};
use busbar_contract::abi::mechanism::ticket::{HostCtx, HostTables};
use busbar_contract::abi::sdk::door::{blank_in, blank_out};

static ALLOCS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);

struct Counting;
// SAFETY: every call is forwarded to System unchanged; only two relaxed counters are added.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(l.size() as u64, Ordering::Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(l.size() as u64, Ordering::Relaxed);
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(n as u64, Ordering::Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
}
#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// One sample of the stub snapshot: name, labels, value.
type Series = (String, Vec<(String, String)>, String);

/// One family of the stub snapshot: name, help, kind, samples.
struct Fam {
    name: String,
    help: Option<String>,
    kind: u8,
    samples: Vec<Series>,
}

/// A recorder-like snapshot: counters, gauges, histograms (`le` buckets + `_sum`/`_count`) and
/// summaries (`quantile` legs), `series` label sets per family, a few values needing escapes.
fn snapshot(families: usize, series: usize) -> Vec<Fam> {
    let mut out = Vec::new();
    let pools = ["chat", "embed", "batch", "agent \"x\"", "vision"];
    for f in 0..families {
        let kind = [0u8, 0, 1, 2, 3][f % 5];
        let name = format!(
            "busbar_family_{f}_{}",
            ["total", "total", "now", "seconds", "us"][f % 5]
        );
        let mut samples = Vec::new();
        for s in 0..series {
            let base = vec![
                ("plane".to_string(), "llm".to_string()),
                ("pool".to_string(), pools[s % pools.len()].to_string()),
                ("upstream".to_string(), format!("openai-{s}")),
                ("code".to_string(), ["200", "429", "500"][s % 3].to_string()),
            ];
            match kind {
                2 => {
                    for le in [
                        "0.005", "0.01", "0.025", "0.05", "0.1", "0.25", "0.5", "1", "2.5", "5",
                        "10", "+Inf",
                    ] {
                        let mut l = base.clone();
                        l.push(("le".into(), le.into()));
                        samples.push((format!("{name}_bucket"), l, format!("{}", s * 7 + 3)));
                    }
                    samples.push((format!("{name}_sum"), base.clone(), "123.456".into()));
                    samples.push((format!("{name}_count"), base, format!("{}", s * 7 + 3)));
                }
                3 => {
                    for q in ["0", "0.5", "0.9", "0.99", "1"] {
                        let mut l = base.clone();
                        l.push(("quantile".into(), q.into()));
                        samples.push((name.clone(), l, "42.5".into()));
                    }
                    samples.push((format!("{name}_sum"), base.clone(), "9876.5".into()));
                    samples.push((format!("{name}_count"), base, "321".into()));
                }
                _ => samples.push((name.clone(), base, format!("{}", s * 1000 + f))),
            }
        }
        // Reverse so the renderer's series ordering does real work.
        samples.reverse();
        out.push(Fam {
            name,
            help: (f % 3 != 2).then(|| format!("what family {f} counts\nacross pools")),
            kind,
            samples,
        });
    }
    out.reverse();
    out
}

thread_local! {
    static SNAP: RefCell<(Vec<Fam>, Vec<Fam>)> = const { RefCell::new((Vec::new(), Vec::new())) };
}

fn align(at: usize, a: usize) -> usize {
    at.div_ceil(a) * a
}

/// The bytes `fams` lay out in.
fn layout_size(fams: &[Fam]) -> usize {
    let mut at = fams.len() * size_of::<ScrapeFamily>();
    for f in fams {
        at = align(at, align_of::<ScrapeSample>()) + f.samples.len() * size_of::<ScrapeSample>();
        for s in &f.samples {
            at = align(at, align_of::<ScrapeLabel>()) + s.1.len() * size_of::<ScrapeLabel>();
        }
    }
    for f in fams {
        at += f.name.len() + f.help.as_ref().map_or(0, String::len);
        for s in &f.samples {
            at += s.0.len() + s.2.len() + s.1.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>();
        }
    }
    at
}

/// Lay `fams` out at `base` (records first, then strings), as the host's snapshot service does.
///
/// # Safety
/// `base` is 8-aligned and writable for [`layout_size`] bytes.
unsafe fn lay(base: *mut u8, fams: &[Fam]) -> usize {
    let mut rec = fams.len() * size_of::<ScrapeFamily>();
    let mut text_at = 0usize;
    // First pass: where strings start.
    let mut end = rec;
    for f in fams {
        end = align(end, align_of::<ScrapeSample>()) + f.samples.len() * size_of::<ScrapeSample>();
        for s in &f.samples {
            end = align(end, align_of::<ScrapeLabel>()) + s.1.len() * size_of::<ScrapeLabel>();
        }
    }
    let strings = end;
    let mut put = |s: &str| {
        let ptr = unsafe { base.add(strings + text_at) };
        unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), ptr, s.len()) };
        text_at += s.len();
        AbiStr { ptr, len: s.len() }
    };
    for (i, f) in fams.iter().enumerate() {
        rec = align(rec, align_of::<ScrapeSample>());
        let samples_at = rec;
        rec += f.samples.len() * size_of::<ScrapeSample>();
        let name = put(&f.name);
        let help = f.help.as_deref().map_or(AbiStr::ZERO, &mut put);
        for (j, (sname, labels, value)) in f.samples.iter().enumerate() {
            rec = align(rec, align_of::<ScrapeLabel>());
            let labels_at = rec;
            rec += labels.len() * size_of::<ScrapeLabel>();
            for (k, (key, val)) in labels.iter().enumerate() {
                let label = ScrapeLabel {
                    key: put(key),
                    value: put(val),
                };
                unsafe {
                    base.add(labels_at)
                        .cast::<ScrapeLabel>()
                        .add(k)
                        .write(label)
                };
            }
            let sample = ScrapeSample {
                name: put(sname),
                labels: unsafe { base.add(labels_at).cast() },
                labels_len: labels.len(),
                value: put(value),
            };
            unsafe {
                base.add(samples_at)
                    .cast::<ScrapeSample>()
                    .add(j)
                    .write(sample)
            };
        }
        let family = ScrapeFamily {
            name,
            help,
            unit: AbiStr::ZERO,
            kind: f.kind,
            _reserved: [0; 7],
            samples: unsafe { base.add(samples_at).cast() },
            samples_len: f.samples.len(),
        };
        unsafe { base.cast::<ScrapeFamily>().add(i).write(family) };
    }
    strings + text_at
}

extern "C" fn snapshot_read(_: HostCtx, raw: *const c_void, answer: *mut ServiceOut) -> RawOutcome {
    // SAFETY: the SDK lends the initialized input and output records for this callback.
    let input = unsafe { &*raw.cast::<SnapshotReadIn>() };
    let out = unsafe { &mut *answer };
    SNAP.with(|s| {
        let s = s.borrow();
        let fams = if input.scope == SNAPSHOT_SCOPE_HOOKS {
            &s.1
        } else {
            &s.0
        };
        let size = layout_size(fams);
        if input.into.cap < size {
            out.needed_bytes = size as u64;
            out.outcome = RawOutcome::of(Outcome::Failed);
            return;
        }
        // SAFETY: the lent buffer is u64-aligned and at least `size` bytes.
        out.len = unsafe { lay(input.into.buf, fams) } as u64;
        out.value = fams.len() as u64;
        out.outcome = RawOutcome::of(Outcome::Ready);
    });
    out.outcome
}

fn ops() -> &'static Ops {
    // SAFETY: the linked door and export table are static program data.
    unsafe { &*busbar_export_prometheus::door().parts().ops.cast::<Ops>() }
}

fn head<T>(op: u32) -> InHead {
    let mut h: InHead = blank_in();
    h.size = size_of::<T>() as u32;
    h.op = op;
    h
}

fn abi(s: &[u8]) -> AbiStr {
    AbiStr {
        ptr: s.as_ptr(),
        len: s.len(),
    }
}

fn thread_cpu_ns() -> u64 {
    let mut ts = libc_timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: a valid out-pointer to a timespec.
    unsafe { clock_gettime(CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}
#[repr(C)]
struct libc_timespec {
    tv_sec: i64,
    tv_nsec: i64,
}
#[cfg(target_os = "macos")]
const CLOCK_THREAD_CPUTIME_ID: i32 = 16;
#[cfg(not(target_os = "macos"))]
const CLOCK_THREAD_CPUTIME_ID: i32 = 3;
extern "C" {
    fn clock_gettime(clock: i32, ts: *mut libc_timespec) -> i32;
}

struct Stats {
    p50: u64,
    p99: u64,
    min: u64,
    allocs: u64,
    bytes: u64,
}

fn measure(reps: usize, mut f: impl FnMut()) -> Stats {
    for _ in 0..reps.min(20) {
        f();
    }
    let (a0, b0) = (
        ALLOCS.load(Ordering::Relaxed),
        BYTES.load(Ordering::Relaxed),
    );
    f();
    let (allocs, bytes) = (
        ALLOCS.load(Ordering::Relaxed) - a0,
        BYTES.load(Ordering::Relaxed) - b0,
    );
    let mut t = Vec::with_capacity(reps);
    for _ in 0..reps {
        let s = thread_cpu_ns();
        f();
        t.push(thread_cpu_ns() - s);
    }
    t.sort_unstable();
    Stats {
        p50: t[t.len() / 2],
        p99: t[t.len() * 99 / 100],
        min: t[0],
        allocs,
        bytes,
    }
}

fn main() {
    let only = std::env::var("BENCH_CASE").ok();
    let reps: usize = std::env::var("BENCH_REPS")
        .ok()
        .and_then(|r| r.parse().ok())
        .unwrap_or(400);
    let cases: [(&str, usize, usize); 3] =
        [("small", 5, 4), ("medium", 40, 20), ("large", 100, 50)];

    // SAFETY: HostSlots consists of scalar fields and nullable function pointers.
    let mut services: HostSlots = unsafe { std::mem::zeroed() };
    services.size = size_of::<HostSlots>() as u32;
    services.slots = SERVICES;
    services.snapshot_read = Some(snapshot_read);
    let host = HostTables {
        size: size_of::<HostTables>() as u32,
        _reserved: 0,
        ctx: HostCtx::NONE,
        wake: None,
        conns: std::ptr::null(),
        services: &services,
        io: std::ptr::null(),
    };
    let settings = br#"{"buffer_seconds":60}"#;
    let mut input: OpenIn = blank_in();
    input.head = head::<OpenIn>(slot::OPEN);
    input.host = &host;
    input.settings = Blob {
        ptr: settings.as_ptr(),
        len: settings.len(),
        fmt: BLOB_JSON,
        flags: 0,
    };
    input.generation = 1;
    let mut opened: OpenOut = blank_out();
    opened.head.size = size_of::<OpenOut>() as u32;
    let table = ops();
    // SAFETY: the static door's OPEN slot over initialized exact-sized records.
    let outcome = unsafe {
        table.head.open.unwrap()(
            std::ptr::null_mut(),
            (&input as *const OpenIn).cast(),
            (&mut opened as *mut OpenOut).cast(),
        )
    }
    .outcome();
    assert_eq!(outcome, Outcome::Ready);
    let instance = opened.instance;

    println!(
        "case                         p50 ns    p99 ns    min ns  allocs     bytes   out bytes"
    );
    for (label, families, series) in cases {
        SNAP.with(|s| {
            *s.borrow_mut() = (
                snapshot(families, series),
                snapshot(families / 5 + 1, series / 4 + 1),
            )
        });
        let samples: usize = SNAP.with(|s| s.borrow().0.iter().map(|f| f.samples.len()).sum());
        let run = |name: &str| only.as_deref().is_none_or(|o| o == name);

        let serve = |path: &'static str| {
            let mut input: ServeIn = blank_in();
            input.head = head::<ServeIn>(export::slot::SERVE);
            input.method = abi(b"GET");
            input.path = abi(path.as_bytes());
            let mut output: ServeOut = blank_out();
            output.head.size = size_of::<ServeOut>() as u32;
            // SAFETY: the live instance; exact-sized initialized records.
            let outcome = unsafe {
                table.serve.unwrap()(
                    instance,
                    (&input as *const ServeIn).cast(),
                    (&mut output as *mut ServeOut).cast(),
                )
            }
            .outcome();
            assert_eq!(outcome, Outcome::Ready);
            let len = output.body.len;
            let mut rel: ReleaseIn = blank_in();
            rel.head = head::<ReleaseIn>(slot::RELEASE);
            rel.lease = output.head.lease;
            let mut released: OutHead = blank_out();
            released.size = size_of::<OutHead>() as u32;
            // SAFETY: the live instance and its returned lease.
            unsafe {
                table.head.release.unwrap()(
                    instance,
                    (&rel as *const ReleaseIn).cast(),
                    (&mut released as *mut OutHead).cast(),
                );
            }
            len
        };
        for (case, path) in [
            ("serve_metrics", "/metrics"),
            ("serve_hooks", "/metrics/hooks"),
        ] {
            let name = format!("{label}/{case}");
            if !run(&name) {
                continue;
            }
            let mut out = 0;
            let st = measure(reps, || out = serve(path));
            println!(
                "{name:<26} {:>9} {:>9} {:>9} {:>7} {:>9} {:>11}  ({samples} samples)",
                st.p50, st.p99, st.min, st.allocs, st.bytes, out
            );
        }

        // The stub host's own layout cost (inside serve's numbers above).
        let name = format!("{label}/host_layout_only");
        if run(&name) {
            let size = SNAP.with(|s| layout_size(&s.borrow().0));
            let mut buf = vec![0u64; size.div_ceil(8)];
            let st = measure(reps, || {
                // SAFETY: an aligned buffer of at least `size` bytes.
                SNAP.with(|s| unsafe { lay(buf.as_mut_ptr().cast(), &s.borrow().0) });
            });
            println!(
                "{name:<26} {:>9} {:>9} {:>9} {:>7} {:>9}",
                st.p50, st.p99, st.min, st.allocs, st.bytes
            );
        }

        // scrape: the same snapshot lent in ScrapeIn, rendered into a host buffer.
        for (case, flags) in [
            ("scrape_whole", 0u32),
            ("scrape_hooks", export::SCRAPE_FLAG_HOOK_FAMILIES),
        ] {
            let name = format!("{label}/{case}");
            if !run(&name) {
                continue;
            }
            let size = SNAP.with(|s| layout_size(&s.borrow().0));
            let mut lay_buf = vec![0u64; size.div_ceil(8)];
            // SAFETY: an aligned buffer of at least `size` bytes.
            SNAP.with(|s| unsafe { lay(lay_buf.as_mut_ptr().cast(), &s.borrow().0) });
            let n = SNAP.with(|s| s.borrow().0.len());
            let fams = lay_buf.as_ptr().cast::<ScrapeFamily>();
            let mut out_buf = vec![0u8; 8 << 20];
            let mut written = 0;
            let st = measure(reps, || {
                let mut input: ScrapeIn = blank_in();
                input.head = head::<ScrapeIn>(export::slot::SCRAPE);
                input.head.flags = flags;
                input.families = fams;
                input.families_len = n;
                input.buf = out_buf.as_mut_ptr();
                input.cap = out_buf.len();
                let mut output: ScrapeOut = blank_out();
                output.head.size = size_of::<ScrapeOut>() as u32;
                // SAFETY: the live instance; the laid-out families and the buffer outlive the call.
                let outcome = unsafe {
                    table.scrape.unwrap()(
                        instance,
                        (&input as *const ScrapeIn).cast(),
                        (&mut output as *mut ScrapeOut).cast(),
                    )
                }
                .outcome();
                assert_eq!(outcome, Outcome::Ready);
                written = output.written;
            });
            println!(
                "{name:<26} {:>9} {:>9} {:>9} {:>7} {:>9} {:>11}",
                st.p50, st.p99, st.min, st.allocs, st.bytes, written
            );
            if std::env::var("BENCH_DUMP").is_ok() {
                std::fs::write(
                    format!(
                        "{}/{label}-{case}.txt",
                        std::env::var("BENCH_DUMP").unwrap()
                    ),
                    &out_buf[..written],
                )
                .unwrap();
            }
        }
    }
    let input = head::<InHead>(slot::CLOSE);
    let mut output: OutHead = blank_out();
    output.size = size_of::<OutHead>() as u32;
    // SAFETY: close the still-live instance exactly once.
    unsafe {
        table.head.close.unwrap()(
            instance,
            (&input as *const InHead).cast(),
            (&mut output as *mut OutHead).cast(),
        );
    }
}
