/-!
# Shelves and parcels

A small inventory of shelves and parcels, with a report and a parser for its records.
The records are lines such as `parcel 12 weight=3.5 tags=fragile,blue`.

/- A nested comment inside the module doc, which still continues
   until the outer close. -/
-/

import Std.Data.HashMap
import Lean.Data.Json

open Std (HashMap)
open Lean in
set_option autoImplicit false

namespace Inventory

universe u v

/-- The most shelves that a store holds. -/
def maxShelves : Nat := 1024

def defaultWeight : Float := 0.25
def mask : UInt32 := 0xFF00FF00
def flags : UInt8 := 0b10100101
def epsilon : Float := 1.5e-6
def greeting : String := "inventory ready"

def help : String := r#"usage: shelf [options] <file>
  --report   print a "summary" of every shelf
  --strict   reject unknown tags
"#

def banner : String := "a string that runs \
    over two lines with an \"escaped\" quote"

/-- A tag on a parcel, such as `fragile` or a color. -/
inductive Tag where
  | fragile
  | heavy
  | color (name : String)
  deriving Repr, BEq, Hashable, Inhabited

/-- A parcel with its weight in kilograms and its tags. -/
structure Parcel where
  id : Nat
  weight : Float := defaultWeight
  tags : List Tag := []
  deriving Repr, Inhabited

/-- A shelf, which holds parcels up to its capacity. -/
structure Shelf (α : Type u) where
  name : String
  capacity : Nat
  items : Array α := #[]
  deriving Repr

class Weighted (α : Type u) where
  weight : α → Float

instance : Weighted Parcel where
  weight p := p.weight

instance : ToString Tag where
  toString
    | .fragile => "fragile"
    | .heavy => "heavy"
    | .color c => s!"color {c}"

namespace Shelf

variable {α : Type u} [Weighted α]

/-- The total weight on the shelf. -/
def total (s : Shelf α) : Float :=
  s.items.foldl (fun acc x => acc + Weighted.weight x) 0.0

/-- Puts `x` on the shelf, unless the shelf is full. -/
def put (s : Shelf α) (x : α) : Except String (Shelf α) :=
  if s.items.size < s.capacity then
    .ok { s with items := s.items.push x }
  else
    .error s!"shelf {s.name} is full at {s.capacity} parcels"

@[simp] theorem put_name (s : Shelf α) (x : α) (s' : Shelf α)
    (h : s.put x = .ok s') : s'.name = s.name := by
  unfold put at h
  split at h <;> simp_all
  · cases h; rfl

end Shelf

/-- Parses one field such as `weight=3.5`, as its key and its value. -/
def parseField (field : String) : Option (String × String) :=
  match field.splitOn "=" with
  | [key, value] => some (key.trim, value.trim)
  | _ => none

def parseTag : String → Tag
  | "fragile" => .fragile
  | "heavy" => .heavy
  | other => .color other

/-- Parses a record, such as `parcel 12 weight=3.5 tags=fragile,blue`. -/
def parseRecord (line : String) : Except String Parcel := do
  let words := line.splitOn " " |>.filter (· ≠ "")
  let some head := words.head? | throw "an empty record"
  unless head == "parcel" do
    throw s!"expected a parcel, found {head.quote}"
  let some id := words[1]? >>= String.toNat? | throw "a parcel without an id"
  let mut parcel : Parcel := { id }
  for word in words.drop 2 do
    match parseField word with
    | some ("weight", w) =>
      -- A weight without a fraction is still a float.
      let n := w.toNat?.getD 0
      parcel := { parcel with weight := n.toFloat }
    | some ("tags", ts) =>
      parcel := { parcel with tags := ts.splitOn "," |>.map parseTag }
    | some (key, _) => throw s!"unknown field {key}"
    | none => throw s!"a field without '=' in \"{word}\""
  return parcel

/-- Sums a list of naturals, by recursion on the list. -/
def sum : List Nat → Nat
  | [] => 0
  | x :: xs => x + sum xs

theorem sum_append (xs ys : List Nat) : sum (xs ++ ys) = sum xs + sum ys := by
  induction xs with
  | nil => simp [sum]
  | cons x xs ih => simp [sum, ih, Nat.add_assoc]

theorem sum_nonneg (xs : List Nat) : 0 ≤ sum xs := Nat.zero_le _

example : ∀ n : Nat, n + 0 = n := fun n => rfl

example (p q : Prop) (hp : p) (hq : q) : p ∧ q ∧ p := ⟨hp, hq, hp⟩

theorem exists_bigger (n : Nat) : ∃ m, n < m := ⟨n + 1, Nat.lt_succ_self n⟩

lemma two_mul' (n : ℕ) : 2 * n = n + n := by
  omega

def compose {α β γ : Sort _} (g : β → γ) (f : α → β) : α → γ := λ x => g (f x)

notation:65 a " ⊕ " b => compose a b

macro "shelf!" n:num : term => `(Shelf.mk "auto" $n #[])

def x₁ : Nat := 1
def «a name with spaces» : Nat := 2
def chars : List Char := ['a', '\n', '\'', '∀', '\x41', '\u{1F600}']
def names : List Lean.Name := [`Nat.succ, ``List.map, `x]

/-- Reports each shelf by name with its weight. -/
def report (shelves : List (Shelf Parcel)) : String := Id.run do
  let mut out := ""
  for s in shelves do
    out := out ++ s!"{s.name}: {s.total} kg in {s.items.size} parcels\n"
  return out

partial def countdown (n : Nat) : IO Unit := do
  if n == 0 then
    IO.println "liftoff"
  else
    IO.println s!"{n}..."
    countdown (n - 1)

private def secret : Nat := 42

noncomputable def choice (h : Nonempty Nat) : Nat := Classical.choice h

mutual
  def isEven : Nat → Bool
    | 0 => true
    | n + 1 => isOdd n
  def isOdd : Nat → Bool
    | 0 => false
    | n + 1 => isEven n
end

theorem isEven_two : isEven 2 = true := by decide

def tally (xs : Array Nat) : HashMap Nat Nat := Id.run do
  let mut counts : HashMap Nat Nat := {}
  for x in xs do
    counts := counts.insert x (counts.getD x 0 + 1)
  return counts

def fib : Nat → Nat
  | 0 | 1 => 1
  | n + 2 => fib n + fib (n + 1)
termination_by n => n

#eval fib 10
#check @Shelf.put
#print axioms sum_append

end Inventory

def main (args : List String) : IO UInt32 := do
  let stdin ← IO.getStdin
  let line ← stdin.getLine
  match Inventory.parseRecord line.trim with
  | .ok p => IO.println s!"parcel {p.id} weighs {p.weight}"; return 0
  | .error e => IO.eprintln s!"error: {e}"; return 1
