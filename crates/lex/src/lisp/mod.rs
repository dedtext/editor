//! Scheme, Racket, Common Lisp and Clojure.

use std::borrow::Cow;

use crate::{Carried, Lexer, Token};

/// The Lisp of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dialect {
    Scheme,
    Racket,
    CommonLisp,
    Clojure,
}

/// The state that a line of a Lisp carries into the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// A string in double quotes.
    Quoted,
    /// A `#| |#` block comment inside `depth` openings.
    Block { depth: u32 },
    /// A datum that `#;` or `#_` comments out, inside `depth` brackets.
    Datum { depth: u32 },
}

/// The coloring that the symbol just read gives the symbols after it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum After {
    Nothing,
    /// The next symbol after a form that defines is the name that it defines.
    ///
    /// A list before the name is passed into where `opens`, so that `f` in `(define (f x) ...)` is the function.
    Name {
        token: Token,
        opens: bool,
    },
}

impl Dialect {
    /// Whether `b` ends a symbol, as whitespace, a bracket, a string or a comment does.
    fn delimits(self, b: u8) -> bool {
        match b {
            b' ' | b'\t' | b'\r' | b'(' | b')' | b'[' | b']' | b'{' | b'}' | b'"' | b';' => true,
            // Clojure reads a comma as whitespace, and allows a quote inside a symbol, as in `x'`.
            b',' => true,
            b'\'' | b'`' => self != Dialect::Clojure,
            _ => false,
        }
    }

    /// Classifies a symbol that stands on its own by its text.
    fn literal(self, word: &str) -> Option<Token> {
        let token = match self {
            Dialect::CommonLisp if word.eq_ignore_ascii_case("t") => Token::Keyword,
            Dialect::CommonLisp if word.eq_ignore_ascii_case("nil") => Token::Keyword,
            Dialect::CommonLisp if word.starts_with('&') => Token::Keyword,
            Dialect::Clojure if matches!(word, "true" | "false" | "nil" | "&") => Token::Keyword,
            Dialect::Scheme | Dialect::Racket if matches!(word, "else" | "=>") => Token::Keyword,
            _ => return None,
        };
        Some(token)
    }

    /// Classifies a symbol at the head of a list, and tells how the symbol colors the symbols that follow.
    fn head(self, word: &str) -> (Option<Token>, After) {
        // Common Lisp reads a symbol in any case, and one of its own package may be written as `cl:defun`.
        let lower = match self {
            Dialect::CommonLisp if word.bytes().any(|b| b.is_ascii_uppercase()) => {
                Cow::Owned(word.to_ascii_lowercase())
            }
            _ => Cow::Borrowed(word),
        };
        let word = match self {
            Dialect::CommonLisp => lower.strip_prefix("cl:").unwrap_or(&lower),
            _ => &lower,
        };
        if let Some(token) = self.defines(word) {
            let opens =
                matches!(self, Dialect::Scheme | Dialect::Racket) && token == Token::Defined;
            return (Some(Token::Keyword), After::Name { token, opens });
        }
        let token = if matches!(word, "+" | "-" | "*" | "/" | "=" | "<" | ">" | "<=" | ">=") {
            Some(Token::Operator)
        } else {
            self.token(word).or((self == Dialect::Clojure).then_some(Token::Function))
        };
        (token, After::Nothing)
    }

    /// Classifies the name that the form `word` defines.
    fn defines(self, word: &str) -> Option<Token> {
        let token = match self {
            Dialect::Scheme | Dialect::Racket => match word {
                "define-record-type" | "struct" | "define-struct" | "define-class" => Token::Class,
                "define-library" | "define-module" | "module" | "module+" | "module*" => {
                    Token::Module
                }
                "define-syntax"
                | "define-syntax-rule"
                | "define-macro"
                | "define-syntax-parser" => Token::Function,
                _ if word.starts_with("define") => Token::Defined,
                _ => return None,
            },
            Dialect::CommonLisp => match word {
                "defun"
                | "defmacro"
                | "defgeneric"
                | "defmethod"
                | "define-compiler-macro"
                | "define-modify-macro"
                | "defsetf" => Token::Function,
                "defclass" | "defstruct" | "deftype" | "define-condition" => Token::Class,
                "defpackage" | "in-package" | "defsystem" | "asdf:defsystem" => Token::Module,
                _ if word.starts_with("def") => Token::Defined,
                _ => return None,
            },
            Dialect::Clojure => match word {
                "def" | "defonce" => Token::Defined,
                "defrecord" | "deftype" | "defprotocol" | "definterface" | "defstruct" => {
                    Token::Class
                }
                "ns" => Token::Module,
                // Any other form that starts with `def`, such as `defn`, `defmacro` or `deftest`, names a function.
                _ if word.starts_with("def") => Token::Function,
                _ => return None,
            },
        };
        Some(token)
    }

