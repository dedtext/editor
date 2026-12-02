use crate::{Carried, Lexer, Token, lowered, name_byte};

/// The state that a line of SQL carries into the next.
///
/// It is a string or a block comment left open, or a table's name to come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// Inside a string quoted with `'`.
    Quoted,
    /// Inside a comment between `/*` and `*/`.
    Block,
    /// After a word such as `FROM`.
    ///
    /// A name followed by `(` is a call where `call`, as after `FROM`, and a table elsewhere, as after `INTO`.
    Table { call: bool },
}

/// The name of a table that the lexer may expect next, and whether a name followed by `(` is a call.
type Expected = Option<bool>;

/// The longest word that can be a keyword, type name or constant, so a longer word is not looked up.
const LONGEST: usize = 20;

impl Lexer<'_> {
    pub(crate) fn sql(&mut self, carried: Carried) -> Carried {
        match carried {
            Carried::Sql(State::Quoted) => {
                let closed = self.sql_string();
                self.push(0, Token::String);
                if !closed {
                    return carried;
                }
            }
            Carried::Sql(State::Block) if !self.closes(0, b"*/", Token::Comment) => {
                return carried;
            }
            _ => {}
        }
        let mut expected = match carried {
            Carried::Sql(State::Table { call }) => Some(call),
            _ => None,
        };
        while let Some(b) = self.peek(0) {
            let from = self.at;
            match b {
                b'a'..=b'z' | b'A'..=b'Z' | b'_' | 0x80.. => expected = self.sql_word(expected),
                b'0'..=b'9' => {
                    self.number(&[]);
                    self.push(from, Token::Number);
                    expected = None;
                }
                b'.' if self.peek(1).is_some_and(|b| b.is_ascii_digit()) => {
                    self.number(&[]);
                    self.push(from, Token::Number);
                    expected = None;
                }
                b'\'' => {
                    self.at += 1;
                    let closed = self.sql_string();
                    self.push(from, Token::String);
                    if !closed {
                        return Carried::Sql(State::Quoted);
                    }
                    expected = None;
                }
                b'"' | b'`' => {
                    // A quoted name is passed over plain, so that its words are not colored as keywords.
                    self.at += 1;
                    match self
                        .text
                        .get(self.at..)
                        .and_then(|rest| rest.iter().position(|&c| c == b))
                    {
                        Some(end) => self.at += end + 1,
                        None => self.at = self.text.len(),
                    }
                    expected = self.sql_table(from, expected);
                }
                b'-' if self.peek(1) == Some(b'-') => self.color_rest(from, Token::Comment),
                // MySQL comments with `#`, which Postgres operators such as `#>` never follow with a space.
                b'#' if matches!(self.peek(1), None | Some(b' ' | b'\t')) => {
                    self.color_rest(from, Token::Comment)
                }
                b'/' if self.peek(1) == Some(b'*') => {
                    self.at += 2;
                    if !self.closes(from, b"*/", Token::Comment) {
                        return Carried::Sql(State::Block);
                    }
                }
                b'$' | b'@' | b':' => {
                    // A parameter or variable such as `$1` or `@total` is plain, digits and all.
                    self.at += 1;
                    while self.peek(0).is_some_and(name_byte) {
                        self.at += 1;
                    }
                    expected = None;
                }
                b' ' | b'\t' | b'\r' => self.at += 1,
                _ => {
                    self.at += 1;
                    expected = None;
                }
            }
        }
        expected.map_or(Carried::Code, |call| Carried::Sql(State::Table { call }))
    }

    /// Colors the name that ends here as a table where one is `expected` and returns whether another table follows.
    fn sql_table(&mut self, from: usize, expected: Expected) -> Expected {
        match expected {
            Some(_) if self.peek(0) == Some(b'.') => {
                self.at += 1;
                expected
            }
            Some(_) => {
                self.push(from, Token::Type);
                None
            }
            None => None,
        }
    }

    /// Reads past a string's closing `'` and returns whether it closed on this line.
    ///
    /// A doubled `''` is a quote inside the string. A backslash escapes the char after it as MySQL dumps write, which
    /// misreads only a standard string that ends in a backslash.
    fn sql_string(&mut self) -> bool {
        let rest = self.text.get(self.at..).unwrap_or_default();
        let mut index = 0;
        while let Some(found) =
            rest.get(index..).and_then(|tail| tail.iter().position(|&c| c == b'\'' || c == b'\\'))
        {
            index += found;
            if rest.get(index) == Some(&b'\\') {
                // Skipping the escaped byte is safe because a char that is not ASCII is skipped whole by later searches,
                // which only stop at ASCII bytes.
                index += 2;
            } else if rest.get(index + 1) == Some(&b'\'') {
                index += 2;
            } else {
                self.at += index + 1;
                return true;
            }
        }
        self.at = self.text.len();
        false
    }

    /// Reads and colors a word and returns whether a table follows it.
    fn sql_word(&mut self, expected: Expected) -> Expected {
        let from = self.at;
        let mut buffer = [0; LONGEST];
        let lower = lowered(self.word_bytes(), &mut buffer);
        let called = self.peek(0) == Some(b'(');
        match class(lower) {
            // A word such as `IF` in `CREATE TABLE IF NOT EXISTS t` leaves the table still to come.
            Some(token) if expected.is_some() && PASSED.contains(&lower) => {
                self.push(from, token);
                expected
            }
            Some(token) => {
                self.push(from, token);
                table(lower)
            }
            None if called && expected.is_none_or(|call| call) => {
                self.push(from, Token::Function);
                None
            }
            None => self.sql_table(from, expected),
        }
    }
}

