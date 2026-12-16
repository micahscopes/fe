import Packed
open Layer.Packed
set_option maxHeartbeats 4000000

namespace cached
-- WGSL SHA-256 9ac2118ed45d51cf47a2a118418b9768ae5421681cf5a6f12ac7cb97a8ec10bf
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
-- WGSL SHA-256 46cba2db806b9c2795cfb5f0ca7b05364037ad9785862057437b0cea94de409c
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
-- WGSL SHA-256 4f25b6ddff70a223013b48af6866e0c29584409e44c4daea1aea472b4fe709a0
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
-- WGSL SHA-256 41a77c1956aae70c1c99206da4df82a06e0bbf665f8009ba96416aa29914484b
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
-- WGSL SHA-256 64c0392e9c698a4fd28f73a3a4af5b241bb639e7b8f486ae607c1cf58069fafa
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
