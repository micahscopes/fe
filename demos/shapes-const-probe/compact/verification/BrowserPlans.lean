import Readers
import Association
-- Wasm e742c0d4bc07b5fa41265390a0a955c7150fd6e57884ebafff39389a01e5ea08 receipt 894d1aaed6323e3d90dc6d672741061ae627b63e4b40cbfe406336da411ac58a Fe source 6141e2a40e014da2e38d8d0946a0fa8380cc690ebdf219e27afec159c3aa6cc7
open Readers Readers.Certificate
set_option maxHeartbeats 4000000
namespace cached_private
def prices : Profile := ⟨[[22642,23605,142427,113934],[20759,52018,143189,111529],[20839,50855,141105,117260],[20759,46728,141586,113292],[20679,46447,134412,117260],[20679,46407,137618,111409],[20719,45525,135895,116618],[20558,48732,136657,112572],[23284,49573,137739,120025],[20759,45485,136336,111328],[20718,45766,134653,0],[20719,47088,136496,0],[20839,45926,135134,0],[20679,45124,0,0],[20678,44684,0,0],[20639,0,0,0]], 22905, false, 4⟩
def dual : List Nat := [298003,291951,251493,317462,291413,247829,223785,180161,157517,111328,182186,157139,113515,88268,44684,20639,0]
def launches : List (List Nat) := [[0,2,0,256,0,1,4,0],[2,7,1,128,1,0,0,0],[9,7,1,128,0,1,0,2]]
theorem checked : valid prices dual 0 0 launches = true := by decide +kernel
def displayed : List (List Nat) := [[0,0,2,0,256,0,1,4,0],[0,0,2,0,256,0,1,4,0],[1,2,7,1,128,1,0,0,0],[1,2,7,1,128,1,0,0,0],[1,2,7,1,128,1,0,0,0],[1,2,7,1,128,1,0,0,0],[1,2,7,1,128,1,0,0,0],[1,2,7,1,128,1,0,0,0],[1,2,7,1,128,1,0,0,0],[2,9,7,1,128,0,1,0,2],[2,9,7,1,128,0,1,0,2],[2,9,7,1,128,0,1,0,2],[2,9,7,1,128,0,1,0,2],[2,9,7,1,128,0,1,0,2],[2,9,7,1,128,0,1,0,2],[2,9,7,1,128,0,1,0,2]]
theorem projection : displayed = layerViews 0 launches := by decide +kernel
theorem coverage : displayed.length = 16 := by
  rw [projection]
  simpa using layerCoverage checked
example : displayed ≠ layerViews 0 [[0,2,0,256,0,1,4,1],[2,7,1,128,1,0,0,0],[9,7,1,128,0,1,0,2]] := by decide +kernel
#print axioms projection
#print axioms coverage
theorem best : Path (edge prices) 0 16 298003 ∧
    ∀ alt, Path (edge prices) 0 16 alt → 298003 ≤ alt :=
  verified prices dual launches (by decide +kernel) rfl checked
