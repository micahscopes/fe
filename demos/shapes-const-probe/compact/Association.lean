import Std

/- Independent lower bounds for SEARCH65536 and BLOCK_FIT. Leaves are radix-two factors.
   This checks mathematical costs, without assuming the Fe search is correct. -/
namespace Association

def charge (i k j : Nat) :=
  (2^k - 2^i) * (2^(16-k) - 2^(16-j)) * [0,1,5,2][k%4]!

inductive Cost (price : Nat → Nat → Nat → Nat) : Nat → Nat → Nat → Prop
  | leaf (i : Nat) : Cost price i (i+1) 0
  | join {i k j a b : Nat} : i < k → k < j → Cost price i k a → Cost price k j b →
      Cost price i j (a+b+price i k j)

-- A potential for each interval, in units of 4096. Only the starting
-- residue and the length matter because the price profile repeats.
def potential (i j : Nat) : Nat :=
  4096 * [[0,4,26,39,39,43,65,78,78,82,104,117,117,121,143,156],
          [0,20,32,32,36,58,71,71,75,97,110,110,114,136,149],
          [0,8,8,12,34,47,47,51,73,86,86,90,112,125],
          [0,0,4,26,39,39,43,65,78,78,82,104,117]][i%4]![j-i-1]!

private theorem base : ∀ i : Fin 16, potential i (i.val+1) = 0 := by native_decide

private theorem step : ∀ i k j : Fin 17, i < k → k < j →
    potential i j ≤ potential i k + potential k j + charge i k j := by native_decide

theorem bound {price : Nat → Nat → Nat → Nat} {potential : Nat → Nat → Nat}
    (base : ∀ i : Fin 16, potential i (i.val+1) = 0)
    (step : ∀ i k j : Fin 17, i < k → k < j →
      potential i j ≤ potential i k + potential k j + price i k j)
    {i j n : Nat} (t : Cost price i j n) (h : j ≤ 16) : potential i j ≤ n := by
  induction t with
  | leaf i => exact Nat.le_of_eq (base ⟨i, by omega⟩)
  | @join i k j a b l r _ _ left right =>
    have s : potential i j ≤ potential i k + potential k j + price i k j :=
      step ⟨i, by omega⟩ ⟨k, by omega⟩ ⟨j, by omega⟩ l r
    exact Nat.le_trans s (Nat.add_le_add (Nat.add_le_add (left (by omega)) (right h)) (Nat.le_refl _))

theorem optimal {n : Nat} (t : Cost charge 0 16 n) : 638976 ≤ n := by
  have h : potential 0 16 = 638976 := by decide
  exact h ▸ bound base step t (by decide)

-- Pair composed with ((Pair composed with Pair) composed with Pair).
private def zig (i : Nat) :=
  0 + ((0 + 0 + charge (i+1) (i+2) (i+3)) + 0 + charge (i+1) (i+3) (i+4))
    + charge i (i+1) (i+4)

private theorem block (i : Nat) : Cost charge i (i+4) (zig i) :=
  .join (k := i+1) (by omega) (by omega) (.leaf i)
    (.join (k := i+3) (by omega) (by omega)
      (.join (k := i+2) (by omega) (by omega) (.leaf (i+1)) (.leaf (i+2)))
      (.leaf (i+3)))

theorem attained : Cost charge 0 16 638976 := by
  have a := Cost.join (by decide : 8 < 12) (by decide : 12 < 16) (block 8) (block 12)
  have b := Cost.join (by decide : 4 < 8) (by decide : 8 < 16) (block 4) a
  exact Cost.join (by decide : 0 < 4) (by decide : 4 < 16) (block 0) b

-- Training measurements are inputs. Optimality concerns the relative
-- cost function alone, including the loss of the opening specialization.
namespace Blocks

def price (i k j : Nat) :=
  (2^k - 2^i) * (2^(16-k) - 2^(16-j)) * [0,250,314,389,99,81,75,44][k/2]! +
    (if k = 1 ∧ j ≠ 2 then 24866688 else 0)

