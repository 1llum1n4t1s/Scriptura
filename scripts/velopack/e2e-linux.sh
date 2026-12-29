#!/usr/bin/env bash
set -euo pipefail
umask 022

pack_id=ScripturaVelopackTest
usage() { echo 'usage: e2e-linux.sh <absolute-empty-work-directory> --old <packages-9.0.0> --new <packages-9.0.1>' >&2; exit 2; }
[[ $# -ge 1 ]] || usage
work="$1"; shift
old=''; new=''
while [[ $# -gt 0 ]]; do
  case "$1" in
    --old) [[ $# -ge 2 ]] || usage; old="$2"; shift ;;
    --new) [[ $# -ge 2 ]] || usage; new="$2"; shift ;;
    *) usage ;;
  esac
  shift
done
[[ "$work" = /* && -d "$work" && ! -L "$work" && -z "$(ls -A "$work")" ]] || { echo 'The work directory must be an empty, ordinary, absolute directory.' >&2; exit 1; }
[[ -d "$old" && -d "$new" ]] || usage
case "$(uname -m)" in
  x86_64) channel=linux-x64 ;;
  aarch64) channel=linux-arm64 ;;
  *) echo 'Unsupported CPU.' >&2; exit 1 ;;
esac

step() { printf '\n==== %s\n' "$*"; }
fail() { printf 'ASSERT FAILED: %s\n' "$*" >&2; exit 1; }

mkdir -p "$work"/{home,xdg,shome,claude,tmp,feed,"Apps dir",x}
export HOME="$work/home" XDG_CONFIG_HOME="$work/xdg" SCRIPTURA_HOME="$work/shome"
export CLAUDE_CONFIG_DIR="$work/claude" TMPDIR="$work/tmp"
unset APPIMAGE APPDIR SCRIPTURA_UPDATE_FEED_DIR SCRIPTURA_UPDATE_ALLOW_UNSIGNED SCRIPTURA_CONFIG SCRIPTURA_WORKER || true
state="$SCRIPTURA_HOME/state"
autostart="$XDG_CONFIG_HOME/autostart/com.kagayoi.$pack_id.update.desktop"
settings="$CLAUDE_CONFIG_DIR/settings.json"
packages="/var/tmp/velopack/$pack_id/packages"
[[ "$pack_id" = ScripturaVelopackTest ]] || fail 'unexpected packId'
rm -rf "/var/tmp/velopack/$pack_id"
export SCRIPTURA_UPDATE_ALLOW_UNSIGNED=1

app="$work/Apps dir/$pack_id.AppImage"
cp "$old/$pack_id-$channel.AppImage" "$app"
chmod 755 "$app"
app="$(realpath "$app")"
log="$state/app-update.log"
registration="$state/setup-registration.json"
DOWNLOAD_LOG_PATTERN='Downloaded("9.0.1")'

cat > "$settings" <<'JSON'
{
  "hooks": {
    "Stop": [
      { "hooks": [ { "type": "command", "command": "echo unrelated-stop-hook" } ] }
    ]
  }
}
JSON

app_pids() {
  local dir value exe
  for dir in /proc/[0-9]*; do
    value="$(tr '\0' '\n' < "$dir/environ" 2>/dev/null | sed -n 's/^APPIMAGE=//p')" || continue
    value="${value%%$'\n'*}"
    [[ -n "$value" && "$(realpath -m "$value")" = "$app" ]] || continue
    exe="$(readlink -f "$dir/exe" 2>/dev/null || true)"
    [[ "$exe" = "$app" ]] && continue
    printf '%s\n' "${dir#/proc/}"
  done
}

diagnostics() {
  local status=$?
  if [[ $status -ne 0 ]]; then
    {
      echo '---- diagnostics ----'
      if [[ -n "${APPIMAGE_EXTRACT_AND_RUN:-}" ]]; then echo 'mode: extract-and-run'; else echo 'mode: fuse'; fi
      echo '-- app-update.log'; cat "$log" 2>/dev/null || true
      echo '-- app-update.json'; cat "$state/app-update.json" 2>/dev/null || true
      echo '-- setup-registration.json'; cat "$registration" 2>/dev/null || true
      echo '-- settings.json'; cat "$settings" 2>/dev/null || true
      echo '-- autostart'; cat "$autostart" 2>/dev/null || true
      echo '-- packages'; ls -la "$packages" 2>/dev/null || true
      echo '-- processes'
      for pid in $(app_pids); do echo "$pid $(readlink "/proc/$pid/exe" 2>/dev/null)"; done
      echo '-- stderr files'; tail -n +1 "$work"/*.err 2>/dev/null || true
      echo '-- update-apply (apply) output'; tail -n +1 "$work"/apply.out 2>/dev/null || true
    } >&2
  fi
  pkill -f 'sleep 6007' 2>/dev/null || true
  for pid in $(app_pids); do kill "$pid" 2>/dev/null || true; done
  exit "$status"
}
trap diagnostics EXIT

appimage_version() {
  local dir; dir="$(mktemp -d "$work/x/v.XXXXXX")"
  ( cd "$dir" && env -u APPIMAGE_EXTRACT_AND_RUN -u NO_CLEANUP "$app" --appimage-extract >/dev/null 2>&1 ) || return 1
  sed -n 's:.*<version>\(.*\)</version>.*:\1:p' "$dir/squashfs-root/usr/bin/sq.version"
}

wait_until() {
  local seconds="$1"; shift
  for _ in $(seq 1 "$((seconds * 2))"); do
    if "$@"; then return 0; fi
    sleep 0.5
  done
  return 1
}

json() { python3 -c 'import json,sys; v=json.load(open(sys.argv[1])); print(eval(sys.argv[2], {"v": v}))' "$@"; }
json_status() { python3 -c 'import json,sys; print(json.loads(sys.argv[1])["status"])' "$1"; }

assert_registration() {
  python3 - "$registration" "$app" "$1" <<'PY' || fail "setup-registration.json does not record the AppImage, version $1 and a registered result"
import json, sys
path, app, version = sys.argv[1:]
values = []
def walk(v):
    if isinstance(v, dict):
        for x in v.values(): walk(x)
    elif isinstance(v, list):
        for x in v: walk(x)
    else:
        values.append(v)
walk(json.load(open(path)))
assert app in values, values
assert version in values, values
assert "registered" in values, values
PY
}

assert_stop_hooks() {
  python3 - "$settings" "$app" "$1" <<'PY' || fail "hooks are not as expected ($1)"
import json, sys
path, app, mode = sys.argv[1:]
hooks = json.load(open(path))["hooks"]
def commands(event):
    return [h["command"] for e in hooks.get(event, []) for h in e["hooks"]]
def mine(event):
    return [c for c in commands(event) if f'"{app}" hook' in c]
assert "echo unrelated-stop-hook" in commands("Stop"), commands("Stop")
events = ["Stop", "PostToolUse", "PostToolUseFailure", "SessionStart"]
if mode == "present":
    expected = {"Stop": 0, "PostToolUse": 2, "PostToolUseFailure": 2, "SessionStart": 1}
    for event in events:
        assert len(mine(event)) == expected[event], (event, commands(event))
else:
    for event in events:
        assert not mine(event) and app not in "".join(commands(event)), (event, commands(event))
PY
}

start_resident() {
  local n="$1" i
  for i in $(seq 1 "$n"); do
    sleep 6007 | "$app" hook >/dev/null 2>"$work/resident-$i.err" &
  done
}

step 'launch mode'
if out="$(timeout 60 "$app" --version </dev/null 2>&1)" && grep -q '^scriptura ' <<<"$out"; then
  echo "FUSE mount: $out"
else
  echo "FUSE launch failed ($out); falling back to APPIMAGE_EXTRACT_AND_RUN=1"
  export APPIMAGE_EXTRACT_AND_RUN=1 NO_CLEANUP=1
  out="$(timeout 60 "$app" --version </dev/null 2>&1)" || fail "the AppImage does not start: $out"
  grep -q '^scriptura ' <<<"$out" || fail "unexpected --version output: $out"
fi
[[ "$(appimage_version)" = 9.0.0 ]] || fail 'the installed AppImage is not 9.0.0'

step 'A. registration on a launch with no arguments'
mkdir -p "$state"
printf '{"last_checked_at": %s}\n' "$(date +%s)" > "$state/app-update.json"
timeout 60 "$app" </dev/null >"$work/launch-a.out" 2>"$work/launch-a.err" || fail 'the launch with no arguments failed'
[[ -f "$registration" ]] || fail 'setup-registration.json was not written'
assert_registration 9.0.0
[[ -f "$autostart" ]] || fail "the autostart entry was not created: $autostart"
grep -qxF "X-Scriptura-Executable=$app" "$autostart" || fail 'the autostart entry does not point at the AppImage'
grep -qxF "Exec=/usr/bin/env \"SCRIPTURA_HOME=$SCRIPTURA_HOME\" \"$app\" update-apply" "$autostart" || fail 'unexpected Exec line'
grep -qxF 'X-GNOME-Autostart-enabled=true' "$autostart" || fail 'autostart is not enabled'
assert_stop_hooks present
before="$(sha256sum "$settings" "$registration" "$autostart")"
timeout 60 "$app" </dev/null >/dev/null 2>>"$work/launch-a.err" || fail 'the second launch failed'
[[ "$(sha256sum "$settings" "$registration" "$autostart")" = "$before" ]] || fail 'the second launch changed the registration'
echo 'registered once; the second launch was a no-op'

step 'B. concurrent hooks download once'
cp "$new/releases.$channel.json" "$new/$pack_id-9.0.1-$channel-full.nupkg" "$work/feed/"
export SCRIPTURA_UPDATE_FEED_DIR="$work/feed"
printf '{}\n' > "$state/app-update.json"
[[ ! -e "$packages" || -z "$(find "$packages" -maxdepth 1 -name '*.nupkg')" ]] || fail 'a package was downloaded before B'
pids=()
for i in 1 2 3; do
  ( printf '{}' | "$app" hook >"$work/hook-$i.out" 2>"$work/hook-$i.err" ) &
  pids+=("$!")
done
for pid in "${pids[@]}"; do wait "$pid" || fail "a hook exited with a failure (pid $pid)"; done
downloaded() { grep -q "$DOWNLOAD_LOG_PATTERN" "$log" 2>/dev/null; }
wait_until 30 downloaded || fail 'the update was not downloaded'
[[ "$(grep -c "$DOWNLOAD_LOG_PATTERN" "$log")" = 1 ]] || fail 'the update was downloaded more than once'
[[ "$(find "$packages" -maxdepth 1 -name '*.nupkg' | wc -l)" = 1 && -f "$packages/$pack_id-9.0.1-$channel-full.nupkg" ]] || fail 'unexpected package folder contents'
[[ "$(json "$state/app-update.json" 'v.get("last_checked_at") is not None')" = True ]] || fail 'last_checked_at was not recorded'
for i in 1 2 3; do
  if [[ -s "$work/hook-$i.out" ]]; then
    grep -qiE 'auto-update|app-update' "$work/hook-$i.out" && fail "a hook wrote update diagnostics to stdout: $(cat "$work/hook-$i.out")"
  fi
done
[[ "$(appimage_version)" = 9.0.0 ]] || fail 'the AppImage changed before apply'
echo 'downloaded exactly once'

step 'C. update-apply is busy while hooks run'
start_resident 2
has_two() { [[ "$(app_pids | wc -l)" -eq 2 ]]; }
wait_until 60 has_two || fail "expected two running hook processes, found $(app_pids | wc -l)"
set +e
result="$(timeout 60 "$app" update-apply </dev/null)"; code=$?
set -e
echo "$result (exit $code)"
[[ "$(json_status "$result")" = busy ]] || fail "expected busy: $result"
[[ "$(app_pids | wc -l)" -eq 2 ]] || fail 'update-apply stopped a running hook'
[[ "$(appimage_version)" = 9.0.0 ]] || fail 'the AppImage changed while busy'

step 'D. apply when nothing else runs'
pkill -f 'sleep 6007' 2>/dev/null || true
no_sessions() { [[ -z "$(app_pids)" ]]; }
wait_until 60 no_sessions || fail "hook processes did not exit: $(app_pids | tr '\n' ' ')"
chmod o+w "$packages"
set +e
result="$(timeout 60 "$app" update-apply </dev/null)"; code=$?
set -e
chmod o-w "$packages"
echo "$result (exit $code)"
[[ $code = 2 && "$(json_status "$result")" = untrusted ]] || fail 'a world-writable package folder must be refused'
timeout 60 "$app" update-apply </dev/null >"$work/apply.out" 2>"$work/apply.err" || fail "update-apply failed: $(cat "$work/apply.out" "$work/apply.err")"
result="$(sed -n '1p' "$work/apply.out")"
echo "$result"
[[ "$result" = '{"status":"applied","version":"9.0.1"}' ]] || fail "expected applied 9.0.1: $result"
expected="$(python3 -c 'import hashlib,sys,zipfile; z=zipfile.ZipFile(sys.argv[1]); n=[x for x in z.namelist() if x.lower().endswith(".appimage")]; assert len(n)==1, n; print(hashlib.sha256(z.read(n[0])).hexdigest())' "$new/$pack_id-9.0.1-$channel-full.nupkg")"
replaced() { [[ "$(sha256sum "$app" | cut -d ' ' -f 1)" = "$expected" ]]; }
wait_until 120 replaced || fail 'the AppImage was not replaced with 9.0.1'
[[ -x "$app" ]] || fail 'the replaced AppImage is not executable'
[[ "$(appimage_version)" = 9.0.1 ]] || fail 'the AppImage is not 9.0.1 after the update'
wait_until 60 no_sessions || fail "the updater did not finish or the app was relaunched: $(app_pids | tr '\n' ' ')"
settings_before="$(sha256sum "$settings")"
timeout 60 "$app" </dev/null >/dev/null 2>"$work/launch-d.err" || fail 'the launch after the update failed'
assert_registration 9.0.1
[[ "$(sha256sum "$settings")" = "$settings_before" ]] || fail 'the launch after the update rewrote settings.json'
assert_stop_hooks present
result="$(timeout 60 "$app" update-apply </dev/null)" || fail "update-apply failed after the update: $result"
[[ "$result" = '{"status":"nothingPending"}' ]] || fail "expected nothingPending: $result"
echo 'applied 9.0.1'

step 'D2. a renamed AppImage takes over the autostart entry'
moved="$(dirname "$app")/$pack_id-moved.AppImage"
mv "$app" "$moved"
timeout 60 "$moved" </dev/null >/dev/null 2>"$work/launch-moved.err" || fail 'the launch of the renamed AppImage failed'
grep -qxF "X-Scriptura-Executable=$moved" "$autostart" || fail 'the autostart entry did not follow the renamed AppImage'
mv "$moved" "$app"
timeout 60 "$app" </dev/null >/dev/null 2>>"$work/launch-moved.err" || fail 'the launch after renaming back failed'
grep -qxF "X-Scriptura-Executable=$app" "$autostart" || fail 'the autostart entry did not follow the AppImage back'
assert_stop_hooks present

step 'E. uninstall-setup'
plan="$(timeout 60 "$app" uninstall-setup --json </dev/null)" || fail 'uninstall-setup (plan) failed'
[[ "$(json_status "$plan")" = planned && -f "$autostart" && -f "$registration" ]] || fail 'the plan must not change anything'
assert_stop_hooks present
removed="$(timeout 60 "$app" uninstall-setup --apply --json </dev/null)" || fail 'uninstall-setup --apply failed'
echo "$removed"
[[ "$(json_status "$removed")" = removed ]] || fail 'uninstall-setup did not report removed'
[[ ! -e "$autostart" ]] || fail 'the autostart entry was not removed'
[[ ! -e "$registration" ]] || fail 'setup-registration.json was not removed'
assert_stop_hooks absent

step 'all Linux Setup E2E assertions passed'