example : valid prices dual 0 0 [[0,2,0,256,0,1,4,1],[2,7,1,128,1,0,0,0],[9,7,1,128,0,1,0,2]] = false := by decide +kernel
example : lower prices [298004,291951,251493,317462,291413,247829,223785,180161,157517,111328,182186,157139,113515,88268,44684,20639,0] = false := by decide +kernel
#print axioms checked
#print axioms best
end cached_private
namespace cached_visible
def prices : Profile := ⟨[[22642,23605,142427,113934],[20759,52018,143189,111529],[20839,50855,141105,117260],[20759,46728,141586,113292],[20679,46447,134412,117260],[20679,46407,137618,111409],[20719,45525,135895,116618],[20558,48732,136657,112572],[23284,49573,137739,120025],[20759,45485,136336,111328],[20718,45766,134653,0],[20719,47088,136496,0],[20839,45926,135134,0],[20679,45124,0,0],[20678,44684,0,0],[20639,0,0,0]], 22905, true, 4⟩
def dual : List Nat := [337498,291951,251493,317462,291413,247829,223785,180161,157517,111328,182186,157139,113515,88268,44684,20639,0]
def launches : List (List Nat) := [[0,1,0,512,0,1,2,1],[1,7,1,128,1,0,0,0],[8,1,0,512,0,1,2,0],[9,7,1,128,1,0,0,2]]
theorem checked : valid prices dual 0 0 launches = true := by decide +kernel
def displayed : List (List Nat) := [[0,0,1,0,512,0,1,2,1],[1,1,7,1,128,1,0,0,0],[1,1,7,1,128,1,0,0,0],[1,1,7,1,128,1,0,0,0],[1,1,7,1,128,1,0,0,0],[1,1,7,1,128,1,0,0,0],[1,1,7,1,128,1,0,0,0],[1,1,7,1,128,1,0,0,0],[2,8,1,0,512,0,1,2,0],[3,9,7,1,128,1,0,0,2],[3,9,7,1,128,1,0,0,2],[3,9,7,1,128,1,0,0,2],[3,9,7,1,128,1,0,0,2],[3,9,7,1,128,1,0,0,2],[3,9,7,1,128,1,0,0,2],[3,9,7,1,128,1,0,0,2]]
theorem projection : displayed = layerViews 0 launches := by decide +kernel
theorem coverage : displayed.length = 16 := by
  rw [projection]
  simpa using layerCoverage checked
example : displayed ≠ layerViews 0 [[0,1,0,512,0,1,2,0],[1,7,1,128,1,0,0,0],[8,1,0,512,0,1,2,0],[9,7,1,128,1,0,0,2]] := by decide +kernel
#print axioms projection
#print axioms coverage
theorem best : Path (edge prices) 0 16 337498 ∧
    ∀ alt, Path (edge prices) 0 16 alt → 337498 ≤ alt :=
  verified prices dual launches (by decide +kernel) rfl checked
example : valid prices dual 0 0 [[0,1,0,512,0,1,2,0],[1,7,1,128,1,0,0,0],[8,1,0,512,0,1,2,0],[9,7,1,128,1,0,0,2]] = false := by decide +kernel
example : lower prices [337499,291951,251493,317462,291413,247829,223785,180161,157517,111328,182186,157139,113515,88268,44684,20639,0] = false := by decide +kernel
#print axioms checked
#print axioms best
end cached_visible
namespace local_private
def prices : Profile := ⟨[[22642,23605,142427,0],[20759,52018,143189,0],[20839,50855,141105,0],[20759,46728,141586,0],[20679,46447,134412,0],[20679,46407,137618,0],[20719,45525,135895,0],[20558,48732,136657,0],[23284,49573,137739,0],[20759,45485,136336,0],[20718,45766,134653,0],[20719,47088,136496,0],[20839,45926,135134,0],[20679,45124,0,0],[20678,44684,0,0],[20639,0,0,0]], 22905, false, 1⟩
def dual : List Nat := [512716,509870,466206,436110,392446,366478,323094,297166,254664,225529,182186,157139,113515,88268,44684,20639,0]
def launches : List (List Nat) := [[0,2,0,256,0,1,4,0],[2,2,0,256,1,0,4,0],[4,2,0,256,0,1,4,0],[6,2,0,256,1,0,4,0],[8,2,0,256,0,1,4,0],[10,2,0,256,1,0,4,0],[12,2,0,256,0,1,4,0],[14,2,0,256,1,0,4,2]]
theorem checked : valid prices dual 0 0 launches = true := by decide +kernel
def displayed : List (List Nat) := [[0,0,2,0,256,0,1,4,0],[0,0,2,0,256,0,1,4,0],[1,2,2,0,256,1,0,4,0],[1,2,2,0,256,1,0,4,0],[2,4,2,0,256,0,1,4,0],[2,4,2,0,256,0,1,4,0],[3,6,2,0,256,1,0,4,0],[3,6,2,0,256,1,0,4,0],[4,8,2,0,256,0,1,4,0],[4,8,2,0,256,0,1,4,0],[5,10,2,0,256,1,0,4,0],[5,10,2,0,256,1,0,4,0],[6,12,2,0,256,0,1,4,0],[6,12,2,0,256,0,1,4,0],[7,14,2,0,256,1,0,4,2],[7,14,2,0,256,1,0,4,2]]
theorem projection : displayed = layerViews 0 launches := by decide +kernel
theorem coverage : displayed.length = 16 := by
  rw [projection]
  simpa using layerCoverage checked
