#!/usr/bin/env bash
# Run two orders of each Vulkan schedule on either side of the CUDA control.
set -eu
root=$1
logs=$2
mkdir -p "$logs"
axes="$root/vk/axes@measured"
grid="$root/vk/grid@measured"
for i in 0 1 2; do
    cmp "$axes/input$i" "$grid/input$i"
    cmp <(tail -c 262144 "$axes/cuts$i") <(tail -c 262144 "$grid/cuts$i")
done
for i in 1 2 3 4; do
    case "$i" in
        1|4) order="cuda vk" ;;
        2|3) order="vk cuda" ;;
    esac
    for target in $order; do
        if [[ "$target" == cuda ]]; then
            args=("$root/paired-cuda" "$axes")
        elif (( i % 2 )); then
            args=("$root/vulkan" --poll "$axes" "$grid")
        else
            args=("$root/vulkan" --poll "$grid" "$axes")
        fi
        base="$logs/sona-vulkan-pair-$i-$target"
        gpu-run --timeout 100 "${args[@]}" > "$base.log" 2> "$base.err" || { cat "$base.err" >&2; exit 1; }
        head -1 "$base.log"
    done
done
