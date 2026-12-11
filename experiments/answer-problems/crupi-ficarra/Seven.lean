import Target

namespace CrupiFicarra.Seven

/-- The entire q = 7 interval in Question 5.3. The carrier Fin 7 uses the
prime field operations modulo 7. -/
def wishpool_answer_type : Type := Nat → Bool
def wishpool_answer_spec (classify : wishpool_answer_type) : Prop :=
  ∀ k, 2 * 7 + 2 ≤ k → k ≤ 3 * 7 - 5 →
    (classify k = true ↔ ∃ s : List (Coordinate (Fin 7)),
      s.Nodup ∧ s.length = k ∧ blockingSemioval (List.finRange 7) s)

def wishpool_answer : wishpool_answer_type := fun k => k == 16

private def witness : List (Coordinate (Fin 7)) := [
  .last, .infinity 0, .infinity 1, .infinity 3, .infinity 6,
  .affine 0 0, .affine 0 2, .affine 0 4, .affine 0 5,
  .affine 1 0, .affine 2 0, .affine 2 3, .affine 4 2,
  .affine 5 0, .affine 6 1, .affine 6 3
]

set_option maxRecDepth 4096 in
set_option maxHeartbeats 4000000 in
private theorem witnessValid : blockingSemioval (List.finRange 7) witness := by
  unfold blockingSemioval incident
  decide

theorem wishpool_solution : wishpool_answer_spec wishpool_answer := by
  intro k lo hi
  have h : k = 16 := by omega
  subst k
  exact ⟨fun _ => ⟨witness, by decide, rfl, witnessValid⟩, fun _ => rfl⟩

end CrupiFicarra.Seven
