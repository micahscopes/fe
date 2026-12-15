import Sonatina.Core.HeapMachine

/- A client of sonatina-verification b7d947d. Two outputs at distinct
   keys may be installed in either order when observing individual cells.
   This says nothing about a faulting call or identity of whole heaps. -/
namespace FeNTT
open Sonatina Prelude
open scoped Prelude

universe u v
variable {K : Type u} {V : Type v}

/-- Reduce at a single observer, without function extensionality. -/
def writePairAt {i j k : K} (ne : Refute (i ≡ j)) (a b : V) (c : Option V) :
    (di : Decidable (k = i)) → (dj : Decidable (k = j)) →
    Heap.setCell dj b (Heap.setCell di a c) ≡ Heap.setCell di a (Heap.setCell dj b c)
  | isTrue hi, isTrue hj => False.elim (Heap.refuteEq ne (hi.symm.trans hj))
  | isTrue _, isFalse _ => .refl
  | isFalse _, isTrue _ => .refl
  | isFalse _, isFalse _ => .refl

variable [DecidableEq K]

def writePair {i j : K} (ne : Refute (i ≡ j)) (a b : V) (s : Heap K V) (k : K) :
    ((s.set i a).set j b) k ≡ ((s.set j b).set i a) k :=
  writePairAt (k := k) ne a b (s k) _ _

/-- The precondition already supplies both ownership and distinctness. -/
def writePairOfStar {i j : K} {x y : V} {s : Heap K V}
    (h : PRSA.Star (Heap.PointsTo i x) (Heap.PointsTo j y) s) (a b : V) (k : K) :
    ((s.set i a).set j b) k ≡ ((s.set j b).set i a) k :=
  writePair (Heap.pointsToStarNe h) a b s k

/-- If the keys alias, different writes are distinguishable. -/
def collision (s : Heap Bool Bool) :
    Refute (((s.set true true).set true false) true ≡
            ((s.set true false).set true true) true) :=
  fun e => nomatch e

def checkPair (s : Heap Bool Bool) (k : Bool) :
    ((s.set true true).set false false) k ≡ ((s.set false false).set true true) k :=
  writePair (i := true) (j := false) (fun e => nomatch e) true false s k

#print axioms writePairOfStar
#print axioms collision
#print axioms checkPair

open Prelude.Container
universe w
variable {α : Type w}

/-- Observe termination, return value and one requested final cell. -/
def observe (key : K) : Unit ⊕ (α × Heap K V) → Unit ⊕ (α × Option V)
  | .inl e => .inl e
  | .inr (a, s) => .inr (a, s key)

def setRespect (s t : Heap K V) (h : Homotopy s t) (i : K) (a : V) :
    Homotopy (s.set i a) (t.set i a) :=
  fun k => Identity.cong (Heap.setCell (i := i) (j := k) inferInstance a) (h k)

def nextLoad (key : K) (s t : Heap K V) (f : V → Free (Heap.container K V) α)
    (ih : (v : V) → observe key (Heap.machine.run (f v) s) ≡
      observe key (Heap.machine.run (f v) t)) :
    (a b : Option V) → a ≡ b →
      observe key (Heap.afterLoad f a s) ≡ observe key (Heap.afterLoad f b t)
  | none, _, .refl => .refl
  | some v, _, .refl => ih v

def nextStore (key : K) (s t : Heap K V) (f : PUnit.{v+1} → Free (Heap.container K V) α)
    (ih : observe key (Heap.machine.run (f ⟨⟩) s) ≡
      observe key (Heap.machine.run (f ⟨⟩) t)) :
    (a b : Option V) → a ≡ b →
      observe key (Heap.afterStore f a s) ≡ observe key (Heap.afterStore f b t)
  | none, _, .refl => .refl
  | some _, _, .refl => ih

def runRespect (key : K) : (x : Free (Heap.container K V) α) →
    (s t : Heap K V) → Homotopy s t →
      observe key (Heap.machine.run x s) ≡ observe key (Heap.machine.run x t)
  | .pure a, _, _, h => Identity.cong (fun c => Sum.inr (a, c)) (h key)
  | .request (.load i) f, s, t, h =>
      nextLoad key s t f (fun v => runRespect key (f v) s t h) _ _ (h i)
  | .request (.store i a) f, s, t, h =>
      nextStore key _ _ f (runRespect key (f ⟨⟩) _ _ (setRespect s t h i a)) _ _ (h i)

#print axioms runRespect

/-- Each store requires ownership at the time it executes. -/
def guarded (first second : Option V) (res : Unit ⊕ (α × Option V)) :
    Unit ⊕ (α × Option V) :=
  match first with
  | none => .inl ()
  | some _ => match second with
    | none => .inl ()
    | some _ => res

def runTwo (key i j : K) (a b : V) (s : Heap K V) (x : Free (Heap.container K V) α) :
    (ci : Option V) →
      observe key (Heap.afterStore (fun _ => .request (.store j b) fun _ => x)
        ci (s.set i a)) ≡
      guarded ci ((s.set i a) j) (observe key (Heap.machine.run x ((s.set i a).set j b)))
  | none => .refl
  | some old =>
    let t := (s.set i a).set j b
    let go : (c : Option V) → observe key (Heap.afterStore (fun _ => x) c t) ≡
        guarded (some old) c (observe key (Heap.machine.run x t))
      | none => .refl
      | some _ => .refl
    go ((s.set i a) j)

def swapGuards {r t : Unit ⊕ (α × Option V)} (h : r ≡ t) :
    (a b : Option V) → guarded a b r ≡ guarded b a t
  | none, none => .refl
  | none, some _ => .refl
  | some _, none => .refl
  | some _, some _ => h

/-- Both orders have the same stopping behavior, return value and final
    cell at every key, for every following heap computation. -/
def storeStoreObserved {i j : K} (ne : Refute (i ≡ j)) (a b : V)
    (x : Free (Heap.container K V) α) (s : Heap K V) (key : K) :
    observe key (Heap.machine.run (.request (.store i a) fun _ =>
      .request (.store j b) fun _ => x) s) ≡
    observe key (Heap.machine.run (.request (.store j b) fun _ =>
      .request (.store i a) fun _ => x) s) :=
  let left := observe key (Heap.machine.run x ((s.set i a).set j b))
  let right := observe key (Heap.machine.run x ((s.set j b).set i a))
  let keepJ : (s.set i a) j ≡ s j := Heap.cellOther ne a (s j) _
  let keepI : (s.set j b) i ≡ s i :=
    Heap.cellOther (i := j) (j := i) (fun e => ne e.symm) b (s i) _
  (runTwo key i j a b s x (s i)).trans
    ((Identity.cong (fun c => guarded (s i) c left) keepJ).trans
      ((swapGuards (runRespect key x _ _ (writePair ne a b s)) (s i) (s j)).trans
        ((Identity.cong (fun c => guarded (s j) c right) keepI.symm).trans
          (runTwo key j i b a s x (s j)).symm)))

#print axioms guarded
#print axioms runTwo
#print axioms swapGuards
#print axioms Heap.cellOther
#print axioms storeStoreObserved
end FeNTT
