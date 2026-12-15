-- A Boolean accumulator exercises a second result type and a different
-- specification from the cursor. Every step flips the bit.
namespace Parity
open ExportCheck Scalar

def flip : Term :=
  .fold (.var 0) (.var 1) (.branch (.var 3) (.bit false) (.bit true))

theorem correct (initial : Bool) (n : Nat) :
    value [if initial then 1 else 0, n] flip =
      if n % 2 = 0 then (if initial then 1 else 0) else (if initial then 0 else 1) := by
  cases initial <;> simp [value, flip] <;> induction n with
    | zero => simp [iterate]
    | succ i ih =>
      rw [iterate, ih]
      by_cases even : i % 2 = 0
      · have next : (i+1) % 2 ≠ 0 := by omega
        simp [even, next]
      · have next : (i+1) % 2 = 0 := by omega
        simp [even, next]


#eval Audio.matchFile "parity.c" ⟨"parity", [.bool, .nat], [0], .bool⟩ flip
end Parity

run_cmd ProofReplay.check [``Timeline.total, ``Timeline.exact_slots, ``Audio.advance_correct,
  ``Audio.repeat_correct, ``Parity.correct]
