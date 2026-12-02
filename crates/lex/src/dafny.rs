use crate::clike::{Byte, CLike, Pending, Syntax};
use crate::{After, Carried, Fraction, Lexer, Token, name_start};

#[derive(Default)]
pub(crate) struct Dafny {
    pending: Pending,
}

impl CLike<'_> for Dafny {
    const SYNTAX: Syntax<'static> = Syntax {
        nests: true,
        fraction: Fraction::BeforeDigit,
        // A real such as `0.5` always has a digit before its dot, so a `.` before a digit selects a tuple's part.
        leading_dot: false,
        extra: b"@{.",
        ..Syntax::C
    };

    fn extra(&mut self, lexer: &mut Lexer<'_>, b: u8, from: usize) -> Byte {
        match (b, lexer.peek(1)) {
            (b'@', Some(b'"')) => {
                lexer.at += 2;
                if let Some(left) = self.string(lexer, from, b'@') {
                    return Byte::Open(left);
                }
            }
            (b'@', Some(next)) if name_start(next) => {
                lexer.at += 1;
                lexer.word_bytes();
                lexer.push(from, Token::Decorator);
            }
            // An attribute such as `{:opaque}` colors its name, while its arguments are read as code.
            (b'{', Some(b':')) => {
                lexer.at += 2;
                lexer.word_bytes();
                lexer.push(from, Token::Decorator);
            }
            // The part of a tuple, as in `t.0`, is not a number, while the end of a range such as `1..5` is.
            (b'.', Some(next))
                if next.is_ascii_digit() && lexer.text.get(from.wrapping_sub(1)) != Some(&b'.') =>
            {
                lexer.at += 1;
                lexer.word_bytes();
            }
            _ => return Byte::Shared,
        }
        Byte::Read
    }

    fn name(&mut self, lexer: &mut Lexer<'_>, from: usize) -> Option<Carried> {
        let was = self.pending.at(lexer, from);
        lexer.dafny_name(was == After::Module);
        let word = lexer.text.get(from..lexer.at).unwrap_or_default();
        let known = token(word);
        let token = known.or(match was {
            After::Function => Some(Token::Function),
            After::Type => Some(Token::Class),
            After::Module => Some(Token::Module),
            _ if lexer.peek(0) == Some(b'(') => Some(Token::Function),
            _ => None,
        });
        let after = match word {
            // A modifier such as `ghost`, or `method` in `function method`, keeps the effect of the word before.
            _ if known == Some(Token::Keyword) && was != After::Nothing && modifier(word) => was,
            b"method" | b"function" | b"predicate" | b"lemma" | b"constructor" | b"iterator"
            | b"colemma" | b"copredicate" => After::Function,
            b"class" | b"trait" | b"datatype" | b"codatatype" | b"type" | b"newtype"
            | b"extends" => After::Type,
            b"module" | b"import" | b"refines" => After::Module,
            _ => After::Nothing,
        };
        self.pending = Pending { after, end: lexer.at };
        if let Some(token) = token {
            lexer.push(from, token);
        }
        None
    }

    /// A verbatim string, whose quote is `@`, doubles its quotes and may span lines, while a plain one ends with its line.
    fn string(&mut self, lexer: &mut Lexer<'_>, from: usize, quote: u8) -> Option<Carried> {
        if quote != b'@' {
            lexer.line_string(from, quote);
            return None;
        }
        let closed = lexer.doubled(b'"', false);
        lexer.push(from, Token::String);
        (!closed).then_some(Carried::Quoted { quote })
    }
}

impl Lexer<'_> {
    /// Reads the name at the cursor with its `'` and `?`, and its dotted parts where `qualified`, as in `Std.Wrappers`.
    fn dafny_name(&mut self, qualified: bool) {
        loop {
            self.at += self.text[self.at..].iter().take_while(|&&b| name_rest(b)).count();
            if qualified && self.peek(0) == Some(b'.') && self.peek(1).is_some_and(name_start) {
                self.at += 1;
            } else {
                break;
            }
        }
    }
}

fn name_rest(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'\'' | b'?') || b >= 0x80
}

/// Whether `word` is a keyword that may stand between a declaration's keyword and its name, or before the keyword.
fn modifier(word: &[u8]) -> bool {
    words! {word; b"method" b"opened" b"ghost" b"static" b"twostate" b"least" b"greatest" b"abstract" b"opaque"}
}

