#!/usr/bin/env bash
# Source from a suite launcher. Run the gate's signed subject on loopback.
: "${CONFORMANCE_OUT:?}" "${BUSBAR_CONFORMANCE_SUBJECT:?}" "${BUSBAR_CONFORMANCE_SUBJECT_PLUGIN:?}"
umask 077
work=$(mktemp -d)
pid=
stop_subject() {
  if [ -n "$pid" ]; then
    if kill -0 "$pid" 2>/dev/null; then
      kill -TERM "$pid" 2>/dev/null || true
      for _ in $(seq 1 25); do
        kill -0 "$pid" 2>/dev/null || break
        sleep 0.2
      done
      kill -KILL "$pid" 2>/dev/null || true
    fi
    wait "$pid" 2>/dev/null || true
    pid=
  fi
}
cleanup() {
  stop_subject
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
pick_free_ports() {
  if command -v python3 >/dev/null 2>&1; then
    python3 -c '
import socket
socks, ports = [], []
for _ in range(2):
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s.bind(("127.0.0.1", 0))
    ports.append(str(s.getsockname()[1]))
    socks.append(s)
for s in socks:
    s.close()
print(" ".join(ports))
'
    return
  fi
  local picked=() candidate
  for candidate in $(shuf -i 20000-49000 -n 32); do
    if ! ( : > "/dev/tcp/127.0.0.1/$candidate" ) 2>/dev/null; then
      picked+=("$candidate")
      if [ "${#picked[@]}" -eq 2 ]; then
        printf '%s %s\n' "${picked[0]}" "${picked[1]}"
        return
      fi
    fi
  done
  shuf -i 20000-49000 -n 2 | paste -sd ' ' -
}
openssl rand -hex 32 | tr -d '\n' > "$work/signing.key"
openssl rand -hex 32 | tr -d '\n' > "$work/token"
digest=$(sha256sum "$work/token")
printf 'Authorization: Bearer %s\n' "$(cat "$work/token")" > "$work/auth-header"
for attempt in 1 2 3; do
  read -r data_port port < <(pick_free_ports)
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
  last_status=000
  for _ in $(seq 1 30); do
    last_status=$(curl --silent --noproxy '*' --max-time 2 --header "@$work/auth-header" \
      --output "$CONFORMANCE_OUT/last-scrape.body" --write-out '%{http_code}' \
      "$endpoint/metrics" || printf '000')
    if [ "$last_status" = "200" ]; then
      export BUSBAR_PROMETHEUS_ENDPOINT="$endpoint" BUSBAR_PROMETHEUS_TOKEN_FILE="$work/token"
      return 0
    fi
    kill -0 "$pid" 2>/dev/null || break
    sleep 1
  done
  stop_subject
  if [ "$attempt" -lt 3 ] && grep -qiE 'address already in use|bind' "$CONFORMANCE_OUT/subject.log" 2>/dev/null; then
    continue
  fi
  break
done
echo "The signed exporter subject did not serve an authenticated scrape (last HTTP status: ${last_status:-000}); see subject.log and last-scrape.body" >&2
if [ -s "$CONFORMANCE_OUT/last-scrape.body" ]; then
  head -c 512 "$CONFORMANCE_OUT/last-scrape.body" >&2
  printf '\n' >&2
fi
return 1
