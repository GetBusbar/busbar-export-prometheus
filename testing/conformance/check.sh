#!/usr/bin/env bash
set -euo pipefail
: "${BUSBAR_CONFORMANCE_ACTIVE_TOOLS:?The pinned instruments must be staged by the gate}"
: "${CONFORMANCE_SUITE:?}"
: "${BUSBAR_CONFORMANCE_SUBJECT_TEXT:?}"
tools="$BUSBAR_CONFORMANCE_ACTIVE_TOOLS/$CONFORMANCE_SUITE"
revision=$(cat "$tools/revision")
. "$(dirname "$0")/scrape.sh"

case "$CONFORMANCE_SUITE" in
  promtool)
    name='Prometheus promtool check metrics'
    version=$revision
    if [ -f "$tools/commit" ]; then
      commit=$(cat "$tools/commit")
    else
      commit=$revision
    fi
    passed=0; failed=0; skipped=0; control=fail; negative=not-red
    if curl --silent --show-error --fail --noproxy '*' --max-time 10 --header "@$work/auth-header" \
      --header 'Accept: text/plain;version=0.0.4' "$endpoint/metrics" > "$CONFORMANCE_OUT/metrics.prom" 2> "$CONFORMANCE_OUT/metrics-curl.log" \
      && grep -Eq '^[^#[:space:]]' "$CONFORMANCE_OUT/metrics.prom" \
      && "$tools/promtool" check metrics < "$CONFORMANCE_OUT/metrics.prom" > "$CONFORMANCE_OUT/promtool.log" 2>&1; then
      passed=$((passed + 1))
    else
      failed=$((failed + 1))
    fi
    if curl --silent --show-error --fail --noproxy '*' --max-time 10 --header "@$work/auth-header" \
      --header 'Accept: text/plain;version=0.0.4' "$endpoint/metrics/hooks" > "$CONFORMANCE_OUT/metrics-hooks.prom" 2> "$CONFORMANCE_OUT/metrics-hooks-curl.log" \
      && "$tools/promtool" check metrics < "$CONFORMANCE_OUT/metrics-hooks.prom" > "$CONFORMANCE_OUT/promtool-hooks.log" 2>&1; then
      passed=$((passed + 1))
    else
      failed=$((failed + 1))
    fi
    if printf '# HELP example An example gauge.\n# TYPE example gauge\nexample 1\n' | "$tools/promtool" check metrics > "$CONFORMANCE_OUT/reference.log" 2>&1; then
      control=pass
    fi
    broken_rc=0
    printf 'broken{\n' | "$tools/promtool" check metrics > "$CONFORMANCE_OUT/broken.log" 2>&1 || broken_rc=$?
    if [ "$broken_rc" -eq 1 ] && grep -qiE 'error while parsing|unexpected|parse|invalid' "$CONFORMANCE_OUT/broken.log"; then
      negative=graded-red
    fi
    ;;
  openmetrics)
    name='Prometheus OpenMetrics 1.0 exporter protocol and parser'
    version=1.0.0
    commit=$revision
    passed=0; failed=1; skipped=0; control=fail; negative=not-red; subject_rc=1
    for leg in subject reference broken; do
      rc=0
      BUSBAR_PROMETHEUS_LEG="$leg" "$tools/test2json" "$tools/openmetrics.test" \
        -test.v=test2json -test.timeout=90s -test.run '^TestExposition$' \
        > "$CONFORMANCE_OUT/$leg.jsonl" 2>&1 || rc=$?
      case "$leg:$rc" in
        subject:*) subject_rc=$rc ;;
        reference:0) control=pass ;;
        reference:*) control=fail ;;
        broken:*)
          negative=not-red
          if jq -se 'any(.[]; .Action == "fail" and
            .Test == "TestExposition/broken/syntax/om1/abnf_grammar_and_semantics")' \
            "$CONFORMANCE_OUT/broken.jsonl" > /dev/null 2>&1; then
            negative=graded-red
          fi
          ;;
      esac
    done
    # Count the upstream assertion subtests in Go's event stream.
    counts=$(jq -rs '
      map(select((.Action == "pass" or .Action == "fail" or .Action == "skip")
        and (.Test // "" | test("^TestExposition/exporter/[^/]+/om1/[^_/][^/]*$"))))
      | [(map(select(.Action=="pass"))|length),
         (map(select(.Action=="fail"))|length),
         (map(select(.Action=="skip"))|length)] | @tsv
      ' "$CONFORMANCE_OUT/subject.jsonl" 2>/dev/null || true)
    if [ -n "$counts" ]; then
      read -r passed failed skipped <<< "$counts"
    fi
    ;;
  *) exit 1 ;;
esac
status=fail
if [ "$passed" -gt 0 ] && [ "$failed" -eq 0 ] && [ "${subject_rc:-0}" -eq 0 ] && [ "$control" = pass ] && [ "$negative" = graded-red ]; then status=pass; fi
jq -n --arg name "$name" --arg version "$version" --arg commit "$commit" \
  --argjson passed "$passed" --argjson failed "$failed" --argjson skipped "$skipped" \
  --arg control "$control" --arg negative "$negative" '
  {schema:"busbar.conformance.report/1",kind:"conformance",origin:"third-party",
   suite:{name:$name,version:$version,commit:$commit},
   passed:$passed,failed:$failed,skipped:$skipped,total:($passed+$failed+$skipped),
   controls:{control:$control,negative_control:$negative}}' > "$CONFORMANCE_OUT/report.json"
jq -n --arg suite "$CONFORMANCE_SUITE" --arg status "$status" --arg version "$version" \
  --arg standard "$name" --arg plan "$BUSBAR_CONFORMANCE_SUBJECT_TEXT" '
  {suite:$suite,status:$status,armed:true,standard:$standard,plan:$plan,spec_version:$version}' \
  > "$CONFORMANCE_OUT/verdict.json"
test "$status" = pass
