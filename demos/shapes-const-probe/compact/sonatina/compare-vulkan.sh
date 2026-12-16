#!/usr/bin/env bash
# Balance backend order and alternate the order of the two Fe schedules.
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
if [[ ${3:-} == --three-way ]]; then
    orders=("cuda vk nv" "nv vk cuda" "vk nv cuda" "cuda nv vk" "nv cuda vk" "vk cuda nv")
    name=triple
elif [[ ${3:-} == --resident ]]; then
    orders=("nv vk" "vk nv" "vk nv" "nv vk")
    name=resident
elif [[ $# == 2 ]]; then
    orders=("cuda vk" "vk cuda" "vk cuda" "cuda vk")
    name=pair
else
    exit 2
fi
for index in "${!orders[@]}"; do
    i=$((index+1))
    order=${orders[index]}
    for target in $order; do
        if [[ "$target" == cuda ]]; then
            args=("$root/paired-cuda" "$axes")
        else
            if [[ "$target" == nv ]]; then
                args=("$root/replay-cuda" "$root")
            else
                args=("$root/vulkan" --poll)
            fi
            if [[ "$name" == resident ]]; then
                args+=(--resident)
            fi
            if (( i % 2 )); then
                args+=("$axes" "$grid")
            else
                args+=("$grid" "$axes")
            fi
        fi
        base="$logs/sona-vulkan-$name-$i-$target"
        gpu-run --timeout 100 "${args[@]}" > "$base.log" 2> "$base.err" || { cat "$base.err" >&2; exit 1; }
        head -1 "$base.log"
    done
done