private def lower (i j : Nat) : Nat :=
  [[0, 0, 6144000, 13312000, 22040576, 31549440, 42677248, 54614528, 57845888, 61083584, 63735200, 66388112, 68845112, 71302412, 72744116, 74185864],
    [0, 4096000, 10240000, 18456576, 27709440, 38709248, 50582528, 53801216, 57032576, 59681600, 62333216, 64789616, 67246616, 68688232, 70129936],
    [0, 4096000, 11288576, 20029440, 30773248, 42518528, 45711872, 48930560, 51574400, 54223424, 56678624, 59135024, 60576464, 62018080],
    [0, 5144576, 12861440, 23093248, 34582528, 37725184, 40918528, 43552000, 46195840, 48648640, 51103840, 52544928, 53986368],
    [0, 5144576, 14090240, 24936448, 27977728, 31120384, 33733120, 36366592, 38814592, 41267392, 42707776, 44148864],
    [0, 6373376, 15933440, 18771968, 21813248, 24384512, 26997248, 29435648, 31883648, 33322624, 34763008],
    [0, 6373376, 8806400, 11644928, 14133248, 16704512, 19123712, 21562112, 22998272, 24437248],
    [0, 1622016, 4055040, 6377472, 8865792, 11246592, 13665792, 15096320, 16532480],
    [0, 1622016, 3612672, 5935104, 8239104, 10619904, 12039168, 13469696],
    [0, 1327104, 3317760, 5468160, 7772160, 9168896, 10588160],
    [0, 1327104, 3170304, 5320704, 6672384, 8069120],
    [0, 1228800, 3072000, 4333568, 5685248],
    [0, 1228800, 2310144, 3571712],
    [0, 720896, 1802240],
    [0, 720896],
    [0]][i]![j-i-1]!

theorem optimal {n : Nat} (t : Cost price 0 16 n) : 74185864 ≤ n := by
  have leaf : ∀ i : Fin 16, lower i (i.val+1) = 0 := by native_decide
  have join : ∀ i k j : Fin 17, i < k → k < j →
      lower i j ≤ lower i k + lower k j + price i k j := by native_decide
  exact bound leaf join t (by decide)

private theorem pair (i : Nat) : Cost price i (i+2) (0+0+price i (i+1) (i+2)) :=
  .join (by omega) (by omega) (.leaf i) (.leaf (i+1))

-- The same parenthesization as BlockTree in the Fe static assertion.
theorem attained : Cost price 0 16 74185864 := by
  have r5 := Cost.join (by decide : 5 < 6) (by decide : 6 < 8) (.leaf 5) (pair 6)
  have r4 := Cost.join (by decide : 4 < 5) (by decide : 5 < 8) (.leaf 4) r5
  have r3 := Cost.join (by decide : 3 < 4) (by decide : 4 < 8) (.leaf 3) r4
  have r2 := Cost.join (by decide : 2 < 3) (by decide : 3 < 8) (.leaf 2) r3
  have a := Cost.join (by decide : 0 < 2) (by decide : 2 < 8) (pair 0) r2
  have b := Cost.join (by decide : 0 < 8) (by decide : 8 < 10) a (pair 8)
  have c := Cost.join (by decide : 0 < 10) (by decide : 10 < 12) b (pair 10)
  have d := Cost.join (by decide : 0 < 12) (by decide : 12 < 14) c (pair 12)
  exact Cost.join (by decide : 0 < 14) (by decide : 14 < 16) d (pair 14)

end Blocks

-- For adjacent subtrees A,B,C, reassociation transfers just the
-- A × C rectangle between the two prices. x and y are the low-digit
-- weights of A and B, u and v the high-digit weights of B and C.
-- Thus a minimum-priced gap can rotate to the root without increasing
-- work. Repeating within each child gives the Cartesian decomposition.
theorem rotate (x y u v a b : Nat) (cheaper : a ≤ b) :
    x*(u+v)*a + y*v*b ≤ x*u*a + (x+y)*v*b := by
  rw [Nat.mul_add x, Nat.add_mul x y, Nat.add_mul, Nat.add_mul]
  rw [Nat.add_assoc]
  exact Nat.add_le_add_left (Nat.add_le_add_right (Nat.mul_le_mul_left _ cheaper) _) _

