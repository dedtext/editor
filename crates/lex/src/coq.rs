use crate::clike::{Byte, CLike, Syntax};
use crate::{After, Carried, Lexer, Token, name_start};

/// Classifies a word by its text and tells how the word colors the names that follow.
fn word_token(word: &[u8]) -> Option<(Token, After)> {
    #[rustfmt::skip]
    let token = match word {
        b"Definition" | b"Fixpoint" | b"CoFixpoint" | b"Theorem" | b"Lemma" | b"Corollary"
        | b"Proposition" | b"Fact" | b"Remark" | b"Example" | b"Axiom" | b"Conjecture"
        | b"Parameter" | b"Parameters" | b"Hypothesis" | b"Hypotheses" | b"Variable"
        | b"Variables" | b"Let" | b"Instance" | b"Program" | b"Ltac" | b"Ltac2" | b"Notation"
        | b"Abbreviation" | b"Function" | b"Equations" | b"Goal" | b"Scheme" | b"Coercion"
        | b"Canonical" => (Token::Keyword, After::Function),
        b"Inductive" | b"CoInductive" | b"Variant" | b"Record" | b"Structure" | b"Class" => {
            (Token::Keyword, After::Type)
        }
        b"Require" | b"Import" | b"Export" | b"From" | b"Module" | b"Section" | b"End"
        | b"Include" | b"Open" | b"Close" => (Token::Keyword, After::Modules),
        b"Proof" | b"Qed" | b"Defined" | b"Admitted" | b"Abort" | b"Save" | b"Context"
        | b"Existing" | b"Arguments" | b"Implicit" | b"Type" | b"Prop" | b"SProp" | b"Set"
        | b"Unset" | b"Local" | b"Global" | b"Hint" | b"Resolve" | b"Rewrite" | b"Unfold"
        | b"Constructors" | b"Extern" | b"Opaque" | b"Transparent" | b"Check" | b"Compute"
        | b"Eval" | b"Print" | b"Search" | b"About" | b"Locate" | b"Infix" | b"Reserved"
        | b"Declare" | b"Scope" | b"Delimit" | b"Bind" | b"Tactic" | b"Obligation"
        | b"Obligations" | b"Next" | b"Solve" | b"Generalizable" | b"Universe" | b"Polymorphic"
        | b"Monomorphic" | b"Cumulative" | b"Strategy" | b"Create" | b"HintDb"
        | b"fun" | b"forall" | b"exists" | b"exists2" | b"let" | b"in" | b"match" | b"with"
        | b"end" | b"if" | b"then" | b"else" | b"return" | b"as" | b"fix" | b"cofix"
        | b"struct" | b"where" | b"for" | b"using" | b"at" => {
            (Token::Keyword, After::Nothing)
        }
        b"intro" | b"intros" | b"apply" | b"eapply" | b"exact" | b"eexact" | b"refine"
        | b"rewrite" | b"erewrite" | b"simpl" | b"cbn" | b"cbv" | b"compute" | b"red"
        | b"hnf" | b"unfold" | b"fold" | b"change" | b"reflexivity" | b"symmetry"
        | b"transitivity" | b"induction" | b"destruct" | b"case" | b"elim" | b"inversion"
        | b"inversion_clear" | b"injection" | b"discriminate" | b"congruence" | b"subst"
        | b"auto" | b"eauto" | b"trivial" | b"easy" | b"now" | b"assumption" | b"eassumption"
        | b"constructor" | b"econstructor" | b"split" | b"left" | b"right" | b"exfalso"
        | b"contradiction" | b"contradict" | b"absurd" | b"lia" | b"lra" | b"nia" | b"nra"
        | b"omega" | b"ring" | b"field" | b"tauto" | b"intuition" | b"firstorder"
        | b"f_equal" | b"specialize" | b"generalize" | b"revert" | b"clear" | b"rename"
        | b"remember" | b"pose" | b"set" | b"assert" | b"enough" | b"cut" | b"replace"
        | b"unshelve" | b"admit" | b"repeat" | b"try" | b"do" | b"progress" | b"first"
        | b"solve" | b"idtac" | b"fail" | b"by" | b"move" | b"have" | b"suff" | b"wlog"
        | b"case_eq" | b"dependent" | b"decide" | b"exists_intro" | b"eexists" | b"lazy"
        | b"vm_compute" | b"native_compute" | b"setoid_rewrite" | b"autorewrite" | b"all"
        | b"pattern" | b"instantiate" | b"evar" | b"shelve" => (Token::Builtin, After::Nothing),
        b"true" | b"false" | b"tt" | b"None" | b"nil" => (Token::Keyword, After::Nothing),
        b"Some" | b"cons" => (Token::Number, After::Nothing),
        b"nat" | b"bool" | b"list" | b"option" | b"unit" | b"Z" | b"positive" | b"string"
        | b"ascii" | b"True" | b"False" => (Token::Type, After::Nothing),
        _ => return None,
    };
    Some(token)
}

fn name_rest(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'\'' || b >= 0x80
}

#[derive(Default)]
pub(crate) struct Coq {
    /// The coloring that the sentence being read gives its names.
    after: After,
}