/// The keywords between a word such as `FROM` and the name of its table.
const PASSED: &[&[u8]] = &[b"if", b"not", b"exists", b"only", b"lateral"];

/// Returns what a lowercase keyword expects next.
///
/// A name followed by `(` is a call after `FROM` or `JOIN`, as in `FROM generate_series(1, 9)`, and a table after the
/// others, as in `INSERT INTO t(a)`.
fn table(word: &[u8]) -> Expected {
    match word {
        b"from" | b"join" => Some(true),
        b"into" | b"update" | b"table" => Some(false),
        _ => None,
    }
}

/// Classifies a lowercase word, giving none for a name.
fn class(word: &[u8]) -> Option<Token> {
    words! {word;
        Type: b"int" b"integer" b"smallint" b"bigint" b"tinyint" b"mediumint" b"serial" b"bigserial" b"decimal"
            b"numeric" b"real" b"float" b"double" b"precision" b"char" b"character" b"varchar" b"nvarchar" b"nchar"
            b"varying" b"text" b"tinytext" b"mediumtext" b"longtext" b"blob" b"longblob" b"bytea" b"binary" b"varbinary"
            b"bit" b"boolean" b"bool" b"date" b"time" b"timestamp" b"timestamptz" b"datetime" b"interval" b"year"
            b"uuid" b"json" b"jsonb" b"xml" b"money" b"enum" b"clob";
        Keyword: b"true" b"false" b"null" b"unknown" b"select" b"from" b"where" b"and" b"or" b"not" b"in" b"is" b"like"
            b"ilike" b"between" b"exists" b"as" b"on" b"using" b"join" b"inner" b"left" b"right" b"full" b"outer"
            b"cross" b"natural" b"lateral" b"group" b"order" b"by" b"having" b"asc" b"desc" b"nulls" b"first" b"last"
            b"limit" b"offset" b"fetch" b"distinct" b"all" b"any" b"some" b"union" b"intersect" b"except" b"insert"
            b"into" b"values" b"update" b"set" b"delete" b"returning" b"merge" b"matched" b"upsert" b"replace"
            b"conflict" b"do" b"nothing" b"create" b"alter" b"drop" b"truncate" b"rename" b"add" b"column" b"table"
            b"index" b"view" b"materialized" b"sequence" b"schema" b"database" b"function" b"procedure" b"trigger"
            b"type" b"domain" b"extension" b"if" b"temporary" b"temp" b"unique" b"primary" b"foreign" b"key"
            b"references" b"constraint" b"check" b"default" b"cascade" b"restrict" b"collate" b"auto_increment"
            b"autoincrement" b"identity" b"generated" b"always" b"unsigned" b"case" b"when" b"then" b"else" b"end"
            b"with" b"recursive" b"over" b"partition" b"window" b"rows" b"range" b"begin" b"commit" b"rollback"
            b"savepoint" b"transaction" b"start" b"lock" b"unlock" b"tables" b"grant" b"revoke" b"to" b"for" b"each"
            b"row" b"execute" b"returns" b"language" b"declare" b"return" b"explain" b"analyze" b"vacuum" b"copy"
            b"engine" b"charset" b"cast" b"escape" b"only" b"of" b"no" b"action" b"nowait" b"skip" b"locked";
    }
}

