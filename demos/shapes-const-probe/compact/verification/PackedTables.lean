import Packed
open Layer.Packed
set_option maxHeartbeats 4000000

namespace cached
-- WGSL SHA-256 6368a9139f13cd00e6587a6e1b892aa9eb6eff418dead907d5961f09d9df67d9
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
-- WGSL SHA-256 21bfbdda0a5f0b55a3d7a6e0c83cf752021200109da97d349bc6bd76a8aea10b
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

namespace cached2
-- WGSL SHA-256 4c59ac42b86e52c9a0f9192f3a4e6ca886aa72054f202d34091ecf2f488eea0b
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
end cached2

namespace cached4
-- WGSL SHA-256 3936dbb31a8dd28e544ac3a0be9488af2ecc952857cb5e844c77e438d119f144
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
end cached4

namespace striped2
-- WGSL SHA-256 9f80af1caac060082f14daa0da9bb6e5d9d795b8d7120fecf2c297ac43768969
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
end striped2

namespace striped4
-- WGSL SHA-256 5217121228725d998f655a26c2302fd1715ede6b6aee4b62525d9cedd4b890c7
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
end striped4

namespace striped8
-- WGSL SHA-256 b13b55a47dfba758e97fea499b51e6174450c60e99b03343e22ea0cceaf4073b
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
end striped8

namespace cachedL
-- WGSL SHA-256 5ab590be4e02b58fd9c44911fd0cdf5722387fb9b3975eed53e51d1c5d6837bb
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
-- WGSL SHA-256 df05c22ed23d5cb8f415225f9b66e7a89318a1fcd0a872b2dd2fcfc3269f6527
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
-- WGSL SHA-256 0411650578e7d04bd542aab3d9f08176372afd14e35a0d43d9e4b3fb50d23cfd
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
