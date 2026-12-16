#!/usr/bin/env bash
# Run from any directory in a checkout. All exports go in a fresh directory.
set -euo pipefail
cd "$(dirname "$0")/../../.."
out=$(mktemp -d "${TMPDIR:-/tmp}/fe-sphincs.XXXXXXXX")
echo "Writing replay files to $out"
if [[ -n ${LEAN_SPHINCS:-} ]]; then
    python3 demos/sphincs/check/public-vector.py "$LEAN_SPHINCS" > "$out/public.sig"
    export FE_SPHINCS_VECTOR="$out/public.sig"
fi
lean demos/sphincs/Checkpoints.lean
lean demos/shapes-const-probe/compact/Truncate.lean
if [[ -z ${FE:-} ]]; then
    cargo build --locked --profile test-release -p fe --no-default-features --features cranelift,wasm
    target=$(cargo metadata --locked --no-deps --format-version 1 | python3 -c 'import json,sys;print(json.load(sys.stdin)["target_directory"])')
    FE="$target/test-release/fe"
fi
"$FE" --version
for ingot in ingots/parallel_plan demos/sphincs/fe/{permutation,permutation_tests,chains,selection,tree,opening}; do
    "$FE" test --backend native -O 0 "$ingot"
done
if [[ ${NATIVE_ONLY:-0} == 1 ]]; then
    echo 'Native and standalone Lean checks complete. GPU and generated plan checks skipped.'
    exit 0
fi
export FE_GPU_ADAPTER=llvmpipe
export FE_KEYGEN_EXPORT="$out/top.wgsl" FE_SIGNING_EXPORT="$out/lower.wgsl"
export FE_CHECKPOINT_EXPORT="$out/cuts.wgsl"
# Use the public Rust vector replay even in a shell used for browser exports.
unset FE_SPHINCS_EXPORT
cargo test --locked --profile test-release -p fe-gpu --test sphincs_permutation --test truncate -- --nocapture --test-threads=1
node demos/sphincs/check/checkpoint-certificate.mjs "$out/cuts.plan" > "$out/Cuts.lean"
lean "$out/Cuts.lean"
node demos/sphincs/check/pack-checkpoints.mjs "$out" > "$out/checkpoints.js"
echo "Checked all fourteen plans. Browser replay is in $out/checkpoints.js"
