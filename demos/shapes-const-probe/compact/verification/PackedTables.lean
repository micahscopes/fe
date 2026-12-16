import Packed
open Layer.Packed
set_option maxHeartbeats 4000000

namespace cached
-- WGSL SHA-256 ef82cd7ddb6ec516c08a15948dc837aced00e11b8ea8de49170d3e20a27495dc
def tree := bush 4
def words : List Nat := [65535, 32769, 49155, 32772, 61455, 32784, 49200, 32832, 65535, 33024, 49920, 33792, 65280, 36864, 61440, 49152]
theorem checked : check tree words = true := by decide +kernel
theorem correct (r k s t j : Nat) (hr : r < 2^(s+t)) (hk : k < 64) (hj : j ≤ 6)
    (extent : tree.depth = s+t+7) :
    let d := s+j
    let z := pair d (s+t+6) (words[d]?.getD 0) (address 32 (s+t) r s j k)
    let phase := reference (2^d) (2^(d-(tree.widths d).1)) (2^(tree.depth-d-(tree.widths d).2))
    (z.1 % 2^32, z.2 % 2^32) =
      (phase (Layer.embed r k s j (2^t)), phase (Layer.embed r (k+64) s j (2^t))) :=
  emitted tree words checked r k s t j hr hk hj extent (by decide +kernel)
#print axioms correct
end cached

namespace cachedWin
-- WGSL SHA-256 58a228d0c986ecf16038a245534e646badccf69cce08412f354317c4ea890226
def tree := bush 4
def words : List Nat := [65535, 32769, 49155, 32772, 61455, 32784, 49200, 32832, 65535, 33024, 49920, 33792, 65280, 36864, 61440, 49152]
theorem checked : check tree words = true := by decide +kernel
theorem correct (r k s t j : Nat) (hr : r < 2^(s+t)) (hk : k < 64) (hj : j ≤ 6)
    (extent : tree.depth = s+t+7) :
    let d := s+j
    let z := pair d (s+t+6) (words[d]?.getD 0) (address 32 (s+t) r s j k)
    let phase := reference (2^d) (2^(d-(tree.widths d).1)) (2^(tree.depth-d-(tree.widths d).2))
    (z.1 % 2^32, z.2 % 2^32) =
      (phase (Layer.embed r k s j (2^t)), phase (Layer.embed r (k+64) s j (2^t))) :=
  emitted tree words checked r k s t j hr hk hj extent (by decide +kernel)
#print axioms correct
end cachedWin

namespace cachedL
-- WGSL SHA-256 06ccd98386373dbd0e4d8f9b9b33162ba47428f9abf6c21cc27605d4b84282f6
def tree := chain true 15
def words : List Nat := [65535, 32769, 32771, 32775, 32783, 32799, 32831, 32895, 33023, 33279, 33791, 34815, 36863, 40959, 49151, 65535]
theorem checked : check tree words = true := by decide +kernel
theorem correct (r k s t j : Nat) (hr : r < 2^(s+t)) (hk : k < 64) (hj : j ≤ 6)
    (extent : tree.depth = s+t+7) :
    let d := s+j
    let z := pair d (s+t+6) (words[d]?.getD 0) (address 32 (s+t) r s j k)
    let phase := reference (2^d) (2^(d-(tree.widths d).1)) (2^(tree.depth-d-(tree.widths d).2))
    (z.1 % 2^32, z.2 % 2^32) =
      (phase (Layer.embed r k s j (2^t)), phase (Layer.embed r (k+64) s j (2^t))) :=
  emitted tree words checked r k s t j hr hk hj extent (by decide +kernel)
#print axioms correct
end cachedL

namespace cachedR
-- WGSL SHA-256 2bbb1076816097fa41f74dfd5bd716d42bc78ef63e39ee5b891011cf362f4cb4
def tree := chain false 15
def words : List Nat := [65535, 65535, 65534, 65532, 65528, 65520, 65504, 65472, 65408, 65280, 65024, 64512, 63488, 61440, 57344, 49152]
theorem checked : check tree words = true := by decide +kernel
theorem correct (r k s t j : Nat) (hr : r < 2^(s+t)) (hk : k < 64) (hj : j ≤ 6)
    (extent : tree.depth = s+t+7) :
    let d := s+j
    let z := pair d (s+t+6) (words[d]?.getD 0) (address 32 (s+t) r s j k)
    let phase := reference (2^d) (2^(d-(tree.widths d).1)) (2^(tree.depth-d-(tree.widths d).2))
    (z.1 % 2^32, z.2 % 2^32) =
      (phase (Layer.embed r k s j (2^t)), phase (Layer.embed r (k+64) s j (2^t))) :=
  emitted tree words checked r k s t j hr hk hj extent (by decide +kernel)
#print axioms correct
end cachedR

namespace cached22
-- WGSL SHA-256 4b5e704019d57c4058e59ed50a729d84ad6e5680ca2e954984d1dbecba7d9653
def tree := Shape.join (bush 4) (chain false 5)
def words : List Nat := [4194303, 2097153, 3145731, 2097156, 3932175, 2097168, 3145776, 2097216, 4178175, 2097408, 3146496, 2098176, 3936000, 2101248, 3158016, 2113536, 4194303, 4128768, 4063232, 3932160, 3670016, 3145728]
theorem checked : check tree words = true := by decide +kernel
theorem correct (r k s t j : Nat) (hr : r < 2^(s+t)) (hk : k < 64) (hj : j ≤ 6)
    (extent : tree.depth = s+t+7) :
    let d := s+j
    let z := pair d (s+t+6) (words[d]?.getD 0) (address 32 (s+t) r s j k)
    let phase := reference (2^d) (2^(d-(tree.widths d).1)) (2^(tree.depth-d-(tree.widths d).2))
    (z.1 % 2^32, z.2 % 2^32) =
      (phase (Layer.embed r k s j (2^t)), phase (Layer.embed r (k+64) s j (2^t))) :=
  emitted tree words checked r k s t j hr hk hj extent (by decide +kernel)
#print axioms correct
end cached22
