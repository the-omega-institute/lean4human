import Std

namespace CrupiFicarra

/-- Unique normalized homogeneous representatives (1,x,y), (0,1,y), (0,0,1).
Used for points and for the coefficient triples of lines in PG(2,K). -/
inductive Coordinate (K : Type) where
  | affine (x y : K)
  | infinity (y : K)
  | last
deriving DecidableEq

def triple {K : Type} [OfNat K 0] [OfNat K 1] : Coordinate K → K × K × K
  | .affine x y => (1, x, y)
  | .infinity y => (0, 1, y)
  | .last => (0, 0, 1)

def incident {K : Type} [OfNat K 0] [OfNat K 1] [Add K] [Mul K] (p l : Coordinate K) : Prop :=
  let (x, y, z) := triple p
  let (a, b, c) := triple l
  a * x + b * y + c * z = 0

def allCoordinates {K : Type} (elements : List K) : List (Coordinate K) :=
  .last :: (elements.map .infinity ++
    elements.flatMap (fun x => elements.map (.affine x)))

def blockingSemioval {K : Type} [OfNat K 0] [OfNat K 1] [Add K] [Mul K]
    (elements : List K) (s : List (Coordinate K)) : Prop :=
  let plane := allCoordinates elements
  let tangentAt := fun p l => ∀ x ∈ s, incident x l ↔ x = p
  (∀ l ∈ plane, (∃ p ∈ s, incident p l) ∧
                (∃ p ∈ plane, incident p l ∧ p ∉ s)) ∧
  ∀ p ∈ s, ∃ t ∈ plane, tangentAt p t ∧
    ∀ l ∈ plane, tangentAt p l → l = t

end CrupiFicarra

def wishpool_answer_type : Type := Nat → Nat → Bool

/-- Quantifying over all q-element fields covers exactly the prime-power orders.
The finite carrier enumeration may have any order; Nodup and coverage fix its size. -/
def wishpool_answer_spec (classify : wishpool_answer_type) : Prop :=
  ∀ (K : Type) [Lean.Grind.Field K] (elements : List K),
    elements.Nodup → (∀ x, x ∈ elements) →
    let q := elements.length
    ∀ k, 5 < q → 2 * q + 2 ≤ k → k ≤ 3 * q - 5 →
      (classify q k = true ↔ ∃ s, s.Nodup ∧ s.length = k ∧
        CrupiFicarra.blockingSemioval elements s)
