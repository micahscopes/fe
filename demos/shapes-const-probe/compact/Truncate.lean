import Std

/- Model the primitive IntWord conversions in core/num.fe. A narrow
   unsigned source already occupies the low bits of a zero-padded u32.
   Either way the high 224 bits disappear before the GPU uses the value. -/
namespace Truncate

def word (x : BitVec 32) (signed : Bool) : BitVec 256 :=
  if signed then x.signExtend 256 else x.zeroExtend 256

def asSigned32 (w : BitVec 256) : BitVec 256 :=
  let mask : BitVec 256 := 0xffffffff
  let bits := w &&& mask
  if (bits &&& 0x80000000) != 0 then bits ||| (~~~mask) else bits

theorem low (x : BitVec 32) (signed : Bool) :
    (word x signed).setWidth 32 = x := by
  ext i hi
  cases signed <;> simp [word, BitVec.getElem_signExtend, hi, show i < 256 by omega]

theorem signedTarget (x : BitVec 32) (signed : Bool) :
    (asSigned32 (word x signed)).truncate 32 = x := by
  unfold asSigned32
  dsimp only
  split <;> simp [BitVec.truncate, low] <;> exact BitVec.and_allOnes

theorem unsignedTarget (x mask : BitVec 32) (signed : Bool) :
    (word x signed &&& mask.zeroExtend 256).truncate 32 = x &&& mask := by
  simp [BitVec.truncate, low]

#print axioms signedTarget
#print axioms unsignedTarget
end Truncate
