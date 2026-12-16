import PassPaths
-- Wasm SHA-256 5b1c443a14f67ce8ec78b9c511bdbc0881536574b63c323a5be059907b3e5e48
-- Trace SHA-256 e8fd3f72c7e866f9dc6ea56f180a4396914cafdb5bb25da1651a47d4b17a3afd
namespace PathPhase.Orbit
open CyclicSquare
set_option maxHeartbeats 1000000

-- b65536@measured  command 4294967291  schedule 43690
def b65536_measured : List (Nat × Nat) :=
  [(1,1), (1,16384), (1,4096), (4,4096), (1,256), (16,1024), (16,256), (64,256), (1,1), (256,64), (256,16), (1024,16), (256,1), (4096,4), (4096,1), (16384,1)]
def b65536_measured_tree : Tree :=
  (.comp (.comp (.comp (.comp .pair .pair) (.comp .pair .pair)) (.comp (.comp .pair .pair) (.comp .pair .pair))) (.comp (.comp (.comp .pair .pair) (.comp .pair .pair)) (.comp (.comp .pair .pair) (.comp .pair .pair))))
theorem b65536_measured_correct (input : I → K) (k : I) :
    passes b65536_measured [2, 2, 2, 2, 2, 2, 2, 2] 0 (buffer input) k.val = fourier input k :=
  scheduled _ _ b65536_measured_tree (by decide +kernel) (by decide +kernel) (by decide +kernel) input k
#print axioms b65536_measured_correct

-- b65536@exposed  command 4294967289  schedule 174757
def b65536_exposed : List (Nat × Nat) :=
  [(1,1), (1,16384), (1,4096), (4,4096), (1,256), (16,1024), (16,256), (64,256), (1,1), (256,64), (256,16), (1024,16), (256,1), (4096,4), (4096,1), (16384,1)]
def b65536_exposed_tree : Tree :=
  (.comp (.comp (.comp (.comp .pair .pair) (.comp .pair .pair)) (.comp (.comp .pair .pair) (.comp .pair .pair))) (.comp (.comp (.comp .pair .pair) (.comp .pair .pair)) (.comp (.comp .pair .pair) (.comp .pair .pair))))
theorem b65536_exposed_correct (input : I → K) (k : I) :
    passes b65536_exposed [1, 1, 2, 2, 2, 2, 2, 2, 2] 0 (buffer input) k.val = fourier input k :=
  scheduled _ _ b65536_exposed_tree (by decide +kernel) (by decide +kernel) (by decide +kernel) input k
#print axioms b65536_exposed_correct

-- cached@measured  command 4294967288  schedule 62
def cached_measured : List (Nat × Nat) :=
  [(1,1), (1,16384), (1,4096), (4,4096), (1,256), (16,1024), (16,256), (64,256), (1,1), (256,64), (256,16), (1024,16), (256,1), (4096,4), (4096,1), (16384,1)]
def cached_measured_tree : Tree :=
  (.comp (.comp (.comp (.comp .pair .pair) (.comp .pair .pair)) (.comp (.comp .pair .pair) (.comp .pair .pair))) (.comp (.comp (.comp .pair .pair) (.comp .pair .pair)) (.comp (.comp .pair .pair) (.comp .pair .pair))))
theorem cached_measured_correct (input : I → K) (k : I) :
    passes cached_measured [2, 7, 7] 0 (buffer input) k.val = fourier input k :=
  scheduled _ _ cached_measured_tree (by decide +kernel) (by decide +kernel) (by decide +kernel) input k
#print axioms cached_measured_correct

-- cached@exposed  command 4294967287  schedule 221
def cached_exposed : List (Nat × Nat) :=
  [(1,1), (1,16384), (1,4096), (4,4096), (1,256), (16,1024), (16,256), (64,256), (1,1), (256,64), (256,16), (1024,16), (256,1), (4096,4), (4096,1), (16384,1)]
def cached_exposed_tree : Tree :=
  (.comp (.comp (.comp (.comp .pair .pair) (.comp .pair .pair)) (.comp (.comp .pair .pair) (.comp .pair .pair))) (.comp (.comp (.comp .pair .pair) (.comp .pair .pair)) (.comp (.comp .pair .pair) (.comp .pair .pair))))
theorem cached_exposed_correct (input : I → K) (k : I) :
    passes cached_exposed [1, 7, 1, 7] 0 (buffer input) k.val = fourier input k :=
  scheduled _ _ cached_exposed_tree (by decide +kernel) (by decide +kernel) (by decide +kernel) input k
#print axioms cached_exposed_correct

-- groups@measured  command 1  schedule 62
def groups_measured : List (Nat × Nat) :=
  [(1,1), (1,16384), (1,8192), (1,4096), (1,2048), (1,128), (32,128), (64,128), (128,128), (1,64), (1,32), (1,16), (1,1), (4096,1), (8192,1), (16384,1)]
def groups_measured_tree : Tree :=
  (.comp (.comp (.comp (.comp (.comp (.comp (.comp (.comp (.comp .pair .pair) .pair) .pair) .pair) (.comp .pair (.comp .pair (.comp .pair .pair)))) .pair) .pair) .pair) (.comp .pair (.comp .pair (.comp .pair .pair))))
theorem groups_measured_correct (input : I → K) (k : I) :
    passes groups_measured [2, 7, 7] 0 (buffer input) k.val = fourier input k :=
  scheduled _ _ groups_measured_tree (by decide +kernel) (by decide +kernel) (by decide +kernel) input k
