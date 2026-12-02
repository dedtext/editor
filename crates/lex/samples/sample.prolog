:- module(inventory, [add_item/4, total/2, low_stock/3, summary/2]).
:- use_module(library(lists)).
:- use_module(library(apply)).
:- dynamic item/4.

/* An inventory of goods kept in named bins.

   Each bin holds items with a quantity and a unit price, and the inventory
   reports totals, low stock and a plain text summary.
*/

%! add_item(+Bin, +Name, +Qty, +Price) is det.
add_item(Bin, Name, Qty, Price) :-
    must_be(atom, Bin),
    Qty >= 0,
    assertz(item(Bin, Name, Qty, Price)).

total(Bin, Total) :-
    findall(Q * P, item(Bin, _, Q, P), Costs),
    foldl([C, A0, A]>>(A is A0 + C), Costs, 0, Total).

low_stock(Bin, Under, Names) :-
    (   var(Under)
    ->  Limit = 5
    ;   Limit = Under
    ),
    findall(N, (item(Bin, N, Q, _), Q < Limit), Names).

count([], 0).
count([_|T], N) :-
    count(T, N0),
    N is N0 + 1.

max_list_([X], X) :- !.
max_list_([H|T], M) :-
    max_list_(T, M0),
    (   H > M0 -> M = H ; M = M0 ).

not_empty(Bin) :- \+ \+ item(Bin, _, _, _).

summary(Bin, Text) :-
    total(Bin, Total),
    aggregate_all(count, item(Bin, _, _, _), Count),
    format(atom(Text), "Bin ~w: ~d items, ~2f total~n", [Bin, Count, Total]).

code_of_a(C) :- C = 0'a.
quoted('Hello, World!').
escaped('it''s here').
hex(0xFF_FF).
ratio(0.75).

greeting --> [hello], name.
name --> [world].
name --> [prolog].

main :-
    add_item(main, 'Bolt', 120, 0.05),
    add_item(main, "Nut", 3, 0.02),
    summary(main, Text),
    writeln(Text),
    (   low_stock(main, 5, Low), Low \== []
    ->  format("low: ~w~n", [Low])
    ;   true
    ),
    halt.