example : displayed ≠ layerViews 0 [[0,2,0,256,0,1,4,1],[2,2,0,256,1,0,4,0],[4,2,0,256,0,1,4,0],[6,2,0,256,1,0,4,0],[8,2,0,256,0,1,4,0],[10,2,0,256,1,0,4,0],[12,2,0,256,0,1,4,0],[14,2,0,256,1,0,4,2]] := by decide +kernel
#print axioms projection
#print axioms coverage
theorem best : Path (edge prices) 0 16 512716 ∧
    ∀ alt, Path (edge prices) 0 16 alt → 512716 ≤ alt :=
  verified prices dual launches (by decide +kernel) rfl checked
example : valid prices dual 0 0 [[0,2,0,256,0,1,4,1],[2,2,0,256,1,0,4,0],[4,2,0,256,0,1,4,0],[6,2,0,256,1,0,4,0],[8,2,0,256,0,1,4,0],[10,2,0,256,1,0,4,0],[12,2,0,256,0,1,4,0],[14,2,0,256,1,0,4,2]] = false := by decide +kernel
example : lower prices [512717,509870,466206,436110,392446,366478,323094,297166,254664,225529,182186,157139,113515,88268,44684,20639,0] = false := by decide +kernel
#print axioms checked
#print axioms best
end local_private
namespace local_visible
def prices : Profile := ⟨[[22642,23605,142427,0],[20759,52018,143189,0],[20839,50855,141105,0],[20759,46728,141586,0],[20679,46447,134412,0],[20679,46407,137618,0],[20719,45525,135895,0],[20558,48732,136657,0],[23284,49573,137739,0],[20759,45485,136336,0],[20718,45766,134653,0],[20719,47088,136496,0],[20839,45926,135134,0],[20679,45124,0,0],[20678,44684,0,0],[20639,0,0,0]], 22905, true, 1⟩
def dual : List Nat := [555417,509870,466206,436110,392446,366478,323094,297166,254664,225529,182186,157139,113515,88268,44684,20639,0]
def launches : List (List Nat) := [[0,1,0,512,0,1,2,1],[1,1,0,512,1,0,2,0],[2,2,0,256,0,1,4,0],[4,2,0,256,1,0,4,0],[6,2,0,256,0,1,4,0],[8,2,0,256,1,0,4,0],[10,2,0,256,0,1,4,0],[12,2,0,256,1,0,4,0],[14,2,0,256,0,1,4,2]]
theorem checked : valid prices dual 0 0 launches = true := by decide +kernel
def displayed : List (List Nat) := [[0,0,1,0,512,0,1,2,1],[1,1,1,0,512,1,0,2,0],[2,2,2,0,256,0,1,4,0],[2,2,2,0,256,0,1,4,0],[3,4,2,0,256,1,0,4,0],[3,4,2,0,256,1,0,4,0],[4,6,2,0,256,0,1,4,0],[4,6,2,0,256,0,1,4,0],[5,8,2,0,256,1,0,4,0],[5,8,2,0,256,1,0,4,0],[6,10,2,0,256,0,1,4,0],[6,10,2,0,256,0,1,4,0],[7,12,2,0,256,1,0,4,0],[7,12,2,0,256,1,0,4,0],[8,14,2,0,256,0,1,4,2],[8,14,2,0,256,0,1,4,2]]
theorem projection : displayed = layerViews 0 launches := by decide +kernel
theorem coverage : displayed.length = 16 := by
  rw [projection]
  simpa using layerCoverage checked
