-- Compiled with the trusted verifier sources. The C file and the request
-- enter as data and cannot introduce Lean declarations.
namespace ExportCheck
open Usage

inductive Ty where
  | nat | bool | unit | erased
  deriving DecidableEq, BEq

inductive Term where
  | number (n : Nat)
  | bit (b : Bool)
  | unit | erased
  | var (level : Nat)
  | succ (x : Term)
  | branch (test yes no : Term)
  | apply (arg body : Term)
  | fold (base target step : Term)

-- Logical usage of outer level i at depth d. A scalar argument is substituted
-- according to the number of references to its local binder. A fold binds the
-- iteration index at d and its accumulator at d + 1.
def plan (d i : Nat) : Term → Plan
  | .var l => if l = i then .read else .skip
  | .succ x => plan d i x
  | .branch c y n => .both (plan d i c) (.choose (plan d i y) (plan d i n))
  | .apply a b => .both (plan (d+1) i b) (.scale (plan d i a) (plan (d+1) d b))
  | .fold b t s => .both (plan d i t)
      (.loop (plan d i b) (plan (d+2) i s) (plan (d+2) (d+1) s))
  | _ => .skip

-- Precompute binder weights once instead of expanding a substitution tree.
def weight (d : Nat) : Term → (Nat → Q)
  | .var l => fun i => if l = i then .one else .zero
  | .succ x => weight d x
  | .branch c y n =>
    let test := weight d c
    let yes := weight d y
    let no := weight d n
    fun i => (test i).plus ((yes i).branch (no i))
  | .apply a b =>
    let arg := weight d a
    let body := weight (d+1) b
    let scale := body d
    fun i => (body i).plus ((arg i).times scale)
  | .fold b t s =>
    let base := weight d b
    let target := weight d t
    let step := weight (d+2) s
    let acc := step (d+1)
    fun i => (target i).plus (loopQ (base i) (step i) acc)
  | _ => fun _ => .zero

theorem weight_eq (e : Term) (d i : Nat) :
    weight d e i = analyze (plan d i e) := by
  induction e generalizing d i with
  | var l => by_cases h : l = i <;> simp [h, plan, weight, analyze]
  | _ => simp_all [plan, weight, analyze]

-- Count is inhabited even when a plan only describes an untaken branch.
theorem possible (p : Plan) : ∃ n, Count p n := by
  induction p with
  | skip => exact ⟨_, .skip⟩
  | read => exact ⟨_, .read⟩
  | both _ _ a b => obtain ⟨_, x⟩ := a; obtain ⟨_, y⟩ := b; exact ⟨_, .both x y⟩
  | choose _ _ a _ => obtain ⟨_, x⟩ := a; exact ⟨_, .left x⟩
  | scale _ _ a b => obtain ⟨_, x⟩ := a; obtain ⟨_, y⟩ := b; exact ⟨_, .scale x y⟩
  | loop _ _ _ a _ _ => obtain ⟨_, x⟩ := a; exact ⟨_, .start x⟩

structure Request where
  name : String
  params : List Ty
  linear : List Nat
  result : Ty

def request (spec : String) : Except String Request := do
  let name :: tail := spec.splitOn " " | throw "missing signature"
  unless name.toList.head?.any Char.isAlpha &&
      name.toList.all (fun c => c.isAlphanum || c == '_') do throw "invalid function name"
  let last :: "->" :: args := tail.reverse | throw "expected NAME 1Nat Bool -> Nat"
  let ty := fun (s : String) => match s with
    | "Nat" => Except.ok Ty.nat
    | "Bool" => Except.ok Ty.bool
    | _ => Except.error "expected Nat or Bool"
  let mut params := #[]
  let mut linear := #[]
  for arg in args.reverse do
    if arg.startsWith "1" then
      linear := linear.push params.size
      params := params.push (← ty (arg.drop 1).toString)
    else
      params := params.push (← ty arg)
  if linear.isEmpty then throw "specify at least one linear input"
  return ⟨name, params.toList, linear.toList, ← ty last⟩

def leaf (s : String) : Except String Term := do
  match s with
  | "U" => return .unit
  | "E" => return .erased
  | "T" => return .bit true
  | "F" => return .bit false
  | _ =>
    if s.length > 21 then throw "operand too long"
    let some n := (s.drop 1).toString.toNat? | throw "unknown operand"
    if s.startsWith "v" then return .var n
    if s.startsWith "n" && n < 2^64 then return .number n
    throw "invalid operand"

