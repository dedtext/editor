use super::*;
use crate::tests::cases;

cases! {
    #![lang(Scheme)]

    fn the_head_of_a_list_is_a_keyword_a_builtin_or_a_call() {
        "(if (null? xs) (car ys) (frob 1))" => [Keyword("if"), Builtin("null?"), Builtin("car"), Number("1")],
        #[lang(Clojure)] "(when-let [x (get m :k)] (+ x 1))" => [
            Keyword("when-let"), Builtin("get"), String(":k"), Operator("+"), Number("1"),
        ],
        #[lang(CommonLisp)] "(LET ((x 1)) (Mapcar #'1+ x))" => [
            Keyword("LET"), Number("1"), Builtin("Mapcar"), Function("1+"),
        ],
    }

    fn a_definition_colors_the_name_that_it_defines() {
        "(define x 1)" => [Keyword("define"), Defined("x"), Number("1")],
        "(define (f x) x)" => [Keyword("define"), Function("f")],
        #[lang(Racket)] "(define/contract (f x)" => [Keyword("define/contract"), Function("f")],
        "(struct item (name))" => [Keyword("struct"), Class("item")],
        #[lang(CommonLisp)] "(defun f (x) x)" => [Keyword("defun"), Function("f")],
        "(defvar *x* 1)" => [Keyword("defvar"), Defined("*x*"), Number("1")],
        "(defpackage #:inventory" => [Keyword("defpackage"), String("#:inventory")],
        #[lang(Clojure)] "(defn- ^:private f [x] x)" => [Keyword("defn-"), Decorator("^:private"), Function("f")],
        "(ns app.core" => [Keyword("ns"), Module("app.core")],
        "(defrecord Item [a])" => [Keyword("defrecord"), Class("Item")],
    }

    fn a_quoted_list_or_a_vector_holds_data_rather_than_calls() {
        "'(a (b c))" => [],
        "'(a) (car b)" => [Builtin("car")],
        "#(a b)" => [],
        #[lang(Racket)] "#hash((a . 1))" => [Decorator("#hash"), Number("1")],
        #[lang(Clojure)] "[a b] {:a b} #{c}" => [String(":a")],
        "#(* % 2)" => [Operator("*"), Number("2")],
    }

    fn a_quoted_symbol_and_a_keyword_are_strings() {
        "(list 'a 'b)" => [Builtin("list"), String("'a"), String("'b")],
        #[lang(Racket)] "(f #:key 1)" => [String("#:key"), Number("1")],
        #[lang(Clojure)] "{::local x}" => [String("::local")],
        "(f x')" => [Function("f")],
    }

    fn literal_constants_are_keywords() {
        "#t #f #true" => [Keyword("#t"), Keyword("#f"), Keyword("#true")],
        #[lang(CommonLisp)] "t NIL &optional" => [Keyword("t"), Keyword("NIL"), Keyword("&optional")],
        #[lang(Clojure)] "true nil &" => [Keyword("true"), Keyword("nil"), Keyword("&")],
        #[lang(Racket)] "[else 1]" => [Keyword("else"), Number("1")],
    }

    fn chars_and_numbers_are_read_whole() {
        r"#\a #\space #\( #\x41 #xFF #e1.5 -3/4 .5" => [
            String(r"#\a"), String(r"#\space"), String(r"#\("), String(r"#\x41"), Number("#xFF"), Number("#e1.5"),
            Number("-3/4"), Number(".5"),
        ],
        #[lang(Clojure)] r"\a \newline \( 2r101 1.5M ##Inf" => [
            String(r"\a"), String(r"\newline"), String(r"\("), Number("2r101"), Number("1.5M"), Number("##Inf"),
        ],
        #[lang(Scheme)] "(- x)" => [Operator("-")],
    }

    fn a_call_is_colored_only_in_clojure() {
        "(let ((x 1)) (frob x))" => [Keyword("let"), Number("1")],
        #[lang(Clojure)] "(let [x 1] (frob x))" => [Keyword("let"), Number("1"), Function("frob")],
    }

    fn a_block_comment_nests_across_lines() {
        "x #| a #| b |# c" => ([Comment("#| a #| b |# c")], Lisp(State::Block { depth: 1 })),
        "|# 1" => [Comment("|#"), Number("1")],
    }

    fn a_commented_datum_is_a_comment_through_its_closing_bracket() {
        "(a #;(b (c)) d)" => [Comment("#;(b (c))")],
        #[lang(Clojure)] "#_ x y" => [Comment("#_ x")],
        #[lang(Racket)] "#;(define (f)" => ([Comment("#;(define (f)")], Lisp(State::Datum { depth: 1 })),
        r#"  ")" 1) 2"# => [Comment(r#"  ")" 1)"#), Number("2")],
    }

    #[lang(CommonLisp)]
    fn a_string_spans_lines() {
        r#"(print "a \" b"# => ([Builtin("print"), String(r#""a \" b"#)], Lisp(State::Quoted)),
        "c\")" => [String("c\"")],
        #[lang(Clojure)] r#"#"a\d+""# => [String(r#"#"a\d+""#)],
    }

    #[lang(CommonLisp)]
    fn a_reader_conditional_and_a_feature_expression_are_decorators() {
        "#+sbcl (car)" => [Decorator("#+sbcl"), Builtin("car")],
        #[lang(Clojure)] "#?(:clj 1)" => [Decorator("#?"), String(":clj"), Number("1")],
        r#"#inst "2024""# => [Decorator("#inst"), String(r#""2024""#)],
    }

    #[lang(Racket)]
    fn racket_names_its_language_on_its_first_line() {
        "#lang racket/base" => [Keyword("#lang"), Module("racket/base")],
        #[lang(Scheme)] "#!r6rs" => [Comment("#!r6rs")],
        "!#" => [Comment("!#")],
    }
}
