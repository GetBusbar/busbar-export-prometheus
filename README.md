<!-- fleet:header:begin (rendered by `busbar-release plugin heal` from example-private/busbar-release template/ and busbar's plugins.yaml; edit it there) -->
# busbar-export-prometheus

First-party signed kind:export plugin cdylib: the prometheus export sink (module: prometheus), packaged as a droppable busbar plugin. Drop the signed tarball into plugins/ and name it from an export.<name>.module: prometheus block.

| kind | alias | crate | busbar | license |
|---|---|---|---|---|
| `export` | `prometheus` | `busbar-export-prometheus-plugin` | 1.6.0 (pinned in `.busbar-ref`) | Apache-2.0 |

<!-- fleet:header:end -->

## What it is for

`busbar-export-prometheus` serves the host recorder's metrics and hook metrics on the data
listener. It is a pull sink: core hands it the metric snapshot for each scrape and serves the
answer; the sink opens no socket and keeps no state.
The same implementation works linked into busbar or loaded as a signed plugin.

## Config

Configured under the `prometheus` module name, as an `export.<name>.module: prometheus` block.

Settings:

- `buffer_seconds` (required): the retention window of the rolling quantile summary, in seconds. It must be positive; `0` is refused, because it retains no observations and every scrape would report empty quantiles while still paying the recording cost. To turn metrics off, remove the instance.
- `key_gauge_limit` (optional): the host's bound on per-key scrape-time gauges (2000 when omitted). The sink validates its type; the host applies the value.

The sink declares itself the consumer of the host recorder (its describe's `D_RECORDER`), and its settings schema marks both settings with `x-busbar-recorder`, so the host takes the recorder's retention from `buffer_seconds` and its per-key bound from `key_gauge_limit`; the host reads no other setting. The host keeps at least its own `telemetry.retention_seconds`, so `buffer_seconds` can raise the retention, never lower it. Only a first-party image (linked, or dropped in under the release signature) is granted the host recorder; any other build of this sink is an ordinary metrics subscriber and does not serve `/metrics`.

Any other setting is refused.

At most one `module: prometheus` instance may be configured; a second is refused, since the sink serves the one well-known `/metrics` route.

Routes, both served on the data listener behind the data key:

- `GET /metrics`: the host's metric families as the Prometheus text exposition (`text/plain; version=0.0.4`). Before the host's recorder is installed it answers `503` with `Retry-After: 1`.
- `GET /metrics/hooks`: the host's hook metric families (`text/plain; version=0.0.4; charset=utf-8`). The boot hook snapshot is available before the whole recorder and answers `200`, including an empty body when no hook reports metrics.

The sink declares both scopes and their paths in its describe (`D_SCOPE`). Core mounts them, owns
the listener and applies the operator's data authentication to both routes; the sink adds no
listener setting.

Labels, values and HELP text retain the host's existing escaping; a family without help gets no
`# HELP` line. The whole-recorder exposition is sorted into a stable family and series order; the
hook exposition keeps each family's sample order and sorts families by name. The plugin does not
collect or persist metrics itself.

The export ABI limits one response body to 16 MiB. A larger rendered snapshot fails with an
explanation instead of returning a partial exposition. A scrape reads the texts core lent in
place; it allocates its index arenas, one wiped buffer for the texts it writes itself (numbers,
normalized or escaped texts) and the answer, however many samples it renders.

## Differences from 1.5.5

- A rendered exposition larger than 16 MiB is failed with an explanation
  (`the rendered snapshot exceeds the export answer limit`), on `GET /metrics` and on
  `GET /metrics/hooks`. A snapshot that would render past that limit fails before any buffer is
  allocated for it. 1.5.5
  (`crates/busbar/src/export/prometheus.rs:43`) rendered the in-process recorder straight into
  the response with no size bound. The export ABI caps one
  answer at 16 MiB, and a bounded answer keeps a runaway recorder from tying up unbounded memory.

## Build

```bash
cargo build --release -p busbar-export-prometheus-plugin
```

## Tests

```bash
cargo test --workspace --locked
```

## License

Apache-2.0. See [LICENSE](LICENSE).
