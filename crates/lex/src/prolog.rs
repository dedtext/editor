use crate::clike::{Byte, CLike, Syntax};
use crate::{Carried, Fraction, Lexer, Token};

/// Whether `b` is a byte of a Prolog symbol atom.
///
/// It is a `match`, which compiles to a table, because a search of a list is slow in the lexer's hottest loop.
fn symbol(b: u8) -> bool {
    words! {b; b'+' b'-' b'*' b'/' b'\\' b'^' b'<' b'>' b'=' b'~' b':' b'.' b'?' b'@' b'#' b'&' b'$'}
}

pub(crate) struct Prolog;

impl CLike<'_> for Prolog {
    const SYNTAX: Syntax<'static> = Syntax {
        line: b"%",
        quotes: b"\"'`",
        fraction: Fraction::BeforeDigit,
        leading_dot: false,
        extra: b"0!;+-*/\\^<>=~:.?@#&$",
        ..Syntax::C
    };

    fn extra(&mut self, lexer: &mut Lexer<'_>, b: u8, from: usize) -> Byte {
        match b {
            // `0'c` is the code of the char `c`, so its quote opens no atom.
            b'0' if lexer.peek(1) == Some(b'\'') => {
                lexer.at += 2;
                match lexer.peek(0) {
                    Some(b'\\') => lexer.skip_escape(),
                    Some(b'\'') if lexer.peek(1) == Some(b'\'') => lexer.at += 2,
                    Some(_) => lexer.step(),
                    None => {}
                }
                lexer.push(from, Token::Number);
            }
            b'!' | b';' => {
                lexer.at += 1;
                lexer.push(from, Token::Keyword);
            }
            b if symbol(b) && !lexer.at(Self::SYNTAX.block[0]) => {
                while lexer.peek(0).is_some_and(symbol) && !lexer.at(Self::SYNTAX.block[0]) {
                    lexer.at += 1;
                }
                let token = match &lexer.text[from..lexer.at] {
                    // The end of a clause.
                    b"." => None,
                    b":-" | b"-->" | b"?-" | b"->" | b"*->" | b"::" | b"\\+" => {
                        Some(Token::Keyword)
                    }
                    _ => Some(Token::Operator),
                };
                if let Some(token) = token {
                    lexer.push(from, token);
                }
            }
            _ => return Byte::Shared,
        }
        Byte::Read
    }

    fn name(&mut self, lexer: &mut Lexer<'_>, from: usize) -> Option<Carried> {
        let word = lexer.word();
        // A variable, which starts with a capital or `_`, is read whole so that its digits are not a number.
        if !word.starts_with(|c: char| c.is_ascii_lowercase()) {
            return None;
        }
        let calls = lexer.peek(0) == Some(b'(');
        let token = if from == 0 {
            // A word at the start of a line heads a clause, as in `append([], L, L).`.
            Some(Token::Defined)
        } else if calls && builtin(word) {
            Some(Token::Builtin)
        } else if calls {
            Some(Token::Function)
        } else {
            words! {word;
                Operator: "is" "mod" "rem" "div" "rdiv" "xor";
                Keyword: "true" "fail" "false";
                Builtin: "halt" "nl" "dynamic" "discontiguous" "multifile" "table" "initialization";
            }
        };
        if let Some(token) = token {
            lexer.push(from, token);
        }
        None
    }

    /// Reads a string closed by `quote`.
    fn string(&mut self, lexer: &mut Lexer<'_>, from: usize, quote: u8) -> Option<Carried> {
        let closed = lexer.doubled(quote, true);
        lexer.push(from, Token::String);
        (!closed).then_some(Carried::Quoted { quote })
    }
}

/// Whether `word` is a predicate that ISO Prolog or SWI-Prolog defines.
fn builtin(word: &str) -> bool {
    words! {word;
        "module" "use_module" "ensure_loaded" "consult" "include" "dynamic" "discontiguous" "multifile" "initialization"
        "meta_predicate" "table" "op" "set_prolog_flag" "call" "not" "once" "ignore" "forall" "findall" "bagof" "setof"
        "aggregate_all" "catch" "throw" "between" "succ" "plus" "length" "append" "member" "memberchk" "nth0" "nth1"
        "msort" "sort" "predsort" "maplist" "foldl" "exclude" "assert" "asserta" "assertz" "retract" "retractall"
        "abolish" "functor" "arg" "copy_term" "atom" "number" "integer" "float" "var" "nonvar" "compound" "callable"
        "is_list" "ground" "atom_codes" "atom_chars" "atom_length" "atom_concat" "sub_atom" "atom_number" "atom_string"
        "atomic_list_concat" "char_code" "number_codes" "string_concat" "string_chars" "string_codes" "split_string"
        "format" "write" "writeln" "print" "write_canonical" "writeq" "read" "read_term" "print_message" "tab" "halt"
        "phrase" "nb_getval" "b_getval" "nb_setval" "b_setval"
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::cases;

    cases! {
        #![lang(Prolog)]

        fn a_clause_colors_its_head_its_neck_and_its_calls_but_not_its_variables() {
            "grandparent(X, Z) :- parent(X, Y), parent(Y, Z)." => [
                Defined("grandparent"), Keyword(":-"), Function("parent"), Function("parent"),
            ],
            "parent(tom, bob)." => [Defined("parent")],
            "main." => [Defined("main")],
        }

        fn directives_builtins_and_control_are_colored() {
            ":- module(lists, [append/3])." => [Keyword(":-"), Builtin("module"), Operator("/"), Number("3")],
            r#"    ( X > 0 -> format("~w~n", [X]) ; true ), !."# => [
                Operator(">"), Number("0"), Keyword("->"), Builtin("format"), String(r#""~w~n""#), Keyword(";"),
                Keyword("true"), Keyword("!"),
            ],
            r"    \+ member(X, L)" => [Keyword(r"\+"), Builtin("member")],
            "    N1 is N - 1" => [Operator("is"), Operator("-"), Number("1")],
            "greeting --> [hello], name." => [Defined("greeting"), Keyword("-->")],
        }

        fn comments_quoted_atoms_and_char_codes_are_colored() {
            "foo. % a note" => [Defined("foo"), Comment("% a note")],
            "  X = 'hello world'" => [Operator("="), String("'hello world'")],
            "  X = 'it''s'" => [Operator("="), String("'it''s'")],
            ":- dynamic item/4." => [Keyword(":-"), Builtin("dynamic"), Operator("/"), Number("4")],
            r"  X = 0'a, Y = 0' , Z = 0'\n, W = 0'''" => [
                Operator("="), Number("0'a"), Operator("="), Number("0' "), Operator("="), Number(r"0'\n"),
                Operator("="), Number("0'''"),
            ],
            "  X = 3.14, Y = 3." => [Operator("="), Number("3.14"), Operator("="), Number("3")],
        }

        fn a_block_comment_and_a_quoted_atom_carry_across_lines() {
            "foo. /* a" => ([Defined("foo"), Comment("/* a")], Block { depth: 1, doc: false }),
            "b */ bar." => [Comment("b */")],
            "  X = \"two" => ([Operator("="), String("\"two")], Quoted { quote: b'"' }),
            "lines\"." => [String("lines\"")],
        }

        fn a_comment_inside_symbols_still_opens() {
            "  X =/* c */ 1" => [Operator("="), Comment("/* c */"), Number("1")],
        }
    }
}
