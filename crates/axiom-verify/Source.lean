-- Independent front end for the source-bound scalar profile. All input is
-- data. Unknown syntax, types and out-of-scope references fail explicitly.
namespace Source
open ExportCheck Translation Usage

-- Use decidable equality directly so that the parser, including identifier
-- lookup, has the same axiom boundary as the translation proof.
local instance : BEq String := ⟨fun a b => decide (a = b)⟩

abbrev Parse := StateT (List String) (Except String)

def lex (source : String) : Except String (List String) := do
  let mut out := #[]
  let mut word := ""
  let mut comment := false
  -- The checked profile has ASCII tokens. Skip UTF-8 comment bytes until LF.
  for byte in source.toUTF8.data do
    if out.size > 65536 then throw "source token limit exceeded"
    if comment then
      if byte.toNat = 10 then comment := false
      continue
    if byte > 127 then throw "unsupported source character"
    let ch := Char.ofNat byte.toNat
    if word == "-" then
      word := ""
      if ch == '-' then comment := true
      else if ch == '>' then out := out.push "->"
      else throw "invalid arrow"
      continue
    if word == ":" then
      if ch == '^' then
        word := ":^"
        continue
      word := ""
      if ch == '=' then
        out := out.push ":="
        continue
      out := out.push ":"
    if ch.isAlphanum || ch == '_' then
      word := word.push ch
    else
      if !word.isEmpty then out := out.push word
      word := ""
      if ch == ':' || ch == '-' then
        word := String.singleton ch
      else if ['(', ')', ',', ';', '='].contains ch then
        out := out.push (String.singleton ch)
      else if !ch.isWhitespace then throw "unsupported source character"
  if !word.isEmpty then out := out.push word
  if out.size > 65536 then throw "source token limit exceeded"
  return out.toList

def pop : Parse String := do
  let t :: rest ← get | throw "unexpected end of source"
  set rest
  return t

def peek : Parse String := do
  return (← get).head?.getD ""

def expect (s : String) : Parse Unit := do
  unless (← pop) == s do throw ("expected " ++ s)

def reserved : List String :=
  ["module","import","struct","type","fn","let","loop","if","then","else","sigma",
   "Nat","Bool","True","False","Z","S","ind","Id","refl","J","continue","return",
   "session","select","proof","auto_smt","theorem","UnitType"]

def ident : Parse String := do
  let s ← pop
  let first := Char.ofNat (s.toUTF8[0]?.getD 0).toNat
  unless first.isAlpha && !reserved.contains s do
    throw "expected a non-reserved identifier"
  return s

def qty : Parse Q := do
  match ← peek with
  | ":^0" => let _ ← pop; return .zero
  | ":^1" => let _ ← pop; return .one
  | ":^w" | ":^omega" => let _ ← pop; return .many
  | _ => return .many

def scalar : Parse Ty := do
  match ← pop with
  | "Nat" => return .nat
  | "Bool" => return .bool
  | _ => throw "expected scalar type"

def lambda : Parse Binder := do
  expect "fn"
  let q ← qty
  let name ← ident
  expect "->"
  return ⟨name, q⟩

def domain : Parse Q := do
  expect "fn"
  let q ← qty
  expect "("
  let _ ← ident
  expect ":"
  return q

def arrow : Parse Unit := do
  expect ")"
  expect "->"

def unary : Parse (Q × Ty × Ty) := do
  let q ← domain
  let a ← scalar
  arrow
  return (q, a, ← scalar)

def ends (s : String) : Bool := ["",")",",",";","then","else",":"].contains s

-- A bare call takes one atom. A nested call in argument position needs
-- parentheses so that f g x cannot be silently reinterpreted as f (g x).
def expression : Nat → Bool → Parse Expr
  | 0, _ => throw "source nesting limit exceeded"
  | fuel + 1, atom => do
    match ← peek with
    | "Z" => expect "Z"; return .zero
    | "True" => expect "True"; return .bit true
    | "False" => expect "False"; return .bit false
    | "S" =>
      expect "S"
      expect "("
      let x ← expression fuel false
      expect ")"
      return .succ x
    | "if" =>
      expect "if"
      let c ← expression fuel false
      expect "then"
      let y ← expression fuel false
      expect "else"
      return .branch c y (← expression fuel false)
    | "ind" =>
      expect "ind"
      expect "("
      let m ← lambda
      unless m.qty == .many do throw "expected an unrestricted motive"
      let ty ← scalar
      expect ","
      let b ← expression fuel false
      expect ","
      let i ← lambda
      let a ← lambda
      if a.qty == .zero then throw "erased accumulator outside source profile"
      let s ← expression fuel false
      expect ","
      let t ← expression fuel false
      expect ")"
      return .fold i a ty b t s
    | "(" =>
      expect "("
      if (← get).take 2 == ["(", "fn"] then
        if atom then throw "parenthesize the entire application"
        expect "("
        let x ← lambda
        let body ← expression fuel false
        expect ")"
        expect ":"
        let q ← domain
        unless x.qty == q && q != .zero do throw "application binder mismatch"
        if (← peek) == "fn" then
          unless q == .many do throw "expected unrestricted function binder"
          let (param, dom, cod) ← unary
          arrow
          let result ← scalar
          expect ")"
          expect "("
          let a ← lambda
          unless a.qty == param && param != .zero do throw "function argument mismatch"
          let definition ← expression fuel false
          expect ")"
          return .define x.name a dom cod result definition body
        let dom ← scalar
        arrow
        let cod ← scalar
        expect ")"
        return .bind x dom cod (← expression fuel true) body
      let e ← expression fuel false
      expect ")"
      return e
    | _ =>
      let name ← ident
      if atom || ends (← peek) then return .read name
      return .call name (← expression fuel true)

