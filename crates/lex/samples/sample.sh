#!/usr/bin/env bash
# Builds and publishes a release, a sample of the shell that the lexer colors.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${1:-$(git -C "$ROOT" describe --tags --always)}"
TARGETS=(x86_64-apple-darwin aarch64-apple-darwin)
declare -A sizes=()

log() { printf '%s %s\n' "$(date +%H:%M:%S)" "$*" >&2; }

function build {
    local target=$1
    log "building $target at $VERSION"
    cargo build --release --target "$target" 2>&1 | grep -v '^warning' || true
    sizes[$target]=$(wc -c < "$ROOT/target/$target/release/ded")
}

for target in "${TARGETS[@]}"; do
    if [[ -n "${SKIP:-}" && "$SKIP" == *"$target"* ]]; then
        continue
    fi
    build "$target"
done

case "${2:-publish}" in
    dry|--dry-run) log "a dry run, so nothing is published"; exit 0 ;;
    publish) ;;
    *) echo "unknown mode: $2" >&2; exit 64 ;;
esac

cat <<-EOF > "$ROOT/tmp/notes.md"
	# ded $VERSION
	Built for ${#TARGETS[@]} targets on $(uname -s).
	EOF

gh release create "v$VERSION" \
    --notes-file "$ROOT/tmp/notes.md" \
    "$ROOT"/target/*/release/ded
log "published v$VERSION, $((${sizes[aarch64-apple-darwin]:-0} / 1024)) KiB"
