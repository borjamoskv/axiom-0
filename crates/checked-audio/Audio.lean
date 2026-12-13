-- Functional specifications for the two audio examples.
namespace Audio
open ExportCheck Scalar

def advance : Term :=
  .branch (.var 1)
    (.apply (.apply (.var 0) (.succ (.var 2))) (.succ (.var 2)))
    (.succ (.var 0))

def repeatStep : Term :=
  .fold (.var 0) (.var 1)
    (.apply (.var 4) (.branch (.var 2) (.succ (.succ (.var 5))) (.succ (.var 5))))

def flag (b : Bool) : Nat := if b then 1 else 0

theorem advance_correct (x : Nat) (gap : Bool) :
    value [x, flag gap] advance = Timeline.advance limit x gap := by
  cases gap <;> simp [value, advance, flag, Timeline.advance] <;> omega

theorem repeat_correct (x count : Nat) (gap : Bool) (bound : x ≤ limit) :
    value [x, count, flag gap] repeatStep =
    min limit (x + count * (if gap then 2 else 1)) := by
  cases gap <;> simp [value, repeatStep, flag] <;>
    induction count with
    | zero => simp [iterate, Nat.min_eq_right bound]
    | succ i ih => rw [iterate, ih]; omega

#print axioms advance_correct
#print axioms repeat_correct

-- Check the actual Rust exports against the two terms used in the proofs.
-- The only external data read here are the bytes being compared.
def matchFile (path : String) (req : Request) (term : Term) : IO Unit := do
  let data ← IO.FS.readBinFile path
  unless accepts req data term do throw (IO.userError ("proof term mismatch for " ++ path))
  IO.println ("PASS proof term matches " ++ path)

#eval matchFile "advance.c" ⟨"advance_block", [.nat, .bool], [0], .nat⟩ advance
#eval matchFile "fold.c" ⟨"repeat_step", [.nat, .nat, .bool], [0], .nat⟩ repeatStep
end Audio