example : displayed ≠ layerViews 0 [[0,1,0,512,0,1,2,0],[1,1,0,512,1,0,2,0],[2,2,0,256,0,1,4,0],[4,2,0,256,1,0,4,0],[6,2,0,256,0,1,4,0],[8,2,0,256,1,0,4,0],[10,2,0,256,0,1,4,0],[12,2,0,256,1,0,4,0],[14,2,0,256,0,1,4,2]] := by decide +kernel
#print axioms projection
#print axioms coverage
theorem best : Path (edge prices) 0 16 555417 ∧
    ∀ alt, Path (edge prices) 0 16 alt → 555417 ≤ alt :=
  verified prices dual launches (by decide +kernel) rfl checked
example : valid prices dual 0 0 [[0,1,0,512,0,1,2,0],[1,1,0,512,1,0,2,0],[2,2,0,256,0,1,4,0],[4,2,0,256,1,0,4,0],[6,2,0,256,0,1,4,0],[8,2,0,256,1,0,4,0],[10,2,0,256,0,1,4,0],[12,2,0,256,1,0,4,0],[14,2,0,256,0,1,4,2]] = false := by decide +kernel
example : lower prices [555418,509870,466206,436110,392446,366478,323094,297166,254664,225529,182186,157139,113515,88268,44684,20639,0] = false := by decide +kernel
#print axioms checked
#print axioms best
end local_visible
def pricesL : Profile := ⟨[[10336,12400,34784,16144],[10336,12432,34784,16144],[10336,12416,34784,16144],[10336,12400,34816,16144],[10336,12400,34784,16144],[10336,12432,34784,16144],[10336,12432,34784,16144],[10336,12400,34784,16176],[10336,12400,34784,16176],[10336,12400,34784,1184],[10336,12400,34784,0],[10336,12400,34784,0],[10336,12400,1088,0],[10336,12400,0,0],[10336,1184,0,0],[1216,0,0,0]], 0, false, 1⟩
def dualL : List Nat := [29728,27664,17328,29632,27568,17232,23920,13584,11520,1184,13488,11424,1088,11520,1184,1216,0]
theorem againstL (c : Nat) (h : Path (edge pricesL) 0 16 c) : 28928 ≤ c := by
  have lo : lower pricesL dualL = true := by decide +kernel
  exact Nat.le_trans (show 28928 ≤ value dualL 0 by decide +kernel) (alternative lo rfl h)
#print axioms againstL
def pricesR : Profile := ⟨[[10368,12448,35248,16336],[10368,12448,35248,16336],[10368,12480,35248,16336],[10368,12448,35248,16336],[10368,12448,35248,16336],[10368,12464,35248,16336],[10368,12480,35248,16336],[10368,12448,35248,16352],[10368,12448,35248,16368],[10368,12448,35264,1184],[10368,12448,35248,0],[10368,12464,35248,0],[10368,12480,1088,0],[10368,12448,0,0],[10368,1184,0,0],[1216,0,0,0]], 0, false, 1⟩
def dualR : List Nat := [29968,27888,17520,29872,27792,17424,24000,13632,11552,1184,13536,11456,1088,11552,1184,1216,0]
theorem againstR (c : Nat) (h : Path (edge pricesR) 0 16 c) : 28928 ≤ c := by
  have lo : lower pricesR dualR = true := by decide +kernel
  exact Nat.le_trans (show 28928 ≤ value dualR 0 by decide +kernel) (alternative lo rfl h)