#[cfg(test)]
mod tests {
    use super::State;
    use crate::tests::cases;
    use crate::tests::colored;
    use crate::{Carried, Lang, Token, line};

    #[test]
    fn the_name_after_from_join_into_update_and_table_is_a_table() {
        for (text, table) in [
            ("SELECT a FROM users WHERE b", "users"),
            ("LEFT JOIN orders o ON o.id = 1", "orders"),
            ("INSERT INTO logs VALUES (1)", "logs"),
            ("UPDATE accounts SET x = 1", "accounts"),
            ("create table Items (id int)", "Items"),
        ] {
            let runs = colored(Lang::Sql, text);
            assert!(runs.contains(&format!("{table:?} Type")), "{text}: {runs}");
        }
    }

    #[test]
    fn only_is_a_keyword_between_delete_from_and_its_table() {
        assert!(colored(Lang::Sql, "DELETE FROM ONLY t").ends_with(r#""ONLY" Keyword, "t" Type"#));
    }

    #[test]
    fn a_table_is_carried_to_the_next_line_past_a_comment() {
        let (_, carried) = line(Lang::Sql, Carried::Code, "SELECT * FROM -- the users");
        assert_eq!(carried, Carried::Sql(State::Table { call: true }));
        assert_eq!(line(Lang::Sql, carried, ""), (Vec::new(), carried));
        let (tokens, next) = line(Lang::Sql, carried, "  users WHERE");
        assert_eq!(tokens, [(2..7, Token::Type), (8..13, Token::Keyword)]);
        assert_eq!(next, Carried::Code);
        let (tokens, _) = line(Lang::Sql, Carried::Sql(State::Table { call: false }), "t(a)");
        assert_eq!(tokens, [(0..1, Token::Type)]);
    }

    #[test]
    fn an_empty_line_carries_what_it_was_given() {
        for carried in [
            Carried::Code,
            Carried::Sql(State::Quoted),
            Carried::Sql(State::Block),
            Carried::Sql(State::Table { call: false }),
        ] {
            assert_eq!(line(Lang::Sql, carried, ""), (Vec::new(), carried));
        }
    }

    cases! {
        #![lang(Sql)]

        fn a_query_colors_keywords_types_constants_numbers_strings_calls_and_comments() {
            "SELECT count(*), CAST(x AS INT) FROM t WHERE a = 'b' AND c IS NULL -- why" => [
                Keyword("SELECT"), Function("count"), Keyword("CAST"), Keyword("AS"), Type("INT"), Keyword("FROM"),
                Type("t"), Keyword("WHERE"), String("'b'"), Keyword("AND"), Keyword("IS"), Keyword("NULL"),
                Comment("-- why"),
            ],
            "price numeric(10, 2) DEFAULT 0.5e-3 /* c */ # m" => [
                Type("numeric"), Number("10"), Number("2"), Keyword("DEFAULT"), Number("0.5e-3"), Comment("/* c */"),
                Comment("# m"),
            ],
        }

        fn keywords_and_constants_match_in_any_case() {
            "select Select sElEcT true False" => [
                Keyword("select"), Keyword("Select"), Keyword("sElEcT"), Keyword("true"), Keyword("False"),
            ],
        }

        fn quoted_names_and_parameters_are_plain() {
            r#""select" `from` $1 @total :name x.order_id"# => [],
        }

        fn a_doubled_quote_and_a_backslash_escape_stay_inside_a_string() {
            r"'it''s', 'can\'t', 'end' x" => [String("'it''s'"), String(r"'can\'t'"), String("'end'")],
        }

        fn a_string_is_carried_across_lines_until_it_closes() {
            "INSERT INTO t VALUES ('first" => (
                [Keyword("INSERT"), Keyword("INTO"), Type("t"), Keyword("VALUES"), String("'first")],
                Sql(State::Quoted),
            ),
            "" => ([], Sql(State::Quoted)),
            "it''s -- not a comment" => ([String("it''s -- not a comment")], Sql(State::Quoted)),
            "last', 2);" => [String("last'"), Number("2")],
        }

        fn a_block_comment_is_carried_across_lines_until_it_closes() {
            "SELECT /* one" => ([Keyword("SELECT"), Comment("/* one")], Sql(State::Block)),
            "select 'x" => ([Comment("select 'x")], Sql(State::Block)),
            "two */ 1" => [Comment("two */"), Number("1")],
        }

        fn unterminated_names_strings_and_comments_end_with_the_line() {
            "SELECT \"open" => [Keyword("SELECT")],
            r"'escaped\" => ([String(r"'escaped\")], Sql(State::Quoted)),
            (Code, "/* open *") => ([Comment("/* open *")], Sql(State::Block)),
            (Code, "a -- 'open") => [Comment("-- 'open")],
        }

        fn names_that_are_not_ascii_are_plain_unless_called_or_a_table() {
            "SELECT prénom, 東京(1) FROM café" => [
                Keyword("SELECT"), Function("東京"), Number("1"), Keyword("FROM"), Type("café"),
            ],
        }

        fn only_the_first_name_after_the_keyword_is_a_table() {
            "FROM a b, c" => [Keyword("FROM"), Type("a")],
        }

        fn keywords_such_as_if_not_exists_and_only_come_between_the_keyword_and_its_table() {
            "CREATE TABLE IF NOT EXISTS t (id INT)" => [
                Keyword("CREATE"), Keyword("TABLE"), Keyword("IF"), Keyword("NOT"), Keyword("EXISTS"), Type("t"),
                Type("INT"),
            ],
        }

        fn another_keyword_after_the_keyword_ends_the_wait_for_a_table() {
            "ON CONFLICT DO UPDATE SET n = 1" => [
                Keyword("ON"), Keyword("CONFLICT"), Keyword("DO"), Keyword("UPDATE"), Keyword("SET"), Number("1"),
            ],
            "FROM (SELECT 1) s" => [Keyword("FROM"), Keyword("SELECT"), Number("1")],
        }

        fn the_table_of_a_schema_is_colored_and_the_schema_is_plain() {
            r#"FROM public.users, "s"."t""# => [Keyword("FROM"), Type("users")],
            r#"JOIN "s"."t" x"# => [Keyword("JOIN"), Type(r#""t""#)],
        }

        fn a_call_after_from_is_a_function_and_a_table_after_into() {
            "FROM unnest(a)" => [Keyword("FROM"), Function("unnest")],
            "INSERT INTO t(a)" => [Keyword("INSERT"), Keyword("INTO"), Type("t")],
        }
    }
}
