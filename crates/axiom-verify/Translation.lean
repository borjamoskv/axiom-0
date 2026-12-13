-- A translation validator for named scalar programs. It consumes an existing
-- residual tree. It never evaluates a source loop or expands a closure to
-- discover what code the producer should have emitted.
namespace Translation
open ExportCheck Usage Scalar

structure Binder where
  name : String
  qty : Q

inductive Expr where
  | zero
  | bit (b : Bool)
  | read (name : String)
  | succ (x : Expr)
  | branch (c y n : Expr)
  | bind (x : Binder) (dom cod : Ty) (arg body : Expr)
  | define (f : String) (x : Binder) (dom cod result : Ty) (fnBody body : Expr)
  | call (f : String) (arg : Expr)
  | fold (index acc : Binder) (ty : Ty) (base target step : Expr)

def put (env : String → α) (key : String) (v : α) : String → α :=
  fun k => if k = key then v else env k

abbrev Vars := String → Nat
abbrev Fns := String → Nat → Nat
abbrev Levels := String → Option Nat
abbrev Closures := String → Nat → Term → Bool

-- The named semantics uses lexical functions and no runtime levels.
def eval (v : Vars) (f : Fns) : Expr → Nat
  | .zero => 0
  | .bit b => if b then 1 else 0
  | .read n => v n
  | .succ x => min limit (eval v f x + 1)
  | .branch c y n => if eval v f c = 0 then eval v f n else eval v f y
  | .bind x _ _ a b => eval (put v x.name (eval v f a)) f b
  | .define name x _ _ _ a b =>
    eval v (put f name (fun arg => eval (put v x.name arg) f a)) b
  | .call name a => f name (eval v f a)
  | .fold i a _ b t s =>
    iterate (eval v f b) (fun k acc => eval (put (put v i.name k) a.name acc) f s) (eval v f t)

def localOK (q : Q) (depth level : Nat) (body : Term) : Bool :=
  q.permits (weight depth body level)

-- Every scalar binder has a concrete level. A static function instead stores
-- a checker that closes over the definition site and binds its parameter at
-- the depth of each call. Check the actual argument in the caller's scope.
def links (l : Levels) (g : Closures) (d : Nat) : Expr → Term → Bool
  | .zero => fun | .number 0 => true | _ => false
  | .bit b => fun | .bit t => b == t | _ => false
  | .read n => fun | .var i => decide (l n = some i) | _ => false
  | .succ x => fun | .succ t => links l g d x t | _ => false
  | .branch c y n => fun
    | .branch ct yt nt => links l g d c ct && links l g d y yt && links l g d n nt
    | _ => false
  | .bind x _ _ a b => fun
    | .apply atree bt =>
      links l g d a atree && links (put l x.name (some d)) g (d+1) b bt &&
        localOK x.qty (d+1) d bt
    | _ => false
  | .define name x _ _ _ a b =>
    let closure := fun k t => links (put l x.name (some k)) g (k+1) a t &&
                              localOK x.qty (k+1) k t
    links l (put g name closure) d b
  | .call name a => fun
    | .apply arg body => links l g d a arg && g name d body
    | _ => false
  | .fold i a _ b t s => fun
    | .fold bt tt st =>
      links l g d b bt && links l g d t tt &&
        links (put (put l i.name (some d)) a.name (some (d+1))) g (d+2) s st &&
        localOK i.qty (d+2) d st && localOK a.qty (d+2) (d+1) st
    | _ => false

def Aligned (l : Levels) (v : Vars) (xs : List Nat) : Prop :=
  ∀ n i, l n = some i → xs[i]? = some (v n)

-- A closure remains valid under any number of subsequently bound variables.
def Related (g : Closures) (f : Fns) (xs : List Nat) : Prop :=
  ∀ name (extra : List Nat) (arg : Nat) (body : Term),
    g name (xs ++ extra).length body = true →
    value ((xs ++ extra) ++ [arg]) body = f name arg

variable {l : Levels} {v : Vars} {g : Closures} {f : Fns} {xs : List Nat}

theorem Aligned.extend (h : Aligned l v xs) (extra : List Nat) :
    Aligned l v (xs ++ extra) := by
  intro n i hi
  have eq := h n i hi
  obtain ⟨lt, _⟩ := List.getElem?_eq_some_iff.mp eq
  rw [List.getElem?_append_left lt, eq]

theorem Aligned.push (h : Aligned l v xs) (key : String) (arg : Nat) :
    Aligned (put l key (some xs.length)) (put v key arg) (xs ++ [arg]) := by
  intro n i hi
  by_cases hn : n = key
  · simp [put, hn] at hi
    subst i
    simp [put, hn]
  · simp [put, hn] at hi ⊢
    exact h.extend [arg] n i hi