-- Bound tree height independently of the total witness work budget.
def maxDepth : Nat := 512

def decode (source : String) : Except String Term := do
  let header := "// AXIOM-0 usage-v1\n"
  unless source.startsWith header do throw "missing usage-v1 witness"
  let mut stack : List (Term × Nat) := []
  let mut count := 0
  -- Never split the C payload into a second collection of strings.
  let mut pending := 0
  for line in (source.drop header.length).split '\n' do
    unless line.startsWith "//| " do break
    count := count + 1
    if count > 65536 then throw "witness too large"
    let op := (line.drop 4).toString
    -- A ternary postfix tree of height h has at most 2h-1 pending
    -- operands. Reject malformed streams before building an unbounded list.
    pending := match op with
      | "S" => pending
      | "A" => pending - 1
      | "I" | "R" => pending - 2
      | _ => pending + 1
    if pending > 2 * maxDepth - 1 then throw "witness stack too large"
    stack ← match op, stack with
      | "S", (x,h)::xs => pure ((.succ x,h+1)::xs)
      | "I", (n,f)::(y,g)::(c,h)::xs => pure ((.branch c y n, max f (max g h)+1)::xs)
      | "A", (b,g)::(a,h)::xs => pure ((.apply a b, max g h+1)::xs)
      | "R", (s,f)::(t,g)::(b,h)::xs => pure ((.fold b t s, max f (max g h)+1)::xs)
      | _, xs => do pure (((← leaf op),1)::xs)
    if stack.head?.any (fun entry => entry.2 > maxDepth) then throw "witness too deep"
  let [(e,_)] := stack | throw "expected one complete expression"
  return e

structure Render where
  tokens : String := "// AXIOM-0 usage-v1\n"
  helpers : String := ""
  next : Nat := 0
  successor : Bool := false

structure Value where
  text : String
  ty : Ty
  -- A bit is set only after a successful environment lookup.
  refs : Nat := 0

abbrev Emit := StateT Render (Except String)

def tag (s : String) : Emit Unit :=
  modify fun r => { r with tokens := r.tokens ++ "//| " ++ s ++ "\n" }

def fresh (stem : String) : Emit String := do
  let id := (← get).next
  modify fun r => { r with next := id + 1 }
  return stem ++ toString id

def helper (name args body : String) : Emit Unit :=
  modify fun r => { r with helpers := r.helpers ++ "static inline uint64_t " ++ name ++
    "(" ++ args ++ ") {\n" ++ body ++ "}\n\n" }

def x (i : Nat) := "x_" ++ toString i
def unused (i : Nat) := "    (void)" ++ x i ++ ";\n"
def ret (v : String) := "    return " ++ v ++ ";\n"
def join (parts : List String) := String.intercalate ", " parts
def u64 (s : String) := "uint64_t " ++ s

-- Reconstruct each helper's actual free levels independently of the usage
-- analysis. Passing a value to an unused binder is still a syntactic capture.
def captures (d : Nat) (v : Value) := (List.range d).filter v.refs.testBit

-- Reconstruct the compiler's parenthesis budget from the witness alone.
-- A split starts a fresh expression. Its name is assigned after all nested
-- helpers and it captures exactly the live outer levels in ascending order.
def maxParens : Nat := 254
def innerNest (nest : Nat) := if nest ≥ maxParens then 0 else nest
def outerRefs (d refs : Nat) := refs &&& ((1 <<< d) - 1)

def finish (stem : String) (d nest : Nat) (v : Value) : Emit Value := do
  if nest < maxParens then return v
  let free := (captures d v).map x
  let name ← fresh (stem ++ "_part_")
  let params := if free.isEmpty then "void" else join (free.map u64)
  helper name params (ret v.text)
  return { v with text := name ++ "(" ++ join free ++ ")" }

