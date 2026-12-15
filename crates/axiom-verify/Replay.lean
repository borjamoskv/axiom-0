-- Recheck the proof closure in a fresh kernel. The executable checker and
-- the elaborator keep their ordinary Lean environment throughout.
namespace ProofReplay

universe u v
variable {α : Sort u} {r : α → α → Prop} {C : α → Sort v}

-- Lean 4.37 implements WellFounded.fixF via choice. Acc.rec still provides
-- the structural eliminator needed for a constructive implementation.
noncomputable def fixF
    (F : (x : α) → ((y : α) → r y x → C y) → C x) (x : α) (a : Acc r x) : C x :=
  Acc.rec (motive := fun y _ => C y) (fun y _ ih => F y ih) a

-- Check agreement in the host environment. The replay itself uses neither
-- this comparison theorem nor the original implementation of fixF.
theorem agrees (F : (x : α) → ((y : α) → r y x → C y) → C x) (x : α) (a : Acc r x) :
    fixF F x a = WellFounded.fixF F x a := by
  induction a with
  | intro x h ih =>
    rw [WellFounded.fixF_eq]
    change F x (fun y p => fixF F y (h y p)) = _
    exact congrArg (F x) (funext fun y => funext fun p => ih y p)

open Lean

private abbrev Decls := Std.HashMap Name ConstantInfo

-- Keep every type and theorem body intact. Reject forbidden axioms even
-- before kernel replay, including those reached through opaque constants.
private partial def visit (env : Environment) (n : Name) : StateT Decls IO Unit := do
  if (← get).contains n then return
  let some info := env.find? n | throw <| IO.userError s!"missing declaration {n}"
  if info.isUnsafe || info.isPartial then throw <| IO.userError s!"unsafe proof dependency {n}"
  let mut ci := info
  if n == ``WellFounded.fixF then
    let .defnInfo orig := info | throw <| IO.userError "expected WellFounded.fixF definition"
    let body := mkConst ``ProofReplay.fixF (orig.levelParams.map Level.param)
    ci := .defnInfo { orig with value := body }
  if let .axiomInfo _ := ci then
    unless n == ``propext || n == ``Quot.sound do
      throw <| IO.userError s!"forbidden proof axiom {n}"
  modify (·.insert n ci)
  for dep in ci.getUsedConstantsAsSet do visit env dep
  if let .inductInfo val := ci then
    for other in val.all do visit env other

def check (roots : List Name) : Elab.Command.CommandElabM Unit := do
  let env ← getEnv
  let (_, decls) ← (do
    -- Kernel string literal reduction uses these implicit dependencies.
    visit env ``String.ofList
    visit env ``Char.ofNat
    for n in roots do visit env n).run {}
  let blank ← mkEmptyEnvironment 0
  let checked ← blank.toKernelEnv.replay decls
  for n in roots do
    let some (.thmInfo _) := checked.find? n | throwError "missing replayed theorem {n}"
    withEnv (.ofKernelEnv checked) do
      Elab.Command.elabCommand (← `(#print axioms $(mkIdent n)))

def common : List Name :=
  [``Usage.linear_exact, ``Usage.erased_absent, ``ExportCheck.accepted_linear,
   ``Translation.preserves, ``Translation.validated_translation, ``Source.source_checked]

end ProofReplay
