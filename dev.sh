#!/usr/bin/env bash
# Rebuilds, reinstalls and reopens Kuddu Chat on each save. Exact has no `dev` command for Android,
# so the app restarts and loses what is on screen.
set -u
cd "$(dirname "$(readlink -f "$0")")/app" || exit 1

export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
export KOTLINC="${KOTLINC:-$HOME/.local/share/exact-kotlin-2.2.21/kotlinc/bin/kotlinc}"
EXACT="${EXACT:-$HOME/Documents/exact/.local/bin/exact}"
# Building the notification package takes Gradle.
command -v gradle >/dev/null || PATH="/opt/gradle/gradle-8.14.3/bin:$PATH"
export PATH
PACKAGE=com.binaryshade.kuddu

stamp() {
  find . -path ./.exact -prune -o -type f \
    \( -name '*.contract' ! -name '*.test.contract' -o -name '*.forma' -o -name '*.ts' -o -name '*.kt' \
    -o -name app.json -o -path './assets/*' \) -printf '%p %T@ %s\n' | sort
}

deploy() {
  local out
  if ! out=$("$EXACT" check android 2>&1); then
    printf '%s\n' "$out"
    return 1
  fi
  local checkout="${EXACT_CHECKOUT:-$HOME/Documents/exact}"
  local app_dir="$PWD"
  # The development server on this PC has no HTTPS; a hosted one needs no exception.
  local cleartext=()
  if grep -q 'wss://192\.168\.1\.2:8787' app.json; then
    cleartext=(--allow-cleartext --origin wss://192.168.1.2:8787=ws://192.168.1.2:8787)
  fi
  if ! (
    cd "$checkout" || exit 1
    EXACT_ANDROID_TOOLS="$EXACT" ./android/hybrid/build.sh "$app_dir" \
    --profile host-dev --core "${cleartext[@]}" \
    --out "$app_dir/.exact/build/android/app.apk"
  ) >../build.log 2>&1; then
    tail -30 ../build.log
    return 1
  fi
  adb install -r .exact/build/android/app.apk >/dev/null || return 1
  # Some phones cover a fresh install with their own scan screen, so reopen until Kuddu Chat is in front.
  for _ in 1 2 3 4 5; do
    adb shell dumpsys activity activities | grep -m1 topResumedActivity | grep -q "$PACKAGE" ||
      adb shell am start -n "$PACKAGE/exact.android.ExactActivity" >/dev/null 2>&1
    sleep 1
  done
}

if [[ ${1:-} == --once ]]; then
  deploy
  exit $?
fi

echo "Watching $PWD. Ctrl+C stops."
last=""
while true; do
  now=$(stamp)
  if [[ $now != "$last" ]]; then
    last=$now
    start=$SECONDS
    if deploy; then
      echo "$(date +%T) on the phone after $((SECONDS - start)) s"
    else
      echo "$(date +%T) failed; waiting for the next save"
    fi
  fi
  sleep 1
done