-- The concrete weights telescope. This covers arbitrary depths and
-- nonnegative prices, without the separate opening bonus.
def weighted (D i k j r : Nat) := (2^k-2^i)*(2^(D-k)-2^(D-j))*r

theorem rotatePhase (D i k l j a b : Nat)
    (hi : i < k) (hk : k < l) (hj : l < j) (cheap : a ≤ b) :
    weighted D i k j a + weighted D k l j b ≤
      weighted D i k l a + weighted D i l j b := by
  have h1 : 2^i ≤ 2^k := Nat.pow_le_pow_right (by decide) (Nat.le_of_lt hi)
  have h2 : 2^k ≤ 2^l := Nat.pow_le_pow_right (by decide) (Nat.le_of_lt hk)
  have h3 : 2^(D-j) ≤ 2^(D-l) := Nat.pow_le_pow_right (by decide) (by omega)
  have h4 : 2^(D-l) ≤ 2^(D-k) := Nat.pow_le_pow_right (by decide) (by omega)
  have left : 2^l-2^i = (2^k-2^i)+(2^l-2^k) := by omega
  have right : 2^(D-k)-2^(D-j) = (2^(D-k)-2^(D-l))+(2^(D-l)-2^(D-j)) := by omega
  unfold weighted
  rw [left, right]
  exact rotate _ _ _ _ _ _ cheap

-- Joint choice. The measurements are parameters of the model. A
-- certificate consists of one interval potential per legal cover.
namespace Joint

def fee (start width : Nat) : Nat × Nat :=
  match start, width with
  | 0,1 => (21305062,0) | 0,2 => (24636250,0) | 0,7 => (85245709,122)
  | 1,1 => (17263017,193) | 1,7 => (58437256,241) | 2,7 => (105234406,34)
  | 7,1 => (20160438,0) | 7,2 => (43243438,76) | 7,7 => (72947975,150)
  | 8,1 => (18711699,27) | 8,7 => (87994624,97) | 9,7 => (101543174,27)
  | 14,1 => (19942125,0) | 14,2 => (42416966,81) | 15,1 => (19167854,6)
  | _,_ => (0,0)

def costs (pos : Nat) : List Nat → Nat × List Nat
  | [] => (0, [])
  | w::ws =>
    let (b,r) := fee pos w
    let (rest,rs) := costs (pos+w) ws
    (b + rest + (if ws.isEmpty then 0 else 22542250), List.replicate w r ++ rs)

def price (ws : List Nat) (i k j : Nat) : Nat :=
  (2^k - 2^i) * (2^(16-k) - 2^(16-j)) * (costs 0 ws).2[k]! +
    (if ws.head? = some 2 ∧ k = 1 ∧ j ≠ 2 then 23849750 else 0)

def paths : Nat → List (List Nat)
  | 0 => [[]]
  | n+1 => [1,2,7].flatMap fun w => (paths n).map (w :: ·)

def legal (visible : Bool) :=
  (paths 4 ++ paths 3).filter fun ws =>
    ws.sum == 16 && (!visible || ws.head? == some 1)

def read (t : Array Nat) (i j : Nat) := t[17*i+j]!

-- Construction is outside the trusted argument. Check each inequality
-- again, independently of how the potential was obtained.
def potentials (charge : Nat → Nat → Nat → Nat) : Array Nat := Id.run do
  let mut t := Array.replicate 289 0
  for span in [2:17] do
    for i in [0:17-span] do
      let j := i+span
      let mut best := 2^64
      for k in [i+1:j] do
        best := min best (read t i k + read t k j + charge i k j)
      t := t.set! (17*i+j) best
  return t