impl CLike<'_> for Coq {
    const SYNTAX: Syntax<'static> = Syntax {
        line: b"",
        block: [b"(*", b"*)"],
        nests: true,
        quotes: b"\"",
        leading_dot: false,
        extra: b"#.",
        ..Syntax::C
    };

    fn extra(&mut self, lexer: &mut Lexer<'_>, b: u8, from: usize) -> Byte {
        match b {
            b'#' if lexer.peek(1) == Some(b'[') => {
                lexer.closes(from, b"]", Token::Decorator);
            }
            // The end of a sentence.
            b'.' if matches!(lexer.peek(1), None | Some(b' ' | b'\t' | b'\r')) => {
                self.after = After::Nothing;
                lexer.at += 1;
            }
            _ => return Byte::Shared,
        }
        Byte::Read
    }

    fn name(&mut self, lexer: &mut Lexer<'_>, from: usize) -> Option<Carried> {
        self.after = lexer.coq_word(from, self.after);
        None
    }

    /// A doubled quote stands for one, and a string may span lines.
    fn string(&mut self, lexer: &mut Lexer<'_>, from: usize, quote: u8) -> Option<Carried> {
        let closed = lexer.doubled(quote, false);
        lexer.push(from, Token::String);
        (!closed).then_some(Carried::Quoted { quote })
    }

    /// Whether a `(**` opens a doc comment rather than the empty comment `(**)`.
    fn doc(lexer: &Lexer<'_>) -> bool {
        lexer.peek(2) == Some(b'*') && lexer.peek(3) != Some(b')')
    }
}

impl Lexer<'_> {
    /// Reads the name at `from` with its dotted parts, colors the name, and returns how it colors the next names.
    fn coq_word(&mut self, from: usize, after: After) -> After {
        loop {
            while self.peek(0).is_some_and(name_rest) {
                self.step();
            }
            // A `.` before a name joins a qualified name, while one before a space ends the sentence.
            if self.peek(0) == Some(b'.') && self.peek(1).is_some_and(name_start) {
                self.at += 1;
            } else {
                break;
            }
        }
        let word = self.text.get(from..self.at).unwrap_or_default();
        if let Some((token, next)) = word_token(word) {
            self.push(from, token);
            // A command after `Local` or `Program`, or `Import` after `Require`, keeps the effect of the word before.
            return if next == After::Nothing && token == Token::Keyword && after != After::Nothing {
                after
            } else {
                next
            };
        }
        match after {
            After::Function => self.push(from, Token::Function),
            After::Type => self.push(from, Token::Class),
            After::Modules => {
                self.push(from, Token::Module);
                return after;
            }
            _ => {}
        }
        After::Nothing
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::cases;

    cases! {
        #![lang(Coq)]

        fn a_definition_colors_its_name_kinds_and_keywords() {
            "Fixpoint sum (l : list nat) : nat := match l with | [] => 0 end." => [
                Keyword("Fixpoint"), Function("sum"), Type("list"), Type("nat"), Type("nat"), Keyword("match"),
                Keyword("with"), Number("0"), Keyword("end"),
            ],
            "Inductive sorted : list nat -> Prop :=" => [
                Keyword("Inductive"), Class("sorted"), Type("list"), Type("nat"), Keyword("Prop"),
            ],
            "Local Definition x := true." => [Keyword("Local"), Keyword("Definition"), Function("x"), Keyword("true")],
        }

        fn tactics_are_builtins_and_a_sentence_ends_at_its_dot() {
            "Proof. intros l1 l2. rewrite IH. lia. Qed." => [
                Keyword("Proof"), Builtin("intros"), Builtin("rewrite"), Builtin("lia"), Keyword("Qed"),
            ],
        }

        fn imports_color_their_modules_and_qualified_names_are_whole() {
            "From Coq Require Import List Coq.Sorting.Permutation." => [
                Keyword("From"), Module("Coq"), Keyword("Require"), Keyword("Import"), Module("List"),
                Module("Coq.Sorting.Permutation"),
            ],
            "Nat.leb_spec x' y" => [],
        }

        fn comments_nest_and_a_double_star_opens_a_doc_comment() {
            "(* a (* b *) c *) x" => [Comment("(* a (* b *) c *)")],
            "(** * Title *)" => [Docstring("(** * Title *)")],
            "(**) Qed." => [Comment("(**)"), Keyword("Qed")],
            "(** open (* inner" => ([Docstring("(** open (* inner")], Block { depth: 2, doc: true }),
            "*) still *) Qed." => [Docstring("*) still *)"), Keyword("Qed")],
        }

        fn a_string_doubles_its_quotes_and_spans_lines() {
            r#"Definition g := "say ""hi""."."# => [Keyword("Definition"), Function("g"), String(r#""say ""hi"".""#)],
            "Definition s := \"one" => (
                [Keyword("Definition"), Function("s"), String("\"one")],
                Quoted { quote: b'"' },
            ),
            "two\". Qed." => [String("two\""), Keyword("Qed")],
        }

        fn an_attribute_is_a_decorator() {
            "#[local] Hint Constructors sorted : core." => [
                Decorator("#[local]"), Keyword("Hint"), Keyword("Constructors"),
            ],
        }
    }
}
