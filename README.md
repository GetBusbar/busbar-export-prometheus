# busbar-export-prometheus

[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![Busbar](https://img.shields.io/badge/busbar-1.6.0-0A66C2)](https://getbusbar.com)
[![Plugin kind](https://img.shields.io/badge/kind-export-2ea043)](https://github.com/GetBusbar/busbar/blob/main/docs/plugins.md)

A `kind: export` pull sink that renders Busbar's metric snapshot as the Prometheus text exposition
on `GET /metrics` and `GET /metrics/hooks`. Its canonical name is `busbar-export-prometheus` and its
config alias is `prometheus`. It is **not linked into the default Busbar 1.6.0 binary**. Install it
as a signed plugin tarball.

| kind | alias | plugin crate | logic crate | busbar | license |
|---|---|---|---|---|---|
| `export` | `prometheus` | `busbar-export-prometheus-plugin` (cdylib) | `busbar-export-prometheus` (rlib) | 1.6.0 | Apache-2.0 |

## How it works

This is a pull sink. Core admits each scrape on its admin listener with its own authentication.
It answers JSON requests (`Accept: application/json`) itself. For a text scrape of a scope the sink
declared, core builds the metric snapshot, passes it to the sink's `render` and serves the result.
The sink opens no socket, keeps no state, implements `render` (not `deliver`), declares `Stream::METRICS`
in `describe`, and does not collect or persist metrics itself.

The same logic crate can be linked into a custom Busbar build, which registers its `PLUGIN` header.
It can also be loaded as the dropped-in `cdylib`, which exports that header as `busbar_plugin`.

## Installation & enabling (Busbar 1.6.0)

Place the signed `busbar-export-prometheus` `.tar.gz` in your plugins directory and enable plugin
loading:

```yaml
plugins:
  enabled: true
  dir: plugins
```

Busbar verifies first-party tarballs automatically. The P-256 plugin root keys embedded in the
binary verify the keys document, which authorizes the plugin release signer. That signer signs the
release manifest that lists each first-party plugin artefact. A first-party tarball without a
release seal is refused. To confirm the plugin is found and the configuration is accepted, run:

```bash
busbar --list-plugins
busbar --validate
```

See [plugins](https://github.com/GetBusbar/busbar/blob/main/docs/plugins.md).

## Configuration

Add a named instance under the top-level `export:` map:

```yaml
export:
  metrics:
    module: prometheus
    settings:
      buffer_seconds: 60
      key_gauge_limit: 2000   # optional; 2000 when omitted
```

| Setting | Type | Required | Default | Constraint |
|---|---|---|---|---|
| `buffer_seconds` | unsigned integer (u64) | **yes** | none | `>= 1`. Validated by the plugin and marked `x-busbar-recorder: retention_seconds` in the schema. Note: Busbar 1.6.0 core currently uses a fixed 300-second retention window and does not apply this value yet. |
| `key_gauge_limit` | unsigned integer (u64) | no | `2000` | `0` to `2^64-1`. Validated by the plugin and marked `x-busbar-recorder: key_gauge_limit` in the schema. Note: Busbar 1.6.0 core does not currently project per-key gauges, so this value has no runtime effect yet. |

- **`buffer_seconds: 0` is refused** (`R_CONFIG`). A zero window retains no observations, so every
  scrape would report empty quantiles while still paying the recording cost. Removing the instance
  does not turn metrics off: core keeps serving `/metrics` and `/metrics/hooks` with its own
  encoder. Setting `telemetry.enabled: false` makes core answer both routes with
  `503 telemetry_disabled`. Core still opens every configured instance then, so an instance with
  `buffer_seconds: 0` has to be removed as well.
- **Any other setting is refused** (`R_CONFIG`, naming the setting). The settings schema sets
  `additionalProperties: false` and the parser uses `deny_unknown_fields`. A wrongly typed value is
  also refused (for example, `"60"` as a string), naming its type and not the value. JSON that is
  not an object is refused as such.
- The sink only validates these two settings. The recorder they describe belongs to the host. The
  published settings schema marks `buffer_seconds` with `x-busbar-recorder: retention_seconds` and
  `key_gauge_limit` with `x-busbar-recorder: key_gauge_limit`, and the sink's describe declares it
  as the consumer of the host recorder (`D_RECORDER`). Busbar 1.6.0 core does not yet wire these
  settings into its recorder (retention stays fixed at 300 seconds and per-key gauges are not emitted).
- Every settings bag this sink has accepted is the current shape, so there is nothing to migrate.

## Routes

The sink declares both scopes and their paths in its describe (`D_SCOPE`). Core mounts them, owns the
listener and applies the operator's authentication. The sink adds no listener setting.

| Route | Plugin content type | Contents |
|---|---|---|
| `GET /metrics` | `text/plain; version=0.0.4` | The host's metric families |
| `GET /metrics/hooks` | `text/plain; version=0.0.4; charset=utf-8` | The host's per-hook metric families |

If the scraper negotiates OpenMetrics via the `Accept` header, core rewrites the rendered body and
response `Content-Type` to OpenMetrics before replying.

## Exposition behavior

- **`/metrics`**: identifiers are normalized. Families are ordered by kind rank (counters,
  then gauges, then histograms and summaries together, then any other kind) and then by normalized
  name, so histograms and summaries interleave by name. Families that share both a wire
  name and a kind are written as one block, with series in a stable order and a blank line closing each block. Families of different kinds sharing a normalized name are refused with `R_INVALID`.
- **`/metrics/hooks`**: family and label identifiers are normalized. Families are sorted by normalized name, and each
  family keeps the sample order it was handed. Blocks are not separated by blank lines, and families of different kinds sharing a normalized name are refused with `R_INVALID`.
- Labels, values and HELP text keep the host's existing escaping. A family with no help, or with
  empty help, gets no `# HELP` line. In label values and HELP text, bytes that are not valid UTF-8
  are replaced with `U+FFFD`. In a metric name, each invalid UTF-8 sequence becomes `_`; a label key
  containing invalid UTF-8 is refused with `R_INVALID` during snapshot decoding.
- Histogram samples are spelled `_bucket` (with `le`), `_sum` and `_count`. Summary quantiles are
  spelled with `quantile`.
- A scope the sink did not declare returns an empty body. Snapshot bytes that are not well-formed
  family/sample/label records are refused with `R_INVALID`.

## Limits

The complete framed export answer limit is **16 MiB** (`16,777,216` bytes), which includes the
answer framing headers and content-type record (`16,777,168` bytes maximum body for `GET /metrics`
and `16,777,160` bytes maximum body for `GET /metrics/hooks`).
The sink first counts the exact size of the rendering. If the framed answer is larger than 16 MiB, the sink fails
with `F_LIMIT` before allocating the response body, with this error:

```text
the rendered snapshot exceeds the export answer limit
```

Core caps the plugin answer buffer at a lower ceiling of its own (`OUT_MAX = 256 KiB` in Busbar
1.6.0 core), which then governs. The sink meets that ceiling only when it writes the answer, after
rendering the body, and returns `F_LIMIT` with the same message. Note that Busbar 1.6.0 core
currently discards the plugin's failure text, logging `render answered status N` and answering HTTP
500 `export_failed`. Both limits apply to `GET /metrics` and `GET /metrics/hooks`.

The sink reads the texts core lends in place. Its scratch space depends on the input: exactly sized
index arenas, plus a wiped buffer for formatted numbers and normalized or escaped text.

## Security

- **Fails closed on configuration.** A missing or zero `buffer_seconds`, a wrongly typed value, or
  an unknown setting refuses the instance at `open`/`check`. `key_gauge_limit` may be omitted or
  set to `0`. The refusal is a single line. It names an unknown setting or the type of a refused
  value, and does not echo any value from the settings bag.
- **No egress.** The sink opens no connection and fetches nothing. It renders only what core passes
  to it. Core owns the listener and applies authentication to both routes.
- **Memory hygiene.** Text that the sink writes itself (formatted numbers, normalized and escaped
  text) is held in the SDK's `SecureVec`, which wipes itself on drop. A test enforces that wiping
  goes only through `busbar_plugin_sdk::secure`.
- **No `unsafe`.** `unsafe_code = "forbid"` applies across the workspace.
- **Signed distribution.** Busbar verifies first-party tarballs through its embedded P-256 plugin
  roots, the keys document those roots sign, and the release manifest that the authorized release
  signer signs. A first-party tarball without a release seal is refused.

To report a vulnerability, see [SECURITY.md](SECURITY.md).

## Build

```bash
cargo build --release --locked -p busbar-export-prometheus-plugin --lib --features dropped-in
```

The `dropped-in` feature is off by default. It emits the single exported `busbar_plugin` symbol, and
only the dropped-in `cdylib` may carry it.

## Tests & conformance

- **Unit tests** cover settings parsing (checking the native parser against the published schema),
  exposition rendering against a reference renderer, escaping and ordering, the 16 MiB limit and
  scope content types.
- **Wire golden tests** (`export-prometheus-plugin/tests/wire_golden.rs`) drive the linked image
  through its real entry points.
- **Conformance cases** ([`testing/conformance/cases.toml`](testing/conformance/cases.toml)) cover
  the describe output (`render` method only, metrics stream), opening the current bag, refusing zero
  retention and unknown settings, the export suite, and an identity migration.

The wire golden test drives the statically linked `PLUGIN` directly and does not load a built
library. See
[CONTRIBUTING.md](CONTRIBUTING.md#before-you-open-a-pull-request) for the full command sequence.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) and [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

## License

Licensed under Apache-2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