#print axioms againstR
namespace rtx_replay
def prices : Profile := ⟨[[10304,12448,35072,15296],[10304,12448,35056,15296],[10304,12448,35056,15296],[10304,12448,35056,15296],[10304,12448,35056,15264],[10304,12480,35056,15296],[10304,12480,35056,15296],[10304,12448,35056,15328],[10304,12448,35056,15328],[10304,12448,35072,1184],[10304,12448,35056,0],[10304,12464,35056,0],[10304,12464,1088,0],[10304,12448,0,0],[10304,1184,0,0],[1216,0,0,0]], 0, false, 1⟩
def dual : List Nat := [28928,26784,16480,28832,26656,16384,23936,13632,11488,1184,13536,11392,1088,11488,1184,1216,0]
def launches : List (List Nat) := [[0,2,0,256,0,1,4,0],[2,7,1,512,1,0,0,0],[9,7,1,512,0,1,0,2]]
theorem checked : valid prices dual 0 0 launches = true := by decide +kernel
def displayed : List (List Nat) := [[0,0,2,0,256,0,1,4,0],[0,0,2,0,256,0,1,4,0],[1,2,7,1,512,1,0,0,0],[1,2,7,1,512,1,0,0,0],[1,2,7,1,512,1,0,0,0],[1,2,7,1,512,1,0,0,0],[1,2,7,1,512,1,0,0,0],[1,2,7,1,512,1,0,0,0],[1,2,7,1,512,1,0,0,0],[2,9,7,1,512,0,1,0,2],[2,9,7,1,512,0,1,0,2],[2,9,7,1,512,0,1,0,2],[2,9,7,1,512,0,1,0,2],[2,9,7,1,512,0,1,0,2],[2,9,7,1,512,0,1,0,2],[2,9,7,1,512,0,1,0,2]]
theorem projection : displayed = layerViews 0 launches := by decide +kernel
theorem coverage : displayed.length = 16 := by
  rw [projection]
  simpa using layerCoverage checked
example : displayed ≠ layerViews 0 [[0,2,0,256,0,1,4,1],[2,7,1,512,1,0,0,0],[9,7,1,512,0,1,0,2]] := by decide +kernel
#print axioms projection
#print axioms coverage
theorem best : Path (edge prices) 0 16 28928 ∧
    ∀ alt, Path (edge prices) 0 16 alt → 28928 ≤ alt :=
  verified prices dual launches (by decide +kernel) rfl checked