    /// Classifies a special form or a standard macro, or a common procedure of the language's standard library.
    fn token(self, word: &str) -> Option<Token> {
        match self {
            Dialect::Scheme | Dialect::Racket => words! {word;
                Keyword: "lambda" "λ" "let" "let*" "letrec" "letrec*" "let-values" "let*-values" "let-syntax"
                    "letrec-syntax" "if" "cond" "case" "when" "unless" "else" "=>" "and" "or" "begin" "do" "set!"
                    "quote" "quasiquote" "unquote" "unquote-splicing" "delay" "delay-force" "parameterize" "guard"
                    "syntax-rules" "syntax-case" "with-syntax" "identifier-syntax" "case-lambda" "import" "export"
                    "library" "include" "cond-expand" "assert" "receive" "require" "provide" "match" "match*"
                    "match-define" "match-lambda" "match-let" "with-handlers" "only-in" "except-in" "prefix-in"
                    "rename-in" "all-defined-out" "contract-out" "for-syntax" "submod" "for" "for*" "class" "class*"
                    "interface" "syntax-parse" "quasisyntax" "unsyntax" "syntax" "let-loop" "named-lambda" "fluid-let";
                Builtin: "car" "cdr" "cons" "list" "append" "apply" "map" "for-each" "filter" "reduce" "fold-left"
                    "fold-right" "foldl" "foldr" "length" "reverse" "list-ref" "member" "memq" "assoc" "assq" "assv"
                    "vector" "vector-ref" "vector-set!" "make-vector" "vector-length" "string-append" "substring"
                    "string-length" "string-ref" "number->string" "string->number" "symbol->string" "string->symbol"
                    "display" "displayln" "newline" "write" "error" "raise" "not" "eq?" "eqv?" "equal?" "null?" "pair?"
                    "list?" "number?" "string?" "symbol?" "procedure?" "zero?" "positive?" "negative?" "even?" "odd?"
                    "abs" "min" "max" "quotient" "remainder" "modulo" "floor" "ceiling" "round" "truncate" "sqrt" "expt"
                    "exp" "log" "call-with-current-continuation" "call/cc" "values" "call-with-values" "dynamic-wind"
                    "force" "eval" "caar" "cadr" "cdar" "cddr" "caddr" "hash-ref" "hash-set!" "make-hash" "printf"
                    "format" "void" "exit" "first" "rest" "second" "third" "empty?" "add1" "sub1" "string-join"
                    "list->string" "string->list" "vector->list" "list->vector" "char->integer" "integer->char" "read"
                    "read-line";
            }
            .or((word.starts_with("for/") || word.starts_with("for*/")).then_some(Token::Keyword)),
            Dialect::CommonLisp => words! {word;
                Keyword: "lambda" "let" "let*" "flet" "labels" "macrolet" "symbol-macrolet" "if" "when" "unless" "cond"
                    "case" "ecase" "ccase" "typecase" "etypecase" "ctypecase" "and" "or" "progn" "prog1" "prog2" "block"
                    "return" "return-from" "tagbody" "go" "loop" "do" "do*" "dolist" "dotimes" "setf" "setq" "psetf"
                    "psetq" "incf" "decf" "push" "pop" "quote" "function" "multiple-value-bind" "destructuring-bind"
                    "handler-case" "handler-bind" "restart-case" "unwind-protect" "catch" "throw" "declare" "declaim"
                    "the" "eval-when" "locally" "with-open-file" "with-slots" "with-accessors" "ignore-errors" "assert"
                    "check-type" "load-time-value" "multiple-value-prog1" "with-output-to-string"
                    "with-input-from-string" "with-standard-io-syntax";
                Builtin: "car" "cdr" "cons" "list" "list*" "append" "apply" "funcall" "mapcar" "mapc" "mapcan" "maphash"
                    "reduce" "remove" "remove-if" "remove-if-not" "find" "find-if" "position" "member" "assoc" "length"
                    "reverse" "nreverse" "sort" "nth" "nthcdr" "first" "second" "third" "rest" "last" "butlast" "format"
                    "print" "princ" "prin1" "terpri" "write" "error" "signal" "warn" "not" "null" "eq" "eql" "equal"
                    "equalp" "atom" "listp" "consp" "numberp" "stringp" "symbolp" "functionp" "zerop" "plusp" "minusp"
                    "evenp" "oddp" "abs" "min" "max" "floor" "ceiling" "round" "truncate" "mod" "rem" "sqrt" "expt"
                    "exp" "log" "gethash" "make-hash-table" "make-instance" "make-array" "aref" "vector" "concatenate"
                    "subseq" "string=" "string-upcase" "string-downcase" "intern" "symbol-name" "coerce" "values"
                    "identity" "complement" "constantly" "1+" "1-";
            },
            Dialect::Clojure => words! {word;
                Keyword: "fn" "fn*" "let" "letfn" "loop" "recur" "if" "if-not" "if-let" "if-some" "when" "when-not"
                    "when-let" "when-some" "when-first" "cond" "condp" "cond->" "cond->>" "case" "do" "doseq" "dotimes"
                    "doto" "for" "quote" "var" "throw" "try" "catch" "finally" "new" "set!" "->" "->>" "some->"
                    "some->>" "as->" "binding" "with-open" "delay" "lazy-seq" "and" "or" "reify" "proxy" "extend-type"
                    "extend-protocol" "comment" "declare" "require" "import" "use" "monitor-enter" "monitor-exit"
                    "locking" "future" "while" "assert";
                Builtin: "str" "println" "print" "prn" "pr" "format" "first" "rest" "next" "cons" "conj" "assoc"
                    "assoc-in" "dissoc" "get" "get-in" "update" "update-in" "merge" "keys" "vals" "map" "mapv" "filter"
                    "filterv" "remove" "reduce" "into" "vec" "vector" "list" "hash-map" "hash-set" "set" "seq" "count"
                    "nth" "take" "drop" "take-while" "drop-while" "partition" "group-by" "sort" "sort-by" "distinct"
                    "concat" "apply" "partial" "comp" "identity" "inc" "dec" "range" "repeat" "iterate" "atom" "swap!"
                    "reset!" "deref" "nil?" "some?" "empty?" "not=" "not" "some" "every?" "contains?" "keyword" "symbol"
                    "name" "namespace" "ex-info" "slurp" "spit" "max" "min" "mod" "quot" "rem" "zero?" "pos?" "neg?"
                    "even?" "odd?";
            },
        }
    }
}