inductive Kind where
  | scalar (ty : Ty)
  | fnType (arg result : Ty)
  | erased

abbrev Scope := String → Option Kind

-- Validate both branches and static function bodies even if unused. The
-- caller's expected ABI is checked separately from these internal types.
def infer (ctx : Scope) : Expr → Except String Ty
  | .zero => pure .nat
  | .bit _ => pure .bool
  | .read n => do
    let some (.scalar ty) := ctx n | throw "unknown or erased variable"
    return ty
  | .succ x => do
    unless (← infer ctx x) == .nat do throw "expected Nat under successor"
    return .nat
  | .branch c y n => do
    unless (← infer ctx c) == .bool do throw "expected Boolean condition"
    let ty ← infer ctx y
    unless (← infer ctx n) == ty do throw "inconsistent branches"
    return ty
  | .bind x dom cod a b => do
    unless (← infer ctx a) == dom do throw "argument type mismatch"
    unless (← infer (put ctx x.name (some (.scalar dom))) b) == cod do
      throw "application result mismatch"
    return cod
  | .define name x dom cod result a b => do
    unless (← infer (put ctx x.name (some (.scalar dom))) a) == cod do
      throw "function result mismatch"
    unless (← infer (put ctx name (some (.fnType dom cod))) b) == result do
      throw "higher-order result mismatch"
    return result
  | .call name a => do
    let some (.fnType dom cod) := ctx name | throw "unknown local function"
    unless (← infer ctx a) == dom do throw "local argument mismatch"
    return cod
  | .fold i a ty b t s => do
    unless (← infer ctx b) == ty do throw "base type mismatch"
    unless (← infer ctx t) == .nat do throw "expected Nat target"
    let index := if i.qty == .zero then Kind.erased else Kind.scalar .nat
    let inner := put (put ctx i.name (some index)) a.name (some (.scalar ty))
    unless (← infer inner s) == ty do throw "step type mismatch"
    return ty

structure Program where
  names : List String
  body : Expr

def definition (req : Request) : Parse Program := do
  expect "let"
  let _ ← ident
  expect ":"
  let mut params := #[]
  let mut linear := #[]
  let mut binders := #[]
  for _ in [:maxDepth] do
    unless (← peek) == "fn" do break
    let q ← domain
    let ty ← scalar
    arrow
    binders := binders.push (q, ty)
    if q == .one then linear := linear.push params.size
    if q != .zero then params := params.push ty
  unless params.toList == req.params && linear.toList == req.linear &&
      (← scalar) == req.result do throw "source signature mismatch"
  if (← peek) == ":=" then expect ":=" else expect "="
  let mut names := #[]
  let mut scope : Scope := fun _ => none
  for (q, ty) in binders do
    let x ← lambda
    if x.qty != q then throw "source quantity mismatch"
    if (scope x.name).isSome then throw "duplicate public binder"
    let kind := if q == .zero then Kind.erased else Kind.scalar ty
    scope := put scope x.name (some kind)
    if q != .zero then names := names.push x.name
  let body ← expression maxDepth false
  expect ";"
  unless (← get).isEmpty do throw "trailing source tokens"
  match infer scope body with
  | .error msg => throw msg
  | .ok ty => unless ty == req.result do throw "wrong source result type"
  return ⟨names.toList, body⟩

def parse (req : Request) (code : String) : Except String Program := do
  if code.utf8ByteSize > 1048576 then throw "source size limit exceeded"
  let (program, _) ← (definition req).run (← lex code)
  return program

-- This is the decision procedure called by the source-aware CLI. The
-- consumer supplies both the source text and the expected signature.
def validate (req : Request) (code : String) (data : ByteArray) (term : Term) :
    Except String Unit :=
  match parse req code with
  | .error msg => .error msg
  | .ok p =>
    if decide (p.names.length = req.params.length) &&
       accepts req data term && corresponds p.names p.body term then .ok ()
    else .error "source and residual program disagree"

theorem source_checked {req : Request} {code : String} {data : ByteArray} {term : Term}
    (ok : validate req code data term = .ok ()) (i : Nat) (required : i ∈ req.linear) :
    ∃ p, parse req code = .ok p ∧ p.names.length = req.params.length ∧
      (document req term).toOption = some data ∧
      (∀ args : List Nat, args.length = p.names.length →
        Scalar.value args term = eval (inputs p.names args) (fun _ _ => 0) p.body) ∧
      (∃ n, Count (plan req.params.length i term) n) ∧
      ∀ n, Count (plan req.params.length i term) n → n = 1 := by
  unfold validate at ok
  cases h : parse req code with
  | error msg => simp [h] at ok
  | ok p =>
    simp only [h] at ok
    split at ok
    · rename_i valid
      simp only [Bool.and_eq_true, decide_eq_true_eq] at valid
      exact ⟨p, rfl, valid.1.1, validated_translation valid.1.2 valid.2 i required⟩
    · contradiction

#print axioms source_checked
end Source
