# Executed via /bin/sh -c with fixed arguments. CWD is a mode-0700 staging
# directory beside the installation; no caller-supplied path is shell code.
set -u
parent=$1
target=$2
identity=$3
expected=$4
platform=$5
original_path=${PATH:-/usr/bin:/bin}
PATH=/usr/bin:/bin
work=$(pwd -P) || exit 1
case "$work" in */.kun-update-*) ;; *) exit 1 ;; esac

case "$platform" in
    macos)
        incoming=next.app
        binary=/Contents/MacOS/KunTerminal
        inspect() { /usr/bin/stat -f '%d:%i' "$1"; }
        checksum() { LC_ALL=C /usr/bin/shasum -a 256 "$1"; }
        ;;
    linux)
        incoming=next
        binary=
        inspect() { /usr/bin/stat -c '%d:%i' "$1"; }
        checksum() { /usr/bin/sha256sum "$1"; }
        ;;
    *) exit 1 ;;
esac

start() {
    # Never give a new terminal a working directory that is about to vanish.
    cd "${HOME:-/}" || cd / || exit 1
    PATH=$original_path
    exec "$target$binary" "$@"
}

cleanup() {
    # Only updater-owned paths. Never remove a backup here.
    /bin/rm -R "$incoming" startup failed 2>/dev/null || :
    cd / && /bin/rmdir "$work" 2>/dev/null || :
}

restore() {
    if [ -e "$target" ] || [ -L "$target" ]; then
        [ "$(inspect "$target")" = "$new_identity" ] || exit 1
        /bin/mv "$target" failed || exit 1
    fi
    /bin/mv previous "$target" || exit 1
    start &
    cleanup
    exit 1
}

# The old process owns shutdown. Do not force quit it or change its files
# if it is still waiting for a document, a session or any other activity.
tries=0
while kill -0 "$parent" 2>/dev/null; do
    tries=$((tries+1))
    if [ "$tries" -gt 600 ]; then cleanup; exit 1; fi
    /bin/sleep 0.1
done
# Two independent app launches must not overwrite each other's backup.
lock="$target.kun-update-lock"
/bin/mkdir "$lock" || { cleanup; exit 1; }
trap '/bin/rmdir "$lock" 2>/dev/null || :' EXIT
if [ "$(inspect "$target")" != "$identity" ] || [ -L "$target" ]; then
    cleanup
    exit 1
fi
# Verify the staged binary once more after the wait. The signed macOS
# executable seals the plist and resource manifest as well.
result=$(checksum "$incoming$binary") || result=invalid
if [ "${result%% *}" != "$expected" ] || [ -L "$incoming" ] ||
   { [ "$platform" = macos ] && ! /usr/bin/codesign --verify --strict --deep "$incoming"; }; then
    start &
    cleanup
    exit 1
fi
new_identity=$(inspect "$incoming") || exit 1
if [ "$(inspect "$target")" != "$identity" ]; then cleanup; exit 1; fi
if ! /bin/mv "$target" previous; then
    start &
    cleanup
    exit 1
fi
if ! /bin/mv "$incoming" "$target"; then
    restore
fi
start --kun-update-started >startup &
child=$!
tries=0
while ! /usr/bin/grep -qx KUNTERMINAL_READY startup 2>/dev/null; do
    if ! kill -0 "$child" 2>/dev/null; then
        # A short-lived program can exit between grep and kill.
        /usr/bin/grep -qx KUNTERMINAL_READY startup 2>/dev/null && break
        restore
    fi
    tries=$((tries+1))
    # Never replace a still-running application. On a startup hang retain
    # the previous bundle in this private directory for manual recovery.
    [ "$tries" -le 600 ] || exit 1
    /bin/sleep 0.1
done
/bin/rm -R previous || exit 1
cleanup