/// Classifies a keyword, a literal constant, a built-in kind or a built-in function of specifications.
fn token(word: &[u8]) -> Option<Token> {
    // A kind such as `array2?` or `bv32` is built in for every count of dimensions or bits, and `object?` may be null.
    let kind = word.strip_suffix(b"?").unwrap_or(word);
    let digits = |rest: &[u8]| rest.iter().all(u8::is_ascii_digit);
    let array = kind.strip_prefix(b"array").is_some_and(digits);
    let bits = kind.strip_prefix(b"bv").is_some_and(|rest| !rest.is_empty() && digits(rest));
    if array || bits || kind == b"object" {
        return Some(Token::Type);
    }
    words! {word;
        Keyword: b"abstract" b"as" b"assert" b"assume" b"break" b"by" b"calc" b"case" b"class" b"codatatype"
            b"colemma" b"const" b"constructor" b"continue" b"copredicate" b"datatype" b"decreases" b"else"
            b"ensures" b"exists" b"expect" b"export" b"extends" b"forall" b"function" b"ghost" b"greatest" b"if"
            b"import" b"in" b"include" b"inductive" b"invariant" b"is" b"iterator" b"label" b"least" b"lemma"
            b"match" b"method" b"modifies" b"modify" b"module" b"nameonly" b"new" b"newtype" b"opaque" b"opened"
            b"older" b"predicate" b"print" b"provides" b"reads" b"refines" b"requires" b"return" b"returns"
            b"reveal" b"reveals" b"static" b"then" b"trait" b"twostate" b"type" b"var" b"while" b"witness"
            b"yield" b"yields" b"true" b"false" b"null";
        Builtin: b"this" b"old" b"fresh" b"unchanged" b"allocated";
        Type: b"bool" b"char" b"int" b"nat" b"real" b"string" b"ORDINAL" b"seq" b"set" b"iset" b"multiset"
            b"map" b"imap";
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::cases;

    cases! {
        #![lang(Dafny)]

        fn a_method_colors_its_name_kinds_and_clauses() {
            "method Max(a: int, b: int) returns (m: int) requires a >= 0 ensures m >= a {" => [
                Keyword("method"), Function("Max"), Type("int"), Type("int"), Keyword("returns"), Type("int"),
                Keyword("requires"), Number("0"), Keyword("ensures"),
            ],
            "ghost function method Sum(s: seq<nat>): nat" => [
                Keyword("ghost"), Keyword("function"), Keyword("method"), Function("Sum"), Type("seq"), Type("nat"),
                Type("nat"),
            ],
            "twostate lemma L() { assert old(x) == x; }" => [
                Keyword("twostate"), Keyword("lemma"), Function("L"), Keyword("assert"), Builtin("old"),
            ],
        }

        fn a_type_declaration_colors_the_name_that_it_defines() {
            "datatype List<T> = Nil | Cons(head: T, tail: List<T>)" => [
                Keyword("datatype"), Class("List"), Function("Cons"),
            ],
            "class Node extends Shape {" => [Keyword("class"), Class("Node"), Keyword("extends"), Class("Shape")],
            "var n: Node? := null; var a: array2?<bv32>;" => [
                Keyword("var"), Keyword("null"), Keyword("var"), Type("array2?"), Type("bv32"),
            ],
        }

        fn a_module_and_an_import_color_their_dotted_names() {
            "module Std.Collections {" => [Keyword("module"), Module("Std.Collections")],
            "import opened Std.Wrappers" => [Keyword("import"), Keyword("opened"), Module("Std.Wrappers")],
            "include \"lib.dfy\"" => [Keyword("include"), String("\"lib.dfy\"")],
        }

        fn primes_and_question_marks_are_part_of_a_name() {
            "x' := if t.Cons? then 'a' else '\\''" => [
                Keyword("if"), Keyword("then"), String("'a'"), Keyword("else"), String("'\\''"),
            ],
        }

        fn an_attribute_colors_its_name_and_reads_its_arguments_as_code() {
            "function {:opaque} F(): int" => [Keyword("function"), Decorator("{:opaque"), Function("F"), Type("int")],
            "assert {:split_here} true;" => [Keyword("assert"), Decorator("{:split_here"), Keyword("true")],
            "@IsolateAssertions method M()" => [Decorator("@IsolateAssertions"), Keyword("method"), Function("M")],
        }

        fn numbers_are_whole_and_a_tuple_part_is_not_a_number() {
            "1_000 0xFF_FF 3.14 t.0 1..5" => [
                Number("1_000"), Number("0xFF_FF"), Number("3.14"), Number("1"), Number("5"),
            ],
        }

        fn comments_nest_and_a_verbatim_string_spans_lines() {
            "/* a /* b */ c */ var" => [Comment("/* a /* b */ c */"), Keyword("var")],
            "x // note" => [Comment("// note")],
            "var s := @\"say \"\"hi" => ([Keyword("var"), String("@\"say \"\"hi")], Quoted { quote: b'@' }),
            "there\"; print s;" => [String("there\""), Keyword("print")],
        }
    }
}