example : valid prices dual 0 0 [[0,2,0,256,0,1,4,1],[2,7,1,512,1,0,0,0],[9,7,1,512,0,1,0,2]] = false := by decide +kernel
example : lower prices [28929,26784,16480,28832,26656,16384,23936,13632,11488,1184,13536,11392,1088,11488,1184,1216,0] = false := by decide +kernel
#print axioms checked
#print axioms best
end rtx_replay
namespace group_private
def launches : List (List Nat) := [[0,2,0,256,0,1,4,0],[2,7,1,128,1,0,0,0],[9,7,1,128,0,1,0,2]]
def displayed : List (List Nat) := [[0,0,2,0,256,0,1,4,0],[0,0,2,0,256,0,1,4,0],[1,2,7,1,128,1,0,0,0],[1,2,7,1,128,1,0,0,0],[1,2,7,1,128,1,0,0,0],[1,2,7,1,128,1,0,0,0],[1,2,7,1,128,1,0,0,0],[1,2,7,1,128,1,0,0,0],[1,2,7,1,128,1,0,0,0],[2,9,7,1,128,0,1,0,2],[2,9,7,1,128,0,1,0,2],[2,9,7,1,128,0,1,0,2],[2,9,7,1,128,0,1,0,2],[2,9,7,1,128,0,1,0,2],[2,9,7,1,128,0,1,0,2],[2,9,7,1,128,0,1,0,2]]
def alternatives : List (List Nat) := [[0,1,2,0,0,0],[0,2,3,1,23850,0],[0,3,4,2,1325,0],[0,4,5,3,1325,0],[0,5,9,6,0,1],[5,6,9,7,0,1],[6,7,9,8,0,1],[7,8,9,0,0,0],[0,9,10,5,6,0],[0,10,11,5,89,0],[0,11,12,5,130,0],[0,12,16,13,0,1],[12,13,16,14,0,1],[13,14,16,15,0,1],[14,15,16,0,0,0]]
theorem splits : Association.Joint.Active.decisions [2,7,7] = alternatives := by native_decide
example : Association.Joint.Active.decisions [2,7,7] ≠ alternatives.reverse := by native_decide
#print axioms splits
theorem geometry : launches = cached_private.launches := by decide +kernel
theorem projection : displayed = layerViews 0 launches := by decide +kernel
theorem coverage : displayed.length = 16 := by decide +kernel
theorem widths : launches.map (fun row => row[1]!) = [2,7,7] := by decide +kernel
theorem estimate : (Association.Joint.Active.target false + 500) / 1000 = 284215 := by decide +kernel
#print axioms geometry
#print axioms projection
#print axioms estimate
end group_private
namespace group_visible
def launches : List (List Nat) := [[0,1,0,512,0,1,2,1],[1,7,1,128,1,0,0,0],[8,1,0,512,0,1,2,0],[9,7,1,128,1,0,0,2]]
def displayed : List (List Nat) := [[0,0,1,0,512,0,1,2,1],[1,1,7,1,128,1,0,0,0],[1,1,7,1,128,1,0,0,0],[1,1,7,1,128,1,0,0,0],[1,1,7,1,128,1,0,0,0],[1,1,7,1,128,1,0,0,0],[1,1,7,1,128,1,0,0,0],[1,1,7,1,128,1,0,0,0],[2,8,1,0,512,0,1,2,0],[3,9,7,1,128,1,0,0,2],[3,9,7,1,128,1,0,0,2],[3,9,7,1,128,1,0,0,2],[3,9,7,1,128,1,0,0,2],[3,9,7,1,128,1,0,0,2],[3,9,7,1,128,1,0,0,2],[3,9,7,1,128,1,0,0,2]]
def alternatives : List (List Nat) := [[0,1,2,0,0,0],[0,2,3,1,1223,0],[0,3,4,2,1223,0],[0,4,8,5,0,1],[4,5,8,6,0,1],[5,6,8,7,0,1],[6,7,8,0,0,0],[0,8,10,4,151,0],[8,9,10,0,0,0],[0,10,11,4,190,0],[0,11,12,4,209,0],[0,12,16,13,0,1],[12,13,16,14,0,1],[13,14,16,15,0,1],[14,15,16,0,0,0]]
theorem splits : Association.Joint.Active.decisions [1,7,1,7] = alternatives := by native_decide
example : Association.Joint.Active.decisions [1,7,1,7] ≠ alternatives.reverse := by native_decide
#print axioms splits
theorem geometry : launches = cached_visible.launches := by decide +kernel
theorem projection : displayed = layerViews 0 launches := by decide +kernel
theorem coverage : displayed.length = 16 := by decide +kernel
theorem widths : launches.map (fun row => row[1]!) = [1,7,1,7] := by decide +kernel
theorem estimate : (Association.Joint.Active.target true + 500) / 1000 = 319479 := by decide +kernel
#print axioms geometry
#print axioms projection
#print axioms estimate
end group_visible
namespace layout1
def hidden : Profile := ⟨[[22642,23605,142427,113614],[20759,52018,143189,112571],[20839,50855,141105,118382],[20759,46728,141586,116539],[20679,46447,134412,118703],[20679,46407,137618,114575],[20719,45525,135895,118302],[20558,48732,136657,118061],[23284,49573,137739,134613],[20759,45485,136336,127399],[20718,45766,134653,0],[20719,47088,136496,0],[20839,45926,135134,0],[20679,45124,0,0],[20678,44684,0,0],[20639,0,0,0]], 22905, false, 1⟩
def visible : Profile := ⟨[[22642,23605,142427,113614],[20759,52018,143189,112571],[20839,50855,141105,118382],[20759,46728,141586,116539],[20679,46447,134412,118703],[20679,46407,137618,114575],[20719,45525,135895,118302],[20558,48732,136657,118061],[23284,49573,137739,134613],[20759,45485,136336,127399],[20718,45766,134653,0],[20719,47088,136496,0],[20839,45926,135134,0],[20679,45124,0,0],[20678,44684,0,0],[20639,0,0,0]], 22905, true, 1⟩
def h : List Nat := [315196,309064,268686,320628,294579,250995,229274,185650,173588,127399,182186,157139,113515,88268,44684,20639,0]
def v : List Nat := [354611,309064,268686,320628,294579,250995,229274,185650,173588,127399,182186,157139,113515,88268,44684,20639,0]
theorem joint (x y : Nat) (px : Path (edge hidden) 0 16 x)
    (py : Path (edge visible) 0 16 y) :
    Path (edge cached_private.prices) 0 16 298003 ∧
    Path (edge cached_visible.prices) 0 16 337498 ∧ 298003 + 337498 ≤ x + y := by
  have hx : lower hidden h = true := by decide +kernel
  have hy : lower visible v = true := by decide +kernel
  exact ⟨cached_private.best.1, cached_visible.best.1,
    Nat.le_trans (show 298003 + 337498 ≤ value h 0 + value v 0 by decide +kernel)
      (Nat.add_le_add (alternative hx rfl px) (alternative hy rfl py))⟩
