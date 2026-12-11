import Std

namespace FangXia

/-- One-line notation for the permutations of 0, ..., n - 1. -/
def words (n : Nat) : Nat → List (List Nat)
  | 0 => [[]]
  | m + 1 => (List.range n).flatMap (fun x => (words n m).map (x :: ·))

def permutations (n : Nat) : List (List Nat) :=
  (words n n).filter (fun p => decide p.Nodup)

/-- At each coincident position i, p(i) is a fixed point of p composed with q⁻¹. -/
def agreements (p q : List Nat) : Nat :=
  (p.zip q).countP (fun (x, y) => x == y)

def feasible (n : Nat) (family : List (List Nat)) : Prop :=
  family ⊆ permutations n ∧
  family.Pairwise (fun p q => p ≠ q ∧ agreements p q ≠ n - 3)

/-- A reader can evaluate both projections without extracting data from a proof. -/
structure Maximum where
  value : Nat
  witness : List (List Nat)

def exactAt (n : Nat) (answer : Maximum) : Prop :=
  feasible n answer.witness ∧ answer.witness.length = answer.value ∧
  ∀ family, feasible n family → family.length ≤ answer.value

end FangXia

def wishpool_answer_type : Type := Nat → FangXia.Maximum

/-- Section 4.3 defines the forbidden intersection i in {1, ..., n}; i = n-3. -/
def wishpool_answer_spec (answer : wishpool_answer_type) : Prop :=
  ∀ n, 4 ≤ n → FangXia.exactAt n (answer n)
