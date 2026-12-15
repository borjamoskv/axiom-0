-- Certification always requires source correspondence. A requested result
-- bound is an additional obligation on the very same residual expression.
namespace Certificate
open ExportCheck

structure Bound where
  input : Nat
  lo : Nat
  hi : Nat

def accepted (req : Request) (term : Term) (b : Bound) : Bool :=
  req.params[b.input]? == some .nat && req.result == .nat &&
  decide (b.lo ≤ b.hi ∧ b.hi ≤ Scalar.limit) &&
  Delta.approved b.input b.lo b.hi req.params.length term

def validate (req : Request) (src : String) (data : ByteArray) (term : Term)
    (bound : Option Bound) : Except String Unit :=
  match Source.validate req src data term, bound with
  | .error msg, _ => .error msg
  | .ok _, none => .ok ()
  | .ok _, some b =>
    if accepted req term b then .ok ()
    else .error "cannot prove the requested saturating result bound"

theorem bounded {req : Request} {src : String} {data : ByteArray} {term : Term} {b : Bound}
    (ok : validate req src data term (some b) = .ok ())
    (i : Nat) (required : i ∈ req.linear) :
    ∃ p, Source.parse req src = .ok p ∧ (document req term).toOption = some data ∧
      (∀ n, Usage.Count (plan req.params.length i term) n → n = 1) ∧
      ∀ args : List Nat, args.length = req.params.length →
      ∀ x, args[b.input]? = some x → x ≤ Scalar.limit →
        let result := Translation.eval (Translation.inputs p.names args) (fun _ _ => 0) p.body
        result = Scalar.value args term ∧
        min Scalar.limit (x + b.lo) ≤ result ∧ result ≤ min Scalar.limit (x + b.hi) := by
  cases h : Source.validate req src data term with
  | error msg => simp [validate, h] at ok
  | ok result =>
    cases result
    have proof : accepted req term b = true := by
      cases hb : accepted req term b
      · simp [validate, h, hb] at ok
      · rfl
    simp only [accepted, Bool.and_eq_true] at proof
    obtain ⟨p, parsed, size, rendered, same, _, linear⟩ := Source.source_checked h i required
    refine ⟨p, parsed, rendered, linear, ?_⟩
    intro args arity x input fits
    have eq := same args (arity.trans size.symm)
    have bound := Delta.guaranteed args x input fits (by rw [arity]; exact proof.2)
    exact ⟨eq.symm, eq ▸ bound⟩

end Certificate

run_cmd ProofReplay.check (ProofReplay.common ++ [``Delta.guaranteed, ``Certificate.bounded])

def main (args : List String) : IO UInt32 := do
  let [spec, idx, lo, hi] := args | return 2
  let source ← IO.FS.readFile "program.ax"
  let data ← IO.FS.readBinFile "program.c"
  let check : Except String Unit := do
    let req ← ExportCheck.request spec
    let some text := String.fromUTF8? data | throw "invalid C encoding"
    let term ← ExportCheck.decode text
    let bound ← if idx == "-" && lo == "-" && hi == "-" then pure none else do
      let some i := idx.toNat? | throw "invalid input index"
      let some l := lo.toNat? | throw "invalid lower bound"
      let some u := hi.toNat? | throw "invalid upper bound"
      pure (some (⟨i, l, u⟩ : Certificate.Bound))
    Certificate.validate req source data term bound
  match check with
  | .error msg =>
    IO.eprintln ("REJECT " ++ msg)
    return 1
  | .ok _ =>
    IO.println (if idx == "-" then "PASS translation usage bytes"
                else "PASS translation usage bytes delta")
    return 0
