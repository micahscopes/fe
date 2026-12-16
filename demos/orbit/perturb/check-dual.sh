#!/bin/sh
# Run from Fe root with the synthesis CLI. The generated test is disposable.
set -eu
src=5a749f23e3be47959a1bdad21a664cae412ded54:client_controls/sparse_clifford/sparse_clifford_control.fe
dir=$(mktemp -d /lab/argot/scratch/dual.XXXXXXXX)
trap 'rm -f "$dir/dual.fe"; rmdir "$dir"' EXIT
git show "$src" > "$dir/dual.fe"
cat >> "$dir/dual.fe" <<'FE'

// Basis in packed blade order 1, e0, e12, e012. Set ε=e0 and i=e12.
const DUAL_SUPPORT: usize = 0xc3
const DUAL_GP: SparsePlan = build_gp_plan<Cl201>(DUAL_SUPPORT,DUAL_SUPPORT)
#[test]
fn complex_dual_product() {
    assert(DUAL_GP.out_support == DUAL_SUPPORT && DUAL_GP.term_count == 12)
    // The 16 ordered basis pairs determine a bilinear product.
    for i in 0..4 {
        for j in 0..4 {
            var x: [i64;4] = [0;4]
            var y: [i64;4] = [0;4]
            x[i] = 1
            y[j] = 1
            let p = eval_plan_packed<4,4,4>(DUAL_GP,x,y)
            assert(p[0] == x[0]*y[0]-x[2]*y[2])
            assert(p[2] == x[0]*y[2]+x[2]*y[0])
            assert(p[1] == x[0]*y[1]-x[2]*y[3]+x[1]*y[0]-x[3]*y[2])
            assert(p[3] == x[0]*y[3]+x[2]*y[1]+x[1]*y[2]+x[3]*y[0])
        }
    }
}
FE
"$1" test --backend wasm "$dir/dual.fe"