def table (ws : List Nat) := potentials (price ws)

def target (v : Bool) := if v then 322139168 else 289934133

def valid (v : Bool) (ws : List Nat) (t : Array Nat) : Bool :=
  decide ((∀ i : Fin 16, read t i (i.val+1) = 0) ∧
    (∀ i k j : Fin 17, i < k → k < j →
      read t i j ≤ read t i k + read t k j + price ws i k j) ∧
    target v ≤ (costs 0 ws).1 + read t 0 16)

private theorem checked : ∀ v : Bool, (legal v).all (fun ws => valid v ws (table ws)) = true := by
  native_decide

theorem optimal {v : Bool} {ws : List Nat} {n : Nat} (legalPath : ws ∈ legal v)
    (t : Cost (price ws) 0 16 n) : target v ≤ (costs 0 ws).1 + n := by
  have cert : valid v ws (table ws) = true := List.all_eq_true.mp (checked v) ws legalPath
  unfold valid at cert
  obtain ⟨leaf,join,lower⟩ := of_decide_eq_true cert
  exact Nat.le_trans lower (Nat.add_le_add (Nat.le_refl _) (bound leaf join t (by decide)))

-- Right-associated runs used in PrivateShape and PublishedShape.
def runPrice (ws : List Nat) (i : Nat) : Nat → Nat
  | 0 => 0
  | n+1 => 0 + runPrice ws (i+1) n + price ws i (i+1) (i+n+2)

theorem chain (ws : List Nat) (i n : Nat) :
    Cost (price ws) i (i+n+1) (runPrice ws i n) := by
  induction n generalizing i with
  | zero => exact .leaf i
  | succ n ih =>
    have r := ih (i+1)
    rw [show i+1+n+1 = i+n+2 by omega] at r
    exact Cost.join (by omega : i < i+1) (by omega : i+1 < i+n+2) (.leaf i) r

theorem hidden :
    [2,7,7] ∈ legal false ∧ ∃ n, Cost (price [2,7,7]) 0 16 n ∧
    (costs 0 [2,7,7]).1 + n = target false := by
  let ws := [2,7,7]
  have h := Cost.join (by decide : 0 < 2) (by decide : 2 < 9) (chain ws 0 1) (chain ws 2 6)
  have r := Cost.join (by decide : 0 < 9) (by decide : 9 < 16) h (chain ws 9 6)
  exact ⟨by native_decide, _, r, by decide⟩

theorem published :
    [1,7,1,7] ∈ legal true ∧ ∃ n, Cost (price [1,7,1,7]) 0 16 n ∧
    (costs 0 [1,7,1,7]).1 + n = target true := by
  let ws := [1,7,1,7]
  have r := Cost.join (by decide : 0 < 8) (by decide : 8 < 16) (chain ws 0 7) (chain ws 8 7)
  exact ⟨by native_decide, _, r, by decide⟩

namespace Active

def fee (pos width : Nat) : Nat × Nat :=
  if width != 7 then Joint.fee pos width else
  match pos with
  | 0 => (87815869,2698) | 1 => (88837679,2388) | 2 => (90105991,2588)
  | 7 => (86242068,2377) | 8 => (84584532,2975) | 9 => (87938912,2497)
  | _ => (0,0)

def base (pos : Nat) : List Nat → Nat
  | [] => 0
  | w::ws => (fee pos w).1 + base (pos+w) ws + (if ws.isEmpty then 0 else 22542250)

def atCut (pos k : Nat) : List Nat → Nat × Nat
  | [] => (0,0)
  | w::ws => if k < pos+w then (pos,w) else atCut (pos+w) k ws

def price (ws : List Nat) (i k j : Nat) : Nat :=
  let (pos,w) := atCut 0 k ws
  if w != 7 then Joint.price ws i k j else
  let step := k-pos
  let x := 3 + 512*(7/2^step)
  let moving := (x/2^pos * 2^step + 7%2^step)*2^pos + x%2^pos
  let a := 2^k - 2^i
  let b := 2^(16-k) - 2^(16-j)
  let left := if a &&& moving = 0 then a else 2^k
  let right := if b &&& (moving / 2^k) = 0 then b else 2^(16-k)
  left * right / 32 * (fee pos w).2

