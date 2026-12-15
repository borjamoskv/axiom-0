-- First file of both verifier bundles. Load only the required Init modules.
prelude
import Init.Data.String
import Init.System.IO
import Init.Omega
import Init.Tactics

-- The resource algebra for one fixed input. A trace records how many
-- references survive selection, substitution and each iteration of a loop.
namespace Usage

inductive Q where
  | zero | one | many
  deriving DecidableEq

def Q.covers : Q → Nat → Prop
  | .zero, n => n = 0
  | .one, n => n = 1
  | .many, _ => True

def Q.plus : Q → Q → Q
  | .zero, b => b
  | a, .zero => a
  | _, _ => .many

def Q.times : Q → Q → Q
  | .zero, _ | _, .zero => .zero
  | .one, b => b
  | a, .one => a
  | _, _ => .many

def Q.branch (a b : Q) : Q := if a = b then a else .many
def Q.permits (a b : Q) : Bool := decide (a = .many ∨ a = b)

theorem plus_ok {a b : Q} {m n : Nat} (h : a.covers m) (k : b.covers n) :
    (a.plus b).covers (m+n) := by
  cases a <;> cases b <;> simp_all [Q.plus, Q.covers]

theorem times_ok {a b : Q} {m n : Nat} (h : a.covers m) (k : b.covers n) :
    (a.times b).covers (m*n) := by
  cases a <;> cases b <;> simp_all [Q.times, Q.covers]

theorem branch_ok {a b : Q} {m : Nat} (h : a.covers m ∨ b.covers m) :
    (a.branch b).covers m := by
  unfold Q.branch
  split
  · subst b; exact h.elim id id
  · trivial

-- The base is used once at zero iterations. A step may be repeated
-- arbitrarily often, under different branch decisions each time.
def loopQ (b s a : Q) : Q := (b.times (Q.one.branch a)).plus (s.times .many)

theorem loop_base {b s a : Q} {n : Nat} (h : b.covers n) :
    (loopQ b s a).covers n := by
  cases b <;> cases s <;> cases a <;> simp_all [loopQ, Q.covers, Q.times, Q.branch, Q.plus]

theorem loop_step {b s a : Q} {n k c : Nat} (h : (loopQ b s a).covers n)
    (hs : s.covers k) (ha : a.covers c) : (loopQ b s a).covers (k+n*c) := by
  cases b <;> cases s <;> cases a <;> simp_all [loopQ, Q.covers, Q.times, Q.branch, Q.plus]

inductive Plan where
  | skip | read
  | both (x y : Plan)
  | choose (x y : Plan)
  | scale (argument references : Plan)
  | loop (base step accumulator : Plan)

def analyze : Plan → Q
  | .skip => .zero
  | .read => .one
  | .both x y => (analyze x).plus (analyze y)
  | .choose x y => (analyze x).branch (analyze y)
  | .scale x y => (analyze x).times (analyze y)
  | .loop b s a => loopQ (analyze b) (analyze s) (analyze a)

-- A condition or recursion target is counted by 'both' before its continuation.
inductive Count : Plan → Nat → Prop where
  | skip : Count .skip 0
  | read : Count .read 1
  | both : Count x m → Count y n → Count (.both x y) (m+n)
  | left : Count x m → Count (.choose x y) m
  | right : Count y n → Count (.choose x y) n
  | scale : Count x m → Count y n → Count (.scale x y) (m*n)
  | start : Count b n → Count (.loop b s a) n
  | step : Count (.loop b s a) n → Count s k → Count a c → Count (.loop b s a) (k+n*c)

theorem sound {p : Plan} {n : Nat} (run : Count p n) : (analyze p).covers n := by
  induction run with
  | skip => rfl
  | read => rfl
  | both _ _ x y => exact plus_ok x y
  | left _ x => exact branch_ok (Or.inl x)
  | right _ y => exact branch_ok (Or.inr y)
  | scale _ _ x y => exact times_ok x y
  | start _ b => exact loop_base b
  | step _ _ _ l s a => exact loop_step l s a

theorem linear_exact {p : Plan} {n : Nat} (ok : Q.one.permits (analyze p) = true)
    (run : Count p n) : n = 1 := by
  have h := sound run
  have eq : analyze p = Q.one := by simpa [Q.permits, eq_comm] using ok
  rw [eq] at h
  exact h

theorem erased_absent {p : Plan} {n : Nat} (ok : Q.zero.permits (analyze p) = true)
    (run : Count p n) : n = 0 := by
  have h := sound run
  have eq : analyze p = Q.zero := by simpa [Q.permits, eq_comm] using ok
  rw [eq] at h
  exact h

#print axioms linear_exact
#print axioms erased_absent
end Usage