impl<'t> Lexer<'t> {
    pub(crate) fn lisp(&mut self, dialect: Dialect, carried: Carried) -> Carried {
        match carried {
            Carried::Lisp(State::Quoted) => {
                let closed = self.string(b"\"", true);
                self.push(0, Token::String);
                if !closed {
                    return carried;
                }
            }
            Carried::Lisp(State::Block { depth }) => {
                let depth = self.nested(0, b"#|", b"|#", depth, Token::Comment);
                if depth > 0 {
                    return Carried::Lisp(State::Block { depth });
                }
            }
            Carried::Lisp(State::Datum { depth }) => {
                let depth = self.lisp_datum(0, dialect, depth);
                if depth > 0 {
                    return Carried::Lisp(State::Datum { depth });
                }
            }
            // Guile ends the comment that its shebang opens with a line of `!#`.
            Carried::Code if dialect == Dialect::Scheme && self.text.starts_with(b"!#") => {
                self.color_rest(0, Token::Comment);
                return Carried::Code;
            }
            _ => {}
        }
        // Whether the next symbol heads a list that is a call, and the depth of a quoted list on this line.
        let (mut head, mut quoted, mut depth) = (false, None::<u32>, 0u32);
        let mut after = After::Nothing;
        // Whether the next bracket opens data, such as a quoted list or a vector, rather than a call.
        let mut data = false;
        while let Some(b) = self.peek(0) {
            let from = self.at;
            match b {
                b' ' | b'\t' | b'\r' | b',' if b != b',' || dialect == Dialect::Clojure => {
                    self.at += 1;
                    continue;
                }
                b';' => {
                    self.color_rest(from, Token::Comment);
                    continue;
                }
                b'"' => {
                    self.at += 1;
                    let closed = self.string(b"\"", true);
                    self.push(from, Token::String);
                    if !closed {
                        return Carried::Lisp(State::Quoted);
                    }
                }
                b'(' | b'[' | b'{' => {
                    self.at += 1;
                    depth += 1;
                    if data && quoted.is_none() {
                        quoted = Some(depth);
                    }
                    head = b == b'(' && quoted.is_none() && !data;
                    data = false;
                    // A name after a list, as in Scheme's `(define (f x))`, is the head of that list and a function.
                    if let After::Name { opens: true, .. } = after {
                        after = After::Name { token: Token::Function, opens: false };
                    }
                    continue;
                }
                b')' | b']' | b'}' => {
                    self.at += 1;
                    if quoted == Some(depth) {
                        quoted = None;
                    }
                    depth = depth.saturating_sub(1);
                    (head, data, after) = (false, false, After::Nothing);
                    continue;
                }
                b'\'' | b'`' => {
                    self.at += 1;
                    if self.peek(0).is_some_and(|b| !dialect.delimits(b) && b != b',') {
                        self.lisp_symbol(dialect);
                        self.push(from, Token::String);
                    } else {
                        data = true;
                        continue;
                    }
                }
                b'#' => match self.lisp_hash(dialect, from) {
                    Hash::Open(state) => return Carried::Lisp(state),
                    Hash::Data => {
                        data = true;
                        continue;
                    }
                    Hash::Call => {
                        // Clojure's `#(...)` is a function, whose head is a call.
                        continue;
                    }
                    Hash::Function => {
                        let at = self.at;
                        if self.peek(0).is_some_and(|b| !dialect.delimits(b)) {
                            self.lisp_symbol(dialect);
                            self.push(at, Token::Function);
                        }
                    }
                    Hash::Done => {}
                },
                b'\\' if dialect == Dialect::Clojure => self.lisp_char(from, 1),
                // Clojure's metadata, such as `^:private` or `^String`, which leaves the name after it to come.
                b'^' if dialect == Dialect::Clojure => {
                    self.at += 1;
                    if self.peek(0).is_some_and(|b| !dialect.delimits(b)) {
                        self.lisp_symbol(dialect);
                    }
                    self.push(from, Token::Decorator);
                    continue;
                }
                b'@' | b'~' if dialect == Dialect::Clojure => {
                    self.at += 1;
                    if self.peek(0) == Some(b'@') {
                        self.at += 1;
                    }
                    continue;
                }
                b',' => {
                    // Common Lisp's and Scheme's unquote, and its splice `,@`.
                    self.at += 1;
                    if self.peek(0) == Some(b'@') {
                        self.at += 1;
                    }
                    continue;
                }
                _ => {
                    let word = self.lisp_symbol(dialect);
                    let token = if number(dialect, word) {
                        Some(Token::Number)
                    } else if matches!(dialect, Dialect::CommonLisp | Dialect::Clojure)
                        && word.starts_with(':')
                    {
                        Some(Token::String)
                    } else if let After::Name { token, .. } = after {
                        Some(token)
                    } else if let Some(token) = dialect.literal(word) {
                        Some(token)
                    } else if head {
                        let (token, next) = dialect.head(word);
                        head = false;
                        after = next;
                        if let Some(token) = token {
                            self.push(from, token);
                        }
                        continue;
                    } else {
                        None
                    };
                    if let Some(token) = token {
                        self.push(from, token);
                    }
                }
            }
            (head, data, after) = (false, false, After::Nothing);
        }
        Carried::Code
    }

