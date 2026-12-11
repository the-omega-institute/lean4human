import Mathlib

def wishpool_answer_type : Type := Int → Nat → Int
def wishpool_answer_spec : wishpool_answer_type → Prop := fun distance =>
  ∀ v : Int, distance v 0 = 0 ∧ ∀ t : Nat, distance v (t + 1) = distance v t + v
