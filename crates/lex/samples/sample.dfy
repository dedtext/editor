// Lists of naturals, their sums and a verified insertion sort.

include "util.dfy"

module Sorting.Insertion {
  import opened Std.Wrappers

  /* A list of values, with /* nested */ comments allowed. */
  datatype List<T> = Nil | Cons(head: T, tail: List<T>)

  ghost function Sum(l: List<nat>): nat
    decreases l
  {
    match l
    case Nil => 0
    case Cons(x, rest) => x + Sum(rest)
  }

  predicate Sorted(s: seq<int>)
  {
    forall i, j :: 0 <= i < j < |s| ==> s[i] <= s[j]
  }

  function {:opaque} Insert(x: int, s: seq<int>): seq<int>
    requires Sorted(s)
    ensures Sorted(Insert(x, s))
    ensures multiset(Insert(x, s)) == multiset(s) + multiset{x}
  {
    if |s| == 0 then [x]
    else if x <= s[0] then [x] + s
    else [s[0]] + Insert(x, s[1..])
  }

  method SortArray(a: array<int>) returns (r: seq<int>)
    modifies a
    ensures Sorted(r)
  {
    r := [];
    var i := 0;
    while i < a.Length
      invariant 0 <= i <= a.Length
      invariant Sorted(r)
    {
      r := Insert(a[i], r);
      i := i + 1;
    }
  }

  class Counter {
    var count: nat
    const step: real := 0.5

    constructor (start: nat)
      ensures count == start && fresh(this)
    {
      count := start;
    }

    method Tick()
      modifies this
      ensures count == old(count) + 1
    {
      count := count + 1;
      var pair := (count, 'c');
      print pair.0, " ", @"verbatim ""quoted"" text", "\n";
    }
  }

  lemma SumNil()
    ensures Sum<nat>(Nil) == 0
  {
    assert {:split_here} true;
  }
}