#print axioms joint
end layout1
namespace layout2
def hidden : Profile := ⟨[[22642,23605,142427,115697],[20759,52018,143189,118181],[20839,50855,141105,120547],[20759,46728,141586,119465],[20679,46447,134412,119664],[20679,46407,137618,119023],[20719,45525,135895,119464],[20558,48732,136657,118423],[23284,49573,137739,124354],[20759,45485,136336,118742],[20718,45766,134653,0],[20719,47088,136496,0],[20839,45926,135134,0],[20679,45124,0,0],[20678,44684,0,0],[20639,0,0,0]], 22905, false, 2⟩
def visible : Profile := ⟨[[22642,23605,142427,115697],[20759,52018,143189,118181],[20839,50855,141105,120547],[20759,46728,141586,119465],[20679,46447,134412,119664],[20679,46407,137618,119023],[20719,45525,135895,119464],[20558,48732,136657,118423],[23284,49573,137739,124354],[20759,45485,136336,118742],[20718,45766,134653,0],[20719,47088,136496,0],[20839,45926,135134,0],[20679,45124,0,0],[20678,44684,0,0],[20639,0,0,0]], 22905, true, 2⟩
def h : List Nat := [308704,305858,262194,324556,298908,255324,229636,186012,164931,118742,182186,157139,113515,88268,44684,20639,0]
def v : List Nat := [351405,305858,262194,324556,298908,255324,229636,186012,164931,118742,182186,157139,113515,88268,44684,20639,0]
theorem joint (x y : Nat) (px : Path (edge hidden) 0 16 x)
    (py : Path (edge visible) 0 16 y) :
    Path (edge cached_private.prices) 0 16 298003 ∧
    Path (edge cached_visible.prices) 0 16 337498 ∧ 298003 + 337498 ≤ x + y := by
  have hx : lower hidden h = true := by decide +kernel
  have hy : lower visible v = true := by decide +kernel
  exact ⟨cached_private.best.1, cached_visible.best.1,
    Nat.le_trans (show 298003 + 337498 ≤ value h 0 + value v 0 by decide +kernel)
      (Nat.add_le_add (alternative hx rfl px) (alternative hy rfl py))⟩
