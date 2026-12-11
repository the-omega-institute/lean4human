import Target

namespace FangXia.Four

/-- The n = 4 acceptance example. -/
def wishpool_answer_type : Type := Nat
def wishpool_answer_spec (value : wishpool_answer_type) : Prop := exactAt 4 value

def wishpool_answer : wishpool_answer_type := (8 : Nat)

private def witness : List (List Nat) := [
  [0, 1, 2, 3], [1, 0, 3, 2], [2, 3, 0, 1], [3, 2, 1, 0],
  [1, 0, 2, 3], [0, 1, 3, 2], [2, 3, 1, 0], [3, 2, 0, 1]
]

/-- The last entry and the cyclic orientation of the other three entries determine
eight classes. Distinct members of one class agree at the last entry alone. -/
private def label (p : List Nat) : Nat :=
  match p with
  | [a,b,c,d] => 2*d + (if (a < b && b < c) || (b < c && c < a) || (c < a && a < b)
                          then 0 else 1)
  | _ => 8

private theorem labelsDistinct :
    ∀ p ∈ permutations 4, ∀ q ∈ permutations 4,
      p ≠ q → agreements p q ≠ 1 → label p ≠ label q := by decide

private theorem labelsBounded :
    (permutations 4).map label ⊆ List.range 8 := by decide

theorem wishpool_solution : wishpool_answer_spec wishpool_answer := by
  constructor
  · exact ⟨witness, ⟨by decide, by decide⟩, rfl⟩
  · intro family feasibleFamily
    obtain ⟨subset, pairs⟩ := feasibleFamily
    have distinct : (family.map label).Nodup :=
      List.pairwise_map.mpr (pairs.imp_of_mem (fun hp hq hab =>
        labelsDistinct _ (subset hp) _ (subset hq) hab.1 hab.2))
    have bound := distinct.length_le_of_subset ((List.map_subset label subset).trans labelsBounded)
    simpa [wishpool_answer] using bound

end FangXia.Four
