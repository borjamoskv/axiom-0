-- The name and linear signature come from the consumer. With a trusted
-- source file, check the exact same term for usage, bytes and translation.
open ExportCheck

run_cmd ProofReplay.check ProofReplay.common

def checkExport (spec : String) (data : ByteArray) (original : Option String) :
    Except String Unit := do
  let req ← request spec
  let some source := String.fromUTF8? data | throw "expected a UTF-8 C file"
  let term ← decode source
  if let some text := original then
    return ← Source.validate req text data term
  unless accepts req data term do
    let expected ← document req term
    if expected != data then throw "C file does not match reconstructed bytes"
    throw "linear input is not used exactly once on every path"

-- Each batch item has its own mode. Only the Python wrapper uses the empty
-- string sentinel for a deliberately source-free request.
def main (args : List String) : IO UInt32 := do
  if args.isEmpty || args.length % 3 != 0 then
    IO.eprintln "expected triples of SOURCE, FILE and 'NAME 1Nat Bool -> Nat'"
    return 2
  let mut failed := false
  let mut tail := args
  for i in [:args.length / 3] do
    let original :: path :: spec :: rest := tail | return 2
    tail := rest
    let data ← IO.FS.readBinFile path
    let src ← if original.isEmpty then pure none else some <$> IO.FS.readFile original
    match checkExport spec data src with
    | .ok _ => IO.println s!"PASS {i+1}"
    | .error msg =>
      failed := true
      IO.println s!"REJECT {i+1} {msg}"
  return if failed then 1 else 0