#print axioms groups_measured_correct

-- groups@exposed  command 2  schedule 221
def groups_exposed : List (Nat × Nat) :=
  [(1,1), (1,16384), (1,8192), (1,4096), (1,256), (16,256), (32,256), (64,256), (1,64), (256,64), (1,32), (1,16), (1,1), (4096,1), (8192,1), (16384,1)]
def groups_exposed_tree : Tree :=
  (.comp (.comp (.comp (.comp (.comp (.comp (.comp (.comp .pair .pair) .pair) .pair) (.comp .pair (.comp .pair (.comp .pair .pair)))) (.comp .pair .pair)) .pair) .pair) (.comp .pair (.comp .pair (.comp .pair .pair))))
theorem groups_exposed_correct (input : I → K) (k : I) :
    passes groups_exposed [1, 7, 1, 7] 0 (buffer input) k.val = fourier input k :=
  scheduled _ _ groups_exposed_tree (by decide +kernel) (by decide +kernel) (by decide +kernel) input k
#print axioms groups_exposed_correct

-- rtx@replay  command 4294967286  schedule 506
def rtx_replay : List (Nat × Nat) :=
  [(1,1), (1,16384), (1,4096), (4,4096), (1,256), (16,1024), (16,256), (64,256), (1,1), (256,64), (256,16), (1024,16), (256,1), (4096,4), (4096,1), (16384,1)]
def rtx_replay_tree : Tree :=
  (.comp (.comp (.comp (.comp .pair .pair) (.comp .pair .pair)) (.comp (.comp .pair .pair) (.comp .pair .pair))) (.comp (.comp (.comp .pair .pair) (.comp .pair .pair)) (.comp (.comp .pair .pair) (.comp .pair .pair))))
theorem rtx_replay_correct (input : I → K) (k : I) :
    passes rtx_replay [2, 7, 7] 0 (buffer input) k.val = fourier input k :=
  scheduled _ _ rtx_replay_tree (by decide +kernel) (by decide +kernel) (by decide +kernel) input k
#print axioms rtx_replay_correct

-- grid@measured  command 3  schedule 2281964546
def grid_measured : List (Nat × Nat) :=
  [(1,1), (1,16384), (1,4096), (4,4096), (1,1024), (16,1024), (1,256), (64,256), (1,1), (256,64), (256,16), (1024,16), (256,4), (4096,4), (256,1), (16384,1)]
def grid_measured_tree : Tree :=
  (.comp (.comp (.comp (.comp (.comp .pair .pair) (.comp .pair .pair)) (.comp .pair .pair)) (.comp .pair .pair)) (.comp (.comp (.comp (.comp .pair .pair) (.comp .pair .pair)) (.comp .pair .pair)) (.comp .pair .pair)))
theorem grid_measured_correct (input : I → K) (k : I) :
    passes grid_measured [8, 8] 0 (buffer input) k.val = fourier input k :=
  scheduled _ _ grid_measured_tree (by decide +kernel) (by decide +kernel) (by decide +kernel) input k
#print axioms grid_measured_correct

-- axes@measured  command 4  schedule 2785087490
def axes_measured : List (Nat × Nat) :=
  [(1,1), (1,16384), (1,4096), (4,4096), (1,1024), (16,1024), (1,256), (64,256), (1,64), (256,64), (1,1), (1024,16), (1024,4), (4096,4), (1024,1), (16384,1)]
def axes_measured_tree : Tree :=
  (.comp (.comp (.comp (.comp (.comp (.comp .pair .pair) (.comp .pair .pair)) (.comp .pair .pair)) (.comp .pair .pair)) (.comp .pair .pair)) (.comp (.comp (.comp .pair .pair) (.comp .pair .pair)) (.comp .pair .pair)))
theorem axes_measured_correct (input : I → K) (k : I) :
    passes axes_measured [10, 6] 0 (buffer input) k.val = fourier input k :=
  scheduled _ _ axes_measured_tree (by decide +kernel) (by decide +kernel) (by decide +kernel) input k
#print axioms axes_measured_correct

-- prefix@exposed  command 5  schedule 2281964674
def prefix_exposed : List (Nat × Nat) :=
  [(1,1), (1,16384), (1,4096), (4,4096), (1,1024), (16,1024), (1,256), (64,256), (1,1), (256,64), (256,16), (1024,16), (256,4), (4096,4), (256,1), (16384,1)]
def prefix_exposed_tree : Tree :=
  (.comp (.comp (.comp (.comp (.comp .pair .pair) (.comp .pair .pair)) (.comp .pair .pair)) (.comp .pair .pair)) (.comp (.comp (.comp (.comp .pair .pair) (.comp .pair .pair)) (.comp .pair .pair)) (.comp .pair .pair)))
theorem prefix_exposed_correct (input : I → K) (k : I) :
    passes prefix_exposed [8, 8] 0 (buffer input) k.val = fourier input k :=
  scheduled _ _ prefix_exposed_tree (by decide +kernel) (by decide +kernel) (by decide +kernel) input k
#print axioms prefix_exposed_correct

-- Refuse a valid power of two attached to the wrong cut.
example : ¬ Valid (b65536_measured.set 1 (2,16384)) b65536_measured_tree := by decide +kernel
end PathPhase.Orbit
