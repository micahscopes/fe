import Tests.Support

/- Interpret the contract selected by the matching Fe exporter. No constants
   copied from the two Fe implementations. This is a differential test. -/
open Fe.IR Fe.Sem Fe.Host Tests

def points : List Nat :=
  [0, 1, 2, 65534, 65535, 65536, 65537, 2013265920, 2013265921,
   2147483648, 305419896, 2863311530, 4294901760, 4294967294, 4294967295]

def main (paths : List String) : IO Unit := do
  let [lib, file] := paths | throw (IO.userError "expected a library and a contract")
  let prog ← loadProgram lib file
  if let .error why := prog.check then throw (IO.userError s!"invalid program: {why}")
  let arms := prog.contract.runtime.arms
  unless arms.size == 2 do throw (IO.userError "expected two implementations")
  let mut seen : List Nat := []
  let runner := runChecked prog Reference.host 10000
  for arm in arms do
    let some selector := arm.selector | throw (IO.userError "missing selector")
    if seen.contains selector then throw (IO.userError "duplicate selector")
    seen := selector :: seen
    for a in points do
      for b in points do
        let data := calldata selector [a, b]
        let outcome := exec (runtime prog Reference.host runner) { calldata := data } {}
        match outcome with
        | .exit (.stop actual _) =>
          unless actual.data == (word (a*b)).data do
            throw (IO.userError s!"{arm.name} mismatch at {a} * {b}, received {actual.toList}")
        | _ => throw (IO.userError s!"{arm.name} failed at {a} * {b}: {outcome.describe Empty.elim}")
    IO.println s!"{arm.name} checked {points.length * points.length} products"
