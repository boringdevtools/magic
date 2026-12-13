#!/bin/sh
# stamp: palette plugin, protocol v1. Reads one JSON object per line on stdin, writes one per line
# on stdout. No jq: the host's messages start with {"type":"<t>","id":<n>, so plain string cuts
# are enough for the fields used here. Logs go to stderr (the daemon log).

msg_id() { t=${1#*\"id\":}; printf '%s' "${t%%[,\}]*}"; }

item() { # id title subtitle -> one item object; Enter copies the title (host-side, no round trip)
  printf '{"id":"%s","title":"%s","subtitle":"%s","copy":"%s"}' "$1" "$2" "$3" "$2"
}

while IFS= read -r line; do
  case "$line" in
  *'"type":"hello"'*)
    echo '{"type":"ready","v":1}'
    ;;
  *'"type":"query"'*)
    id=$(msg_id "$line")
    printf '{"type":"items","id":%s,"items":[%s,%s,%s],"more":false}\n' "$id" \
      "$(item iso "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "ISO 8601, UTC")" \
      "$(item epoch "$(date +%s)" "Unix seconds")" \
      "$(item day "$(date +%Y-%m-%d)" "Local date")"
    ;;
  *'"type":"cli"'*)
    id=$(msg_id "$line")
    printf '{"type":"cli_out","id":%s,"stream":"out","text":"%s\\n"}\n' "$id" "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    printf '{"type":"done","id":%s,"code":0}\n' "$id"
    ;;
  *'"type":"shutdown"'*)
    exit 0
    ;;
  *'"type":"event"'* | *'"type":"effect_result"'* | *'"type":"cancel"'* | *'"type":"editor"'*)
    ;; # no reply expected
  *)
    # children, action, preview: every request id needs exactly one terminal answer
    id=$(msg_id "$line")
    printf '{"type":"done","id":%s}\n' "$id"
    ;;
  esac
done
