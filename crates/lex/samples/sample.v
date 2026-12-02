(** * Lists of naturals, their sums and a verified insertion sort. *)

From Coq Require Import List Arith Lia.
Require Import Coq.Sorting.Permutation.
Import ListNotations.

Set Implicit Arguments.

(* The sum of a list, written by structural recursion. *)
Fixpoint sum (l : list nat) : nat :=
  match l with
  | [] => 0
  | x :: rest => x + sum rest
  end.

Lemma sum_app : forall l1 l2, sum (l1 ++ l2) = sum l1 + sum l2.
Proof.
  intros l1 l2. induction l1 as [| x l1 IH]; simpl.
  - reflexivity.
  - rewrite IH. lia.
Qed.

Section Sorting.
  Variable le : nat -> nat -> bool.

  Fixpoint insert (x : nat) (l : list nat) : list nat :=
    match l with
    | [] => [x]
    | y :: rest => if x <=? y then x :: y :: rest else y :: insert x rest
    end.

  Fixpoint sort (l : list nat) : list nat :=
    match l with
    | [] => []
    | x :: rest => insert x (sort rest)
    end.
End Sorting.

Inductive sorted : list nat -> Prop :=
  | sorted_nil : sorted []
  | sorted_one : forall x, sorted [x]
  | sorted_cons : forall x y l, x <= y -> sorted (y :: l) -> sorted (x :: y :: l).

#[local] Hint Constructors sorted : core.

Lemma insert_sorted : forall x l, sorted l -> sorted (insert x l).
Proof.
  intros x l H. induction H as [| y | y z l Hyz Hs IH]; simpl.
  - auto.
  - destruct (Nat.leb_spec x y); auto with arith.
  - destruct (Nat.leb_spec x y).
    + auto with arith.
    + simpl in IH. destruct (Nat.leb_spec x z); constructor; auto; lia.
Qed.

Theorem sort_sorted : forall l, sorted (sort l).
Proof.
  induction l as [| x l IH]; simpl; auto using insert_sorted.
Qed.

Lemma insert_perm : forall x l, Permutation (x :: l) (insert x l).
Proof.
  intros x l. induction l as [| y l IH]; simpl; auto.
  destruct (x <=? y); auto.
  eapply perm_trans; [apply perm_swap |]. now constructor.
Qed.

Theorem sort_perm : forall l, Permutation l (sort l).
Proof.
  induction l as [| x l IH]; simpl; auto.
  eapply perm_trans; [| apply insert_perm]. now constructor.
Qed.

Record point := mkPoint { px : nat; py : nat }.

Definition origin : point := {| px := 0; py := 0 |}.

Definition manhattan (p q : point) : nat :=
  (Nat.max (px p) (px q) - Nat.min (px p) (px q))
  + (Nat.max (py p) (py q) - Nat.min (py p) (py q)).

Example manhattan_origin : manhattan origin (mkPoint 3 4) = 7.
Proof. reflexivity. Qed.

Module Stack.
  Definition t := list nat.
  Definition empty : t := [].
  Definition push (x : nat) (s : t) : t := x :: s.
  Definition pop (s : t) : option (nat * t) :=
    match s with
    | [] => None
    | x :: rest => Some (x, rest)
    end.
End Stack.

Definition greeting := "say ""hello"" twice".

Compute sort [3; 1; 2].
Check sum_app.