    /// Reads a symbol from the cursor.
    fn lisp_symbol(&mut self, dialect: Dialect) -> &'t str {
        let from = self.at;
        while let Some(b) = self.peek(0) {
            if b == b'|' && dialect != Dialect::Clojure {
                self.at += 1;
                while self.peek(0).is_some_and(|b| b != b'|') {
                    self.at += 1;
                }
                self.at = (self.at + 1).min(self.text.len());
            } else if b == b'\\' && dialect == Dialect::CommonLisp {
                self.skip_escape();
            } else if dialect.delimits(b) {
                break;
            } else {
                self.at += 1;
            }
        }
        let text: &'t [u8] = self.text;
        std::str::from_utf8(&text[from..self.at]).unwrap_or_default()
    }

    /// Colors a char from `from` whose backslash ends `skip` bytes in.
    fn lisp_char(&mut self, from: usize, skip: usize) {
        self.at = from + skip;
        if self.at < self.text.len() {
            let letter = self.text[self.at].is_ascii_alphanumeric();
            self.step();
            // A named char such as `space` or a code such as `x41` runs on in letters and digits.
            while letter && self.peek(0).is_some_and(|b| b.is_ascii_alphanumeric() || b == b'-') {
                self.at += 1;
            }
        }
        self.push(from, Token::String);
    }

    /// Reads a commented datum from the cursor and colors it as a comment.
    ///
    /// It returns the depth still open at the end of the line, which is 0 where the datum closed. A datum that is not
    /// a list ends with its symbol.
    fn lisp_datum(&mut self, from: usize, dialect: Dialect, mut depth: u32) -> u32 {
        if depth == 0 {
            self.skip_blanks();
            // A prefix such as a quote or a set's `#` belongs to the datum.
            while self.peek(0).is_some_and(|b| matches!(b, b'\'' | b'`' | b'#' | b'@' | b'^')) {
                self.at += 1;
            }
            match self.peek(0) {
                Some(b'(' | b'[' | b'{') => {}
                Some(b'"') => {
                    self.at += 1;
                    self.string(b"\"", true);
                    self.push(from, Token::Comment);
                    return 0;
                }
                Some(_) => {
                    self.lisp_symbol(dialect);
                    self.push(from, Token::Comment);
                    return 0;
                }
                None => {
                    self.push(from, Token::Comment);
                    return 0;
                }
            }
        }
        while let Some(b) = self.peek(0) {
            match b {
                b'(' | b'[' | b'{' => depth = depth.saturating_add(1),
                b')' | b']' | b'}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        self.at += 1;
                        break;
                    }
                }
                b'"' => {
                    self.at += 1;
                    self.string(b"\"", true);
                    continue;
                }
                b'\\' => {
                    self.skip_escape();
                    continue;
                }
                b';' => {
                    self.at = self.text.len();
                    break;
                }
                _ => {}
            }
            self.step();
        }
        self.push(from, Token::Comment);
        depth
    }

    /// Reads what a `#` at the cursor starts, from `from`, and returns the part left to the next bracket or symbol.
    fn lisp_hash(&mut self, dialect: Dialect, from: usize) -> Hash {
        let next = self.peek(1);
        let clojure = dialect == Dialect::Clojure;
        match next {
            Some(b'|') if !clojure => {
                self.at += 2;
                let depth = self.nested(from, b"#|", b"|#", 1, Token::Comment);
                if depth > 0 {
                    return Hash::Open(State::Block { depth });
                }
            }
            Some(b';') if !clojure => return self.lisp_hash_datum(dialect, from),
            Some(b'_') if clojure => return self.lisp_hash_datum(dialect, from),
            Some(b'\\') if !clojure => self.lisp_char(from, 2),
            // A vector, a set, a byte vector, a hash or a quoted syntax object, which are data.
            Some(b'(' | b'[' | b'{') => {
                self.at += 1;
                return if clojure && next == Some(b'(') { Hash::Call } else { Hash::Data };
            }
            Some(b'"') => {
                // A regex in Clojure, and a byte string in Racket.
                self.at += 2;
                self.string(b"\"", true);
                self.push(from, Token::String);
            }
            Some(b'\'') if dialect == Dialect::CommonLisp => {
                self.at += 2;
                return Hash::Function;
            }
            Some(b'\'' | b'`' | b',') => {
                self.at += 2;
                if self.peek(0) == Some(b'@') {
                    self.at += 1;
                }
                return Hash::Data;
            }
            // A feature expression of Common Lisp, such as `#+sbcl`, or Clojure's reader conditional, `#?(` or `#?@(`.
            Some(b'+' | b'-') if dialect == Dialect::CommonLisp => {
                self.at += 2;
                if self.peek(0).is_some_and(|b| !dialect.delimits(b)) {
                    self.lisp_symbol(dialect);
                }
                self.push(from, Token::Decorator);
            }
            Some(b'?') if clojure => {
                self.at += 2;
                if self.peek(0) == Some(b'@') {
                    self.at += 1;
                }
                self.push(from, Token::Decorator);
                return Hash::Data;
            }
            Some(b'!') if from == 0 => self.color_rest(from, Token::Comment),
            _ => {
                self.at += 1;
                let word = self.lisp_symbol(dialect);
                let token = match word {
                    "t" | "f" | "true" | "false" if !clojure => Token::Keyword,
                    "lang" if dialect == Dialect::Racket => {
                        self.push(from, Token::Keyword);
                        self.skip_blanks();
                        let at = self.at;
                        self.color_rest(at, Token::Module);
                        return Hash::Done;
                    }
                    // Racket's keyword argument, such as `#:key`, or an uninterned symbol in Common Lisp.
                    _ if word.starts_with(':') => Token::String,
                    // A number in a radix or of an exactness, such as `#xFF`, `#b101` or `#e1.5`, or Clojure's `##Inf`.
                    _ if word.starts_with('#') => Token::Number,
                    _ if word.len() > 1
                        && matches!(
                            word.as_bytes()[0],
                            b'x' | b'X'
                                | b'b'
                                | b'B'
                                | b'o'
                                | b'O'
                                | b'd'
                                | b'D'
                                | b'e'
                                | b'E'
                                | b'i'
                                | b'I'
                        )
                        && !clojure =>
                    {
                        Token::Number
                    }
                    // A prefixed string, such as Racket's regex `#rx"a+"`.
                    _ if self.peek(0) == Some(b'"') && !clojure => {
                        self.at += 1;
                        self.string(b"\"", true);
                        Token::String
                    }
                    // A tagged literal such as Clojure's `#inst`, or a reader macro such as Racket's `#hash(`.
                    _ if !word.is_empty() => Token::Decorator,
                    _ => return Hash::Done,
                };
                self.push(from, token);
                if self.peek(0).is_some_and(|b| matches!(b, b'(' | b'[' | b'{')) {
                    return Hash::Data;
                }
            }
        }
        Hash::Done
    }

    /// Colors a datum comment that the `#` at `from` starts, and returns the state that it leaves open.
    fn lisp_hash_datum(&mut self, dialect: Dialect, from: usize) -> Hash {
        self.at += 2;
        let depth = self.lisp_datum(from, dialect, 0);
        if depth > 0 { Hash::Open(State::Datum { depth }) } else { Hash::Done }
    }
}

/// The effect of a `#` on what comes after it.
enum Hash {
    /// It opened a comment that the line does not close.
    Open(State),
    /// The bracket after it opens data rather than a call.
    Data,
    /// The bracket after it opens a call.
    Call,
    /// The symbol after it names a function.
    Function,
    Done,
}

/// Whether `word` is a number in `dialect`, such as `42`, `-1.5e3`, `1/2` or Clojure's `2r101` and `1.5M`.
fn number(dialect: Dialect, word: &str) -> bool {
    let bytes = word.as_bytes();
    let digits = match bytes {
        [b'+' | b'-' | b'.', rest @ ..] => rest,
        _ => bytes,
    };
    // `1+` and `1-` are functions of Common Lisp.
    digits.first().is_some_and(u8::is_ascii_digit)
        && !(dialect == Dialect::CommonLisp && matches!(word, "1+" | "1-"))
}

#[cfg(test)]
mod tests;