-- Recover the decisions independently of the Fe tree traversal. Rank
-- all splits by the full cost with optimal children, then the gap index.
-- In-order traversal emits exactly one row per interior gap. Row fields
-- are first, gap, end, runner-up gap (zero if none), rounded ns, tie bit.
def explain (ws : List Nat) (t : Array Nat) : Nat → Nat → Nat → List (List Nat)
  | 0, _, _ => []
  | fuel+1, i, j =>
    let splits := (List.range (j-i-1)).map fun offset =>
      let k := i+1+offset
      (read t i k + read t k j + price ws i k j, k)
    let ranked := splits.mergeSort fun a b =>
      a.1 < b.1 || (a.1 == b.1 && a.2 <= b.2)
    match ranked with
    | [] => []
    | (best,k)::rest =>
      let row := match rest with
        | [] => [i,k,j,0,0,0]
        | (second,next)::_ =>
          [i,k,j,next,(second-best+500)/1000,if best == second then 1 else 0]
      explain ws t fuel i k ++ [row] ++ explain ws t fuel k j

def decisions (ws : List Nat) := explain ws (potentials (price ws)) 16 0 16

def target (v : Bool) := if v then 319479238 else 284214933

def valid (v : Bool) (ws : List Nat) (t : Array Nat) : Bool :=
  decide ((∀ i : Fin 16, read t i (i.val+1) = 0) ∧
    (∀ i k j : Fin 17, i < k → k < j →
      read t i j ≤ read t i k + read t k j + price ws i k j) ∧
    target v ≤ base 0 ws + read t 0 16)

private theorem checked : ∀ v : Bool,
    (legal v).all (fun ws => valid v ws (potentials (price ws))) = true := by native_decide

theorem optimal {v : Bool} {ws : List Nat} {n : Nat} (legalPath : ws ∈ legal v)
    (t : Cost (price ws) 0 16 n) : target v ≤ base 0 ws + n := by
  have cert : valid v ws (potentials (price ws)) = true := List.all_eq_true.mp (checked v) ws legalPath
  unfold valid at cert
  obtain ⟨leaf,join,lower⟩ := of_decide_eq_true cert
  exact Nat.le_trans lower (Nat.add_le_add (Nat.le_refl _) (bound leaf join t (by decide)))

-- Construct the exact two Fe type witnesses, independently of the search.
def Witness (ws : List Nat) (i j : Nat) := {n : Nat // Cost (price ws) i j n}
def one (ws : List Nat) (i : Nat) : Witness ws i (i+1) := ⟨0, .leaf i⟩
def pair {ws : List Nat} {i k j : Nat} (a : Witness ws i k) (b : Witness ws k j)
    (l : i < k := by decide) (r : k < j := by decide) : Witness ws i j :=
  ⟨_, .join l r a.property b.property⟩

def winner (v : Bool) : Witness (if v then [1,7,1,7] else [2,7,7]) 0 16 :=
  let x := one (if v then [1,7,1,7] else [2,7,7])
  let a := pair (pair (pair (x 0) (x 1)) (x 2)) (x 3)
  let b := if v then
      pair (pair a (pair (x 4) (pair (x 5) (pair (x 6) (x 7))))) (pair (x 8) (x 9))
    else
      pair (pair (pair a (x 4)) (pair (x 5) (pair (x 6) (pair (x 7) (x 8))))) (x 9)
  pair (pair (pair b (x 10)) (x 11)) (pair (x 12) (pair (x 13) (pair (x 14) (x 15))))

theorem attained : ∀ v : Bool, let ws := if v then [1,7,1,7] else [2,7,7]
    ws ∈ legal v ∧ base 0 ws + (winner v).val = target v := by native_decide

end Active
end Joint
end Association
