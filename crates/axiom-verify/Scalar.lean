-- Denotation of the scalar residual language. Only well-scoped terms that
-- pass document reconstruction are accepted at the file boundary.
namespace Scalar
open ExportCheck

def limit : Nat := 2^64 - 1

def iterate (base : Nat) (step : Nat → Nat → Nat) : Nat → Nat
  | 0 => base
  | i + 1 => step i (iterate base step i)

def value (env : List Nat) : Term → Nat
  | .var l => env[l]?.getD 0
  | .number n => n
  | .bit b => if b then 1 else 0
  | .unit | .erased => 0
  | .succ x => min limit (value env x + 1)
  | .branch c y n => if value env c = 0 then value env n else value env y
  | .apply a b => value (env ++ [value env a]) b
  | .fold b t s =>
    iterate (value env b) (fun i acc => value (env ++ [i, acc]) s) (value env t)

end Scalar
