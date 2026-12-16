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
end Association
