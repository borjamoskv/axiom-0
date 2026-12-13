-- A lower and upper bound on the result relative to a retained Nat input.
-- Both endpoints saturate independently. Unknown facts cannot discharge a
-- request. Joining branches forgets the condition and covers both paths.
namespace Delta
open ExportCheck Scalar

structure Range where
  lo : Nat
  hi : Nat

def holds (x : Nat) (r : Range) (n : Nat) : Prop :=
  min limit (x + r.lo) ≤ n ∧ n ≤ min limit (x + r.hi)

abbrev Env := Nat → Option Range

def push (env : Env) (depth : Nat) (r : Option Range) : Env :=
  fun i => if i = depth then r else if i < depth then env i else none

def analyze (env : Env) (d : Nat) : Term → Option Range
  | .var i => env i
  | .succ a => do
    let r ← analyze env d a
    return ⟨r.lo + 1, r.hi + 1⟩
  | .branch _ y n => do
    let a ← analyze env d y
    let b ← analyze env d n
    return ⟨min a.lo b.lo, max a.hi b.hi⟩
  | .apply a b => analyze (push env d (analyze env d a)) (d+1) b
  | .fold base _ step => do
    let b ← analyze env d base
    -- The number of iterations may be unknown. Widen the upper bound and
    -- require the lower bound to be inductive, including zero iterations.
    let inv : Range := ⟨b.lo, limit⟩
    let s ← analyze (push (push env d none) (d+1) (some inv)) (d+2) step
    if b.lo ≤ s.lo then some inv else none
  | _ => none

def tracks (x : Nat) (env : Env) (xs : List Nat) : Prop :=
  ∀ i r, env i = some r → holds x r (xs[i]?.getD 0)

theorem extend {x : Nat} {env : Env} {xs : List Nat} (h : tracks x env xs)
    (v : Nat) (r : Option Range) (hv : ∀ a, r = some a → holds x a v) :
    tracks x (push env xs.length r) (xs ++ [v]) := by
  intro i a eq
  unfold push at eq
  split at eq
  · subst i
    simpa using hv a eq
  · split at eq
    · rename_i lt
      rw [List.getElem?_append_left lt]
      exact h i a eq
    · contradiction

theorem clamp_mono {a b : Nat} (h : a ≤ b) : min limit a ≤ min limit b :=
  Nat.le_min.mpr ⟨Nat.min_le_left _ _, Nat.le_trans (Nat.min_le_right _ _) h⟩

theorem clamp_next (a : Nat) :
    min limit (min limit a + 1) = min limit (a + 1) := by
  rcases Nat.le_total a limit with le | le
  · rw [Nat.min_eq_right le]
  · rw [Nat.min_eq_left le, Nat.min_eq_left (Nat.le_add_right limit 1),
        Nat.min_eq_left (Nat.le_trans le (Nat.le_add_right a 1))]

theorem next_bound {x v : Nat} {r : Range} (h : holds x r v) :
    holds x ⟨r.lo + 1, r.hi + 1⟩ (min limit (v+1)) := by
  have lo := clamp_mono (Nat.add_le_add_right h.1 1)
  have hi := clamp_mono (Nat.add_le_add_right h.2 1)
  rw [clamp_next] at lo hi
  exact ⟨lo, hi⟩

theorem widen {x v : Nat} {a b : Range} (h : holds x a v)
    (lo : b.lo ≤ a.lo) (hi : a.hi ≤ b.hi) : holds x b v :=
  ⟨Nat.le_trans (clamp_mono (Nat.add_le_add_left lo _)) h.1,
   Nat.le_trans h.2 (clamp_mono (Nat.add_le_add_left hi _))⟩

theorem invariant {x v : Nat} {a : Range} {lo : Nat} (h : holds x a v)
    (lower : lo ≤ a.lo) : holds x ⟨lo, limit⟩ v := by
  refine ⟨Nat.le_trans (clamp_mono (Nat.add_le_add_left lower x)) h.1, ?_⟩
  have top := Nat.le_trans h.2 (Nat.min_le_left _ _)
  exact Nat.le_min.mpr ⟨top, Nat.le_trans top (Nat.le_add_left _ _)⟩