#print axioms joint
end layout2
namespace layout4
def hidden : Profile := ⟨[[22642,23605,142427,113934],[20759,52018,143189,111529],[20839,50855,141105,117260],[20759,46728,141586,113292],[20679,46447,134412,117260],[20679,46407,137618,111409],[20719,45525,135895,116618],[20558,48732,136657,112572],[23284,49573,137739,120025],[20759,45485,136336,111328],[20718,45766,134653,0],[20719,47088,136496,0],[20839,45926,135134,0],[20679,45124,0,0],[20678,44684,0,0],[20639,0,0,0]], 22905, false, 4⟩
def visible : Profile := ⟨[[22642,23605,142427,113934],[20759,52018,143189,111529],[20839,50855,141105,117260],[20759,46728,141586,113292],[20679,46447,134412,117260],[20679,46407,137618,111409],[20719,45525,135895,116618],[20558,48732,136657,112572],[23284,49573,137739,120025],[20759,45485,136336,111328],[20718,45766,134653,0],[20719,47088,136496,0],[20839,45926,135134,0],[20679,45124,0,0],[20678,44684,0,0],[20639,0,0,0]], 22905, true, 4⟩
def h : List Nat := [298003,291951,251493,317462,291413,247829,223785,180161,157517,111328,182186,157139,113515,88268,44684,20639,0]
def v : List Nat := [337498,291951,251493,317462,291413,247829,223785,180161,157517,111328,182186,157139,113515,88268,44684,20639,0]
theorem joint (x y : Nat) (px : Path (edge hidden) 0 16 x)
    (py : Path (edge visible) 0 16 y) :
    Path (edge cached_private.prices) 0 16 298003 ∧
    Path (edge cached_visible.prices) 0 16 337498 ∧ 298003 + 337498 ≤ x + y := by
  have hx : lower hidden h = true := by decide +kernel
  have hy : lower visible v = true := by decide +kernel
  exact ⟨cached_private.best.1, cached_visible.best.1,
    Nat.le_trans (show 298003 + 337498 ≤ value h 0 + value v 0 by decide +kernel)
      (Nat.add_le_add (alternative hx rfl px) (alternative hy rfl py))⟩
#print axioms joint
end layout4
namespace mixed_hidden
def dual : List Nat := [298003,291951,251493,317462,291413,247829,223785,180161,157517,111328,182186,157139,113515,88268,44684,20639,0]
def allowed (i j c : Nat) :=
  edge layout1.hidden i j c ∨ edge layout2.hidden i j c ∨ edge layout4.hidden i j c

theorem boundAll : ∀ i j c, allowed i j c → value dual i ≤ c + value dual j := by
  have h1 : lower layout1.hidden dual = true := by decide +kernel
  have h2 : lower layout2.hidden dual = true := by decide +kernel
  have h4 : lower layout4.hidden dual = true := by decide +kernel
  intro i j c h
  rcases h with h|h|h
  · exact bound h1 i j c h
  · exact bound h2 i j c h
  · exact bound h4 i j c h

theorem lowerAll {i j c : Nat} (terminal : value dual j = 0)
    (path : Path allowed i j c) : value dual i ≤ c := by
  induction path with
  | done i => exact Nat.le_of_eq terminal
  | step h _ ih =>
    exact Nat.le_trans (boundAll _ _ _ h) (Nat.add_le_add_left (ih terminal) _)

theorem best (c : Nat) (path : Path allowed 0 16 c) :
    Path (edge cached_private.prices) 0 16 298003 ∧ 298003 ≤ c :=
  ⟨cached_private.best.1, lowerAll rfl path⟩
#print axioms best
end mixed_hidden
namespace mixed_visible
def dual : List Nat := [337498,291951,251493,317462,291413,247829,223785,180161,157517,111328,182186,157139,113515,88268,44684,20639,0]
def allowed (i j c : Nat) :=
  edge layout1.visible i j c ∨ edge layout2.visible i j c ∨ edge layout4.visible i j c

theorem boundAll : ∀ i j c, allowed i j c → value dual i ≤ c + value dual j := by
  have h1 : lower layout1.visible dual = true := by decide +kernel
  have h2 : lower layout2.visible dual = true := by decide +kernel
  have h4 : lower layout4.visible dual = true := by decide +kernel
  intro i j c h
  rcases h with h|h|h
  · exact bound h1 i j c h
  · exact bound h2 i j c h
  · exact bound h4 i j c h

theorem lowerAll {i j c : Nat} (terminal : value dual j = 0)
    (path : Path allowed i j c) : value dual i ≤ c := by
  induction path with
  | done i => exact Nat.le_of_eq terminal
  | step h _ ih =>
    exact Nat.le_trans (boundAll _ _ _ h) (Nat.add_le_add_left (ih terminal) _)

theorem best (c : Nat) (path : Path allowed 0 16 c) :
    Path (edge cached_visible.prices) 0 16 337498 ∧ 337498 ≤ c :=
  ⟨cached_visible.best.1, lowerAll rfl path⟩
#print axioms best
end mixed_visible