def emit (stem : String) (env : Array Ty) (nest : Nat) : Term → Emit Value
  | .number n => do
    tag ("n" ++ toString n)
    return ⟨toString n ++ "ULL", .nat, 0⟩
  | .bit b => do
    tag (if b then "T" else "F")
    return ⟨toString b, .bool, 0⟩
  | .unit => do tag "U"; return ⟨"0ULL", .unit, 0⟩
  | .erased => do tag "E"; return ⟨"0ULL", .erased, 0⟩
  | .var l => do
    let some ty := env[l]? | throw "unbound level"
    tag ("v" ++ toString l)
    return ⟨x l, ty, 1 <<< l⟩
  | .succ a => do
    let v ← emit stem env (innerNest nest + 1) a
    unless v.ty == .nat do throw "successor expects Nat"
    tag "S"
    modify fun r => { r with successor := true }
    finish stem env.size nest {v with text := stem ++ "_succ(" ++ v.text ++ ")"}
  | .branch c y n => do
    let child := innerNest nest + 2
    let test ← emit stem env child c
    let yes ← emit stem env child y
    let no ← emit stem env child n
    unless test.ty == .bool && yes.ty == no.ty do throw "invalid branch types"
    tag "I"
    let code := "((" ++ test.text ++ ") ? (" ++ yes.text ++ ") : (" ++ no.text ++ "))"
    finish stem env.size nest ⟨code, yes.ty, test.refs ||| yes.refs ||| no.refs⟩
  | .apply a b => do
    let d := env.size
    let arg ← emit stem env (innerNest nest + 1) a
    let body ← emit stem (env.push arg.ty) 0 b
    let free := captures d body
    let name ← fresh (stem ++ "_apply_")
    let ignoreArg := if body.refs.testBit d then "" else unused d
    helper name (join ((free ++ [d]).map (u64 ∘ x))) (ignoreArg ++ ret body.text)
    tag "A"
    finish stem d nest ⟨name ++ "(" ++ join (free.map x ++ [arg.text]) ++ ")", body.ty,
      outerRefs d body.refs ||| arg.refs⟩
  | .fold b t s => do
    let d := env.size
    let name ← fresh (stem ++ "_natrec_")
    let base ← emit stem env (innerNest nest + 1) b
    let target ← emit stem env (innerNest nest + 1) t
    let step ← emit stem ((env.push .nat).push base.ty) 0 s
    unless target.ty == .nat && base.ty == step.ty do throw "invalid fold types"
    let free := captures d step
    let params := join ((free.map x ++ ["_base", "_target"]).map u64)
    let acc := x (d+1)
    let index := x d
    helper name params ("    uint64_t " ++ acc ++ " = _base;\n    for (uint64_t " ++ index ++
      " = 0ULL; " ++ index ++ " < _target; ++" ++ index ++ ") {\n        " ++
      acc ++ " = " ++ step.text ++ ";\n    }\n" ++ ret acc)
    tag "R"
    let args := join (free.map x ++ [base.text, target.text])
    finish stem d nest ⟨name ++ "(" ++ args ++ ")", base.ty,
      outerRefs d step.refs ||| base.refs ||| target.refs⟩

def ctype (ty : Ty) := if ty == .bool then "bool" else "uint64_t"

def document (req : Request) (term : Term) : Except String ByteArray := do
  let stem := "axiom0_" ++ req.name
  let (body, r) ← (emit stem req.params.toArray 0 term).run {}
  unless body.ty == req.result do throw "result type mismatch"
  let args := join (req.params.zipIdx.map fun (ty,i) => ctype ty ++ " " ++ x i)
  let unusedArgs := String.join ((List.range req.params.length).map fun i =>
    if body.refs.testBit i then "" else unused i)
  let succ := if r.successor then "static inline uint64_t " ++ stem ++
      "_succ(uint64_t n) {\n    return n == UINT64_MAX ? n : n + 1ULL;\n}\n\n" else ""
  let code := r.tokens ++ "// Generated by AXIOM-0's scalar C99 backend.\n" ++
    "#include <stdint.h>\n#include <stdbool.h>\n\n" ++ succ ++ r.helpers ++
    ctype req.result ++ " " ++ req.name ++ "(" ++ args ++ ") {\n" ++
    unusedArgs ++ ret body.text ++ "}\n"
  return code.toUTF8

def accepts (req : Request) (file : ByteArray) (term : Term) : Bool :=
  let w := weight req.params.length term
  decide ((document req term).toOption = some file) &&
    req.linear.all (fun i => Q.one.permits (w i))

-- The conclusion binds the entire file and every required parameter. Every
-- modeled trace has exactly one logical reference, and such traces exist.
theorem accepted_linear {req : Request} {file : ByteArray} {term : Term}
    (ok : accepts req file term = true) (i : Nat) (required : i ∈ req.linear) :
    (document req term).toOption = some file ∧
    (∃ n, Count (plan req.params.length i term) n) ∧
    ∀ n, Count (plan req.params.length i term) n → n = 1 := by
  simp only [accepts, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true] at ok
  have check := ok.2 i required
  rw [weight_eq] at check
  exact ⟨ok.1, possible _, fun _ run => linear_exact check run⟩

#print axioms accepted_linear
end ExportCheck
