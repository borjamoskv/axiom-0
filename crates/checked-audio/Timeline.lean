-- Reference for a finite sequence of received blocks. A true flag represents
-- one lost block just before the corresponding received block.
namespace Timeline

def advance (limit cursor : Nat) (gap : Bool) : Nat :=
  min limit (cursor + if gap then 2 else 1)

def run (limit cursor : Nat) : List Bool → Nat
  | [] => cursor
  | flag :: rest => run limit (advance limit cursor flag) rest

def losses : List Bool → Nat
  | [] => 0
  | flag :: rest => (if flag then 1 else 0) + losses rest

theorem total (limit cursor : Nat) (flags : List Bool) (bound : cursor ≤ limit) :
    run limit cursor flags = min limit (cursor + flags.length + losses flags) := by
  induction flags generalizing cursor with
  | nil => simp [run, losses, Nat.min_eq_right bound]
  | cons flag rest ih =>
    rw [run, advance, ih _ (Nat.min_le_left _ _)]
    cases flag <;> simp [losses] <;> omega

theorem exact_slots (flags : List Bool) (fits : flags.length + losses flags ≤ 2^64 - 1) :
    run (2^64 - 1) 0 flags = flags.length + losses flags := by
  rw [total _ _ _ (Nat.zero_le _), Nat.zero_add, Nat.min_eq_right fits]

#print axioms total
#print axioms exact_slots
end Timeline
