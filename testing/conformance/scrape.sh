#!/usr/bin/env bash
# Source from a suite launcher. Run the gate's signed subject on loopback.
: "${CONFORMANCE_OUT:?}" "${BUSBAR_CONFORMANCE_SUBJECT:?}" "${BUSBAR_CONFORMANCE_SUBJECT_PLUGIN:?}"
umask 077
work=$(mktemp -d)
pid=
cleanup() {
  if [ -n "$pid" ]; then
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  fi
  rm -rf "$work"
}
trap cleanup EXIT
printf '%s  %s\n%s  %s\n' \
  "$BUSBAR_CONFORMANCE_SUBJECT_SHA256" "$BUSBAR_CONFORMANCE_SUBJECT" \
  "$BUSBAR_CONFORMANCE_SUBJECT_PLUGIN_SHA256" "$BUSBAR_CONFORMANCE_SUBJECT_PLUGIN" |
  sha256sum --check --quiet
mkdir "$work/plugins"
cp "$BUSBAR_CONFORMANCE_SUBJECT_PLUGIN" "$work/plugins/"
for archive in "${BUSBAR_CONFORMANCE_PLUGINS_DIR:?}"/*.tar.gz; do
  if [ -f "$archive" ] && [ ! -f "$work/plugins/${archive##*/}" ]; then cp "$archive" "$work/plugins/"; fi
done
fetch=$(
  for archive in "$work"/plugins/*.tar.gz; do
    digest=$(sha256sum "$archive")
    jq -n --arg url "https://conformance.forge.example/plugins/${archive##*/}" \
      --arg digest "${digest%% *}" '{url:$url,sha256:$digest}'
  done | jq -s .
)
read -r data_port port < <(shuf -i 20000-49000 -n 2 | paste -sd ' ' -)
openssl rand -hex 32 | tr -d '\n' > "$work/signing.key"
openssl rand -hex 32 | tr -d '\n' > "$work/token"
digest=$(sha256sum "$work/token")
printf 'Authorization: Bearer %s\n' "$(cat "$work/token")" > "$work/auth-header"
jq -n --arg data "127.0.0.1:$data_port" --arg admin "127.0.0.1:$port" \
  --arg plugins "$work/plugins" --arg key "$work/signing.key" \
  --arg digest "${digest%% *}" --argjson fetch "$fetch" '
  {config_version:1, listen:$data, admin_listen:$admin,
   secrets:{file:{module:"file"}}, store:{module:"memory"}, providers:{},
   listen_insecure_transport:{accept:["plaintext"],reason:"Loopback conformance fixture"},
   admin_listen_insecure_transport:{accept:["plaintext"],reason:"Loopback conformance fixture"},
   plugins:{enabled:true,dir:$plugins,fetch:$fetch},
   "identity-providers":{"admin-tokens":{module:"admin-tokens",settings:{sha256:$digest}}},
   auth:{chain:["keys"],admin_auth:["admin-tokens"],signing_key:{file:$key}},
   export:{metrics:{module:"prometheus",settings:{buffer_seconds:60}}}}' > "$work/config.yaml"
(cd "$work" && BUSBAR_CONFIG="$work/config.yaml" exec "$BUSBAR_CONFORMANCE_SUBJECT") \
  > "$CONFORMANCE_OUT/subject.log" 2>&1 &
pid=$!
endpoint="http://127.0.0.1:$port"
for _ in $(seq 1 30); do
  if curl --silent --fail --max-time 2 --header "@$work/auth-header" \
    --output /dev/null "$endpoint/metrics"; then
    export BUSBAR_PROMETHEUS_ENDPOINT="$endpoint" BUSBAR_PROMETHEUS_TOKEN_FILE="$work/token"
    return 0
  fi
  kill -0 "$pid" 2>/dev/null || break
  sleep 1
done
echo "The signed exporter subject did not serve an authenticated scrape; see subject.log" >&2
return 1