theorem sound (t : Term) {x : Nat} {env : Env} {xs : List Nat} {r : Range}
    (h : tracks x env xs) (ok : analyze env xs.length t = some r) :
    holds x r (value xs t) := by
  induction t generalizing env xs r with
  | var i => exact h i r ok
  | succ a ia =>
    cases ha : analyze env xs.length a with
    | none => simp [analyze, ha] at ok
    | some ra =>
      simp [analyze, ha] at ok
      subst r
      rw [value]
      exact next_bound (ia h ha)
  | branch c y n _ iy ino =>
    cases hy : analyze env xs.length y with
    | none => simp [analyze, hy] at ok
    | some ry =>
      cases hn : analyze env xs.length n with
      | none => simp [analyze, hy, hn] at ok
      | some rn =>
        simp [analyze, hy, hn] at ok
        subst r
        have yes := iy h hy
        have no := ino h hn
        rw [value]
        split
        · exact widen no (Nat.min_le_right _ _) (Nat.le_max_right _ _)
        · exact widen yes (Nat.min_le_left _ _) (Nat.le_max_left _ _)
  | apply a b ia ib =>
    rw [value]
    apply ib (extend h _ (analyze env xs.length a) (fun _ ha => ia h ha))
    simpa [analyze] using ok
  | fold base target step ib _ istep =>
    cases hb : analyze env xs.length base with
    | none => simp [analyze, hb] at ok
    | some b =>
      let inv : Range := ⟨b.lo, limit⟩
      let inside := push (push env xs.length none) (xs.length+1) (some inv)
      rw [analyze, hb] at ok
      change ((analyze inside (xs.length+2) step >>= fun s =>
        if b.lo ≤ s.lo then some inv else none) = some r) at ok
      cases hs : analyze inside (xs.length+2) step with
      | none => simp [hs] at ok
      | some s =>
        rw [hs] at ok
        by_cases le : b.lo ≤ s.lo
        · simp [le] at ok
          subst r
          rw [value]
          induction value xs target with
          | zero =>
            exact invariant (ib h hb) (Nat.le_refl _)
          | succ k ih =>
            rw [iterate]
            have index := extend h k none (by simp)
            have acc := extend index _ (some inv) (by intro a eq; cases eq; exact ih)
            have next := istep acc (r := s) (by simpa [inside, Nat.add_assoc] using hs)
            simpa [inv] using invariant next le
        · simp [le] at ok
  | _ => simp [analyze] at ok

def approved (i lo hi : Nat) (d : Nat) (t : Term) : Bool :=
  match analyze (fun j => if i = j then some ⟨0, 0⟩ else none) d t with
  | none => false
  | some r => decide (lo ≤ r.lo ∧ r.hi ≤ hi)

theorem guaranteed {i lo hi : Nat} {t : Term} (xs : List Nat) (x : Nat)
    (input : xs[i]? = some x) (valid : x ≤ limit)
    (ok : approved i lo hi xs.length t = true) :
    min limit (x + lo) ≤ value xs t ∧ value xs t ≤ min limit (x + hi) := by
  let env : Env := fun j => if i = j then some ⟨0,0⟩ else none
  have tracked : tracks x env xs := by
    intro j r eq
    simp only [env] at eq
    split at eq
    · subst j
      cases eq
      simp [holds, input, Nat.min_eq_right valid]
    · contradiction
  cases h : analyze env xs.length t with
  | none =>
    simp only [env] at h
    simp [approved, h] at ok
  | some r =>
    have bounds := sound t tracked h
    unfold approved at ok
    simp only [env] at h
    simp [h] at ok
    exact widen (b := ⟨lo, hi⟩) bounds ok.1 ok.2

#print axioms guaranteed
end Delta
