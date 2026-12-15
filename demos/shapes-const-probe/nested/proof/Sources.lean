import Fe.IR.Json
import Fe.Host.Keccak

open Fe.IR

def verifySource (file key source : String) : IO Unit := do
  let text ← IO.FS.readFile file
  let .ok json := Lean.Json.parse text | throw (IO.userError "bad json")
  let .ok prov := Provenance.ofJson (json.getObjValD "provenance")
    | throw (IO.userError "missing provenance")
  unless prov.compilerCommit == some "5064417bb9" do throw (IO.userError "unexpected compiler")
  let some entry := prov.sources.find? (fun e => e.path == key)
    | throw (IO.userError s!"missing source {key}")
  let digest := Fe.Host.Keccak.keccak256 (← IO.FS.readBinFile source)
  unless entry.keccak256.data == digest.data do throw (IO.userError s!"stale source {key}")
  IO.println s!"matched {key}"

def main (paths : List String) : IO Unit := do
  let [lib, file, impl, client] := paths | throw (IO.userError "expected two exports and two sources")
  verifySource lib "wide32/src/lib.fe" impl
  verifySource file "src/lib.fe" client
