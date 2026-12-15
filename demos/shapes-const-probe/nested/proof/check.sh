#!/usr/bin/env bash
# Pair an externally built compiler with its matching Lean reader.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd -P)
root=$(git -C "$here" rev-parse --show-toplevel)
fe=$(realpath "${1:?path to the spec-ir compiler}")
spec=$(realpath "${2:?path to fe-spec}")
scratch=$(realpath "${3:?directory for generated IR}")
[[ $("$fe" --version) == *"(5064417bb9)"* ]]
[[ $(git -C "$spec" rev-parse HEAD) == ae5832a17d391c16cc75411f8fa26ac8a48a36eb ]]
test -z "$(git -C "$spec" status --porcelain --untracked-files=no)"
out=$(mktemp -d "$scratch/products.XXXXXXXX")
echo "Export directory $out"
(cd "$spec" && lake build Tests.Support)
sources() {
    local dest=$1 impl=$2 client=$3
    (cd "$spec" && lake env lean --run "$here/Sources.lean" \
        "$dest/spec-ir.library.json" "$dest/ProductProof.spec-ir.json" "$impl" "$client/src/lib.fe")
}
check() {
    local client=$1 dest=$2 impl=$3
    mkdir -p "$dest"
    "$fe" build --emit spec-ir --contract ProductProof --out-dir "$dest" "$client" || return 1
    sources "$dest" "$impl" "$client" || return 1
    (cd "$spec" && lake env lean --run "$here/Check.lean" \
        "$dest/spec-ir.library.json" "$dest/ProductProof.spec-ir.json")
}
check "$here" "$out/real" "$root/ingots/wide32/src/lib.fe"

# Negative control. Rebuild with the actual carry removed in a disposable
# independent client. Never edit the implementation being measured.
tmp=$(mktemp -d "$root/.wide-mutation.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
mkdir -p "$tmp/client/src" "$tmp/wide32/src"
cp "$here/src/lib.fe" "$tmp/client/src/"
sed 's|../../../../ingots/wide32|../wide32|' "$here/fe.toml" >"$tmp/client/fe.toml"
cp "$root/ingots/wide32/fe.toml" "$tmp/wide32/"
sed 's/let left = ah \* bl + (low >> 16)/let left = ah * bl/' \
    "$root/ingots/wide32/src/lib.fe" >"$tmp/wide32/src/lib.fe"
if sources "$out/real" "$tmp/wide32/src/lib.fe" "$tmp/client" >"$out/stale.log" 2>&1; then
    echo 'stale source escaped detection' >&2
    exit 1
fi
grep 'stale source wide32/src/lib.fe' "$out/stale.log"
if check "$tmp/client" "$out/mutant" "$tmp/wide32/src/lib.fe" >"$out/mutant.log" 2>&1; then
    echo 'missing carry escaped detection' >&2
    exit 1
fi
grep 'recv_Sequential mismatch at' "$out/mutant.log"