theorem Related.extend (h : Related g f xs) (extra : List Nat) :
    Related g f (xs ++ extra) := by
  intro name more arg body
  rw [List.append_assoc]
  exact h name (extra ++ more) arg body

theorem preserves (e : Expr) (t : Term) (hv : Aligned l v xs) (hf : Related g f xs)
    (ok : links l g xs.length e t = true) : value xs t = eval v f e := by
  induction e generalizing xs l v g f t with
  | zero =>
    cases t <;> simp [links] at ok
    rename_i n
    cases n <;> simp_all [value, eval]
  | bit b =>
    cases t <;> simp [links] at ok
    simp [value, eval, ok]
  | read n =>
    cases t <;> simp [links] at ok
    simp [value, eval, hv n _ ok]
  | succ x ih =>
    cases t <;> simp [links] at ok
    rw [value, eval, ih _ hv hf ok]
  | branch c y n ic iy ino =>
    cases t <;> simp [links] at ok
    rw [value, eval, ic _ hv hf ok.1.1, iy _ hv hf ok.1.2, ino _ hv hf ok.2]
  | bind x dom cod a b ia ib =>
    cases t <;> simp [links] at ok
    rw [value, eval, ia _ hv hf ok.1.1]
    exact ib _ (hv.push x.name _) (hf.extend [_]) (by simpa using ok.1.2)
  | define name x dom cod result a b ia ib =>
    rw [eval]
    refine ib t hv ?_ ok
    intro k extra arg body h
    by_cases hn : k = name
    · simp only [put, hn, ↓reduceIte, Bool.and_eq_true] at h ⊢
      exact ia _ ((hv.extend extra).push x.name arg)
        ((hf.extend extra).extend [arg]) (by simpa [Nat.add_assoc] using h.1)
    · simp only [put, hn, ↓reduceIte] at h ⊢
      exact hf k extra arg body h
  | call name a ia =>
    cases t <;> simp [links] at ok
    rw [value, eval, ia _ hv hf ok.1]
    simpa using hf name [] (eval v f a) _ (by simpa using ok.2)
  | fold i a ty b target s ib it istep =>
    cases t <;> simp [links] at ok
    rw [value, eval, ib _ hv hf ok.1.1.1.1, it _ hv hf ok.1.1.1.2]
    congr 1
    funext k acc
    have step := istep _ ((hv.push i.name k).push a.name acc)
      ((hf.extend [k]).extend [acc]) (by simpa [List.append_assoc, Nat.add_assoc] using ok.1.1.2)
    simpa using step

#print axioms preserves

-- Public binders are distinct. A missing name returns the length, so it
-- cannot denote a retained level.
def locate (name : String) : List String → Nat
  | [] => 0
  | x :: rest => if name = x then 0 else locate name rest + 1

def positions (names : List String) : Levels := fun name =>
  let i := locate name names
  if i < names.length then some i else none

def inputs (names : List String) (data : List Nat) : Vars :=
  fun name => data[locate name names]?.getD 0

theorem initial {names : List String} (len : xs.length = names.length) :
    Aligned (positions names) (inputs names xs) xs := by
  intro n i hi
  simp only [positions] at hi
  split at hi
  · rename_i h
    have lt : locate n names < xs.length := by simpa [len] using h
    have eq := Option.some.inj hi
    subst i
    simp [inputs, List.getElem?_eq_getElem lt]
  · contradiction

def corresponds (names : List String) (e : Expr) (t : Term) : Bool :=
  links (positions names) (fun _ _ _ => false) names.length e t

-- One fixed residual expression must satisfy both tests. No choice of
-- environments or execution paths is delegated to the producer.
theorem validated_translation {names : List String} {e : Expr} {t : Term}
    {req : Request} {file : ByteArray} (ok : accepts req file t = true)
    (same : corresponds names e t = true) (i : Nat) (required : i ∈ req.linear) :
    (document req t).toOption = some file ∧
    (∀ data : List Nat, data.length = names.length →
      value data t = eval (inputs names data) (fun _ _ => 0) e) ∧
    (∃ n, Count (plan req.params.length i t) n) ∧
    ∀ n, Count (plan req.params.length i t) n → n = 1 := by
  have linear := accepted_linear ok i required
  refine ⟨linear.1, ?_, linear.2⟩
  intro data len
  refine preserves (g := fun _ _ _ => false) e t (initial len) ?_ ?_
  · simp [Related]
  · simpa only [len, corresponds] using same

#print axioms validated_translation
end Translation
