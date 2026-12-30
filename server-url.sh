#!/usr/bin/env bash
# Points the app and its tests at a server: `./server-url.sh https://chat.example.com`, or `local`.
set -eu
cd "$(dirname "$(readlink -f "$0")")/app"

to=${1:-}
[[ $to == local ]] && to=http://192.168.1.2:8787
if [[ ! $to =~ ^(https://[A-Za-z0-9.-]+(:[0-9]+)?|http://192\.168\.1\.2:8787)$ ]]; then
  echo "usage: ./server-url.sh https://your.domain | local" >&2
  exit 2
fi
from=$(sed -n 's/^const api = "\(.*\)\/v1"$/\1/p' app.ts)
[[ -n $from ]] || { echo "app.ts does not name a server" >&2; exit 1; }

socket() { printf 'wss://%s' "${1#*://}"; }
pattern() { printf '%s' "$1" | sed 's/\./\\./g'; }
sed -i \
  -e "s|$(pattern "$from")\([/\" \`]\)|$to\1|g" -e "s|$(pattern "$from")\$|$to|g" \
  -e "s|$(pattern "$(socket "$from")")|$(socket "$to")|g" \
  app.ts app.json app.contract ./*.test.contract
echo "The app now uses $to"
