use crate::{Carried, Fraction, Lexer, Token, name_byte, name_start};

/// The state that a line of Mermaid carries into the next.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct State {
    diagram: Diagram,
    open: Open,
}

/// The state of a line inside a flowchart.
#[cfg(test)]
pub(crate) const FLOWCHART: State = State { diagram: Diagram::Flowchart, open: Open::Nothing };

/// A length in bytes that every keyword is shorter than.
const LONGEST: usize = 32;

/// Every state that a line may start in.
#[cfg(test)]
pub(crate) fn starts() -> Vec<Carried> {
    let diagrams = [
        Diagram::Unnamed,
        Diagram::Flowchart,
        Diagram::Sequence,
        Diagram::Class,
        Diagram::State,
        Diagram::Er,
        Diagram::Gantt,
        Diagram::Pie,
        Diagram::Journey,
        Diagram::Git,
        Diagram::Mindmap,
        Diagram::Timeline,
        Diagram::Quadrant,
        Diagram::XyChart,
        Diagram::Sankey,
        Diagram::Requirement,
        Diagram::C4,
        Diagram::Block,
        Diagram::Architecture,
        Diagram::Packet,
        Diagram::Kanban,
        Diagram::Radar,
        Diagram::Treemap,
        Diagram::Other,
    ];
    let opens = [Open::Nothing, Open::Front, Open::Directive, Open::Quoted];
    let states = diagrams.into_iter().flat_map(|diagram| opens.map(|open| State { diagram, open }));
    states.map(Carried::Mermaid).chain([Carried::Code]).collect()
}

/// The kind of a diagram.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
enum Diagram {
    /// Before the first word, as in a comment or a front matter.
    #[default]
    Unnamed,
    Flowchart,
    Sequence,
    Class,
    State,
    Er,
    Gantt,
    Pie,
    Journey,
    Git,
    Mindmap,
    Timeline,
    Quadrant,
    XyChart,
    Sankey,
    Requirement,
    C4,
    Block,
    Architecture,
    Packet,
    Kanban,
    Radar,
    Treemap,
    /// Any diagram that this lexer does not know, such as ZenUML.
    Other,
}

/// The construct that a line leaves open.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
enum Open {
    #[default]
    Nothing,
    /// A front matter of YAML.
    Front,
    /// A `%%{` directive, until `}%%`.
    Directive,
    /// A quoted label, until a `"`.
    Quoted,
}

/// A keyword's coloring of the rest of its line.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Then {
    Nothing,
    /// The next word is a name.
    Name(Token),
    /// The rest of the line is a label.
    Label,
    /// The text after the `:` is a label, as in a note.
    Colon,
    /// The words are a style's keys and values.
    Styled {
        class: bool,
    },
    /// The last word is a class, as in `class a,b important`.
    LastClass,
}

impl State {
    fn carried(self) -> Carried {
        if self == State::default() { Carried::Code } else { Carried::Mermaid(self) }
    }
}

impl Diagram {
    /// The diagram that `word` names.
    fn from_word(word: &str) -> Option<Diagram> {
        let diagram = match word {
            "graph" | "flowchart" | "flowchart-elk" => Diagram::Flowchart,
            "sequenceDiagram" => Diagram::Sequence,
            "classDiagram" | "classDiagram-v2" => Diagram::Class,
            "stateDiagram" | "stateDiagram-v2" => Diagram::State,
            "erDiagram" => Diagram::Er,
            "gantt" => Diagram::Gantt,
            "pie" => Diagram::Pie,
            "journey" => Diagram::Journey,
            "gitGraph" => Diagram::Git,
            "mindmap" => Diagram::Mindmap,
            "timeline" => Diagram::Timeline,
            "quadrantChart" => Diagram::Quadrant,
            "xychart" | "xychart-beta" => Diagram::XyChart,
            "sankey" | "sankey-beta" => Diagram::Sankey,
            "requirementDiagram" => Diagram::Requirement,
            "C4Context" | "C4Container" | "C4Component" | "C4Dynamic" | "C4Deployment" => {
                Diagram::C4
            }
            "block" | "block-beta" => Diagram::Block,
            "architecture" | "architecture-beta" => Diagram::Architecture,
            "packet" | "packet-beta" => Diagram::Packet,
            "kanban" => Diagram::Kanban,
            "radar-beta" => Diagram::Radar,
            "treemap" | "treemap-beta" => Diagram::Treemap,
            "zenuml" => Diagram::Other,
            _ => return None,
        };
        Some(diagram)
    }

    /// Whether a bracket after a node contains its label, as in `a[Label]`.
    fn shapes(self) -> bool {
        matches!(
            self,
            Diagram::Flowchart
                | Diagram::Mindmap
                | Diagram::Block
                | Diagram::Architecture
                | Diagram::Kanban
        )
    }

    /// Whether the text after a `:` is a label.
    fn colon_labels(self) -> bool {
        matches!(self, Diagram::Sequence | Diagram::State | Diagram::Er | Diagram::Timeline)
    }

    /// Whether a word before a `:` is a key.
    fn keyed(self) -> bool {
        matches!(self, Diagram::Git | Diagram::Requirement)
    }

    /// Classifies `word` and tells how the keyword colors the rest of the line.
    fn keyword(self, word: &str, first: bool) -> Option<(Token, Then)> {
        let then = match word {
            "TB" | "TD" | "BT" | "RL" | "LR" => Then::Nothing,
            "title" if first => Then::Label,
            "accTitle" | "accDescr" if first => Then::Label,
            "classDef" if first => Then::Styled { class: true },
            "style" | "linkStyle" if first => Then::Styled { class: false },
            "direction" if first => Then::Nothing,
            _ => return self.diagram_keyword(word, first).map(|then| (Token::Keyword, then)),
        };
        Some((Token::Keyword, then))
    }

    /// How a keyword that only this diagram has colors the rest of the line.
    fn diagram_keyword(self, word: &str, first: bool) -> Option<Then> {
        let then = match (self, first) {
            (Diagram::Flowchart, true) => match word {
                "subgraph" => Then::Name(Token::Defined),
                "class" => Then::LastClass,
                "end" | "click" => Then::Nothing,
                _ => return None,
            },
            (Diagram::Flowchart, false) => {
                return words! {word; "href" "call" "callback" "default"}.then_some(Then::Nothing);
            }
            (Diagram::Sequence, true) => match word {
                "participant" | "actor" | "create" | "destroy" => Then::Name(Token::Defined),
                "loop" | "alt" | "else" | "opt" | "par" | "and" | "critical" | "break"
                | "option" => Then::Label,
                "note" | "Note" => Then::Colon,
                "end" | "rect" | "box" | "activate" | "deactivate" | "autonumber" | "link"
                | "links" => Then::Nothing,
                _ => return None,
            },
            (Diagram::Sequence | Diagram::State | Diagram::Class, false) => {
                return words! {word; "as" "left" "right" "of" "over" "for"}
                    .then_some(Then::Nothing);
            }
            (Diagram::Class, true) => match word {
                "class" => Then::Name(Token::Type),
                "namespace" => Then::Name(Token::Module),
                "note" => Then::Colon,
                "cssClass" | "callback" | "link" | "click" => Then::Nothing,
                _ => return None,
            },
            (Diagram::State, true) => match word {
                "class" => Then::LastClass,
                "note" => Then::Colon,
                "state" | "end" => Then::Nothing,
                _ => return None,
            },
            (Diagram::Er, _) => return words! {word; "PK" "FK" "UK"}.then_some(Then::Nothing),
            (Diagram::Gantt, true) => match word {
                "section" => Then::Label,
                "dateFormat" | "axisFormat" | "tickInterval" | "excludes" | "includes"
                | "todayMarker" | "weekday" | "weekend" | "inclusiveEndDates" | "topAxis"
                | "displayMode" => Then::Nothing,
                _ => return None,
            },
            (Diagram::Gantt, false) => {
                return words! {word; "done" "active" "crit" "milestone" "after" "until" "vert"}
                    .then_some(Then::Nothing);
            }
            (Diagram::Pie, _) => return (word == "showData").then_some(Then::Nothing),
            (Diagram::Journey | Diagram::Timeline, true) => {
                return (word == "section").then_some(Then::Label);
            }
            (Diagram::Git, true) => {
                return words! {word; "commit" "branch" "checkout" "switch" "merge" "cherry-pick"}
                    .then_some(Then::Nothing);
            }
            (Diagram::Git, false) => {
                return words! {word; "NORMAL" "REVERSE" "HIGHLIGHT"}.then_some(Then::Nothing);
            }
            (Diagram::Quadrant, true) => match word {
                "quadrant-1" | "quadrant-2" | "quadrant-3" | "quadrant-4" => Then::Label,
                "x-axis" | "y-axis" => Then::Nothing,
                _ => return None,
            },
            (Diagram::XyChart, true) => {
                return words! {word; "x-axis" "y-axis" "bar" "line"}.then_some(Then::Nothing);
            }
            (Diagram::XyChart, false) => {
                return words! {word; "horizontal" "vertical"}.then_some(Then::Nothing);
            }
            (Diagram::Requirement, _) => {
                return words! {word;
                    "requirement" "functionalRequirement" "interfaceRequirement" "performanceRequirement"
                    "physicalRequirement" "designConstraint" "element" "contains" "copies" "derives" "satisfies"
                    "verifies" "refines" "traces"
                }
                .then_some(Then::Nothing);
            }
            (Diagram::Block, true) => {
                return words! {word; "columns" "space" "block" "end"}.then_some(Then::Nothing);
            }
            (Diagram::Architecture, true) => {
                return words! {word; "group" "service" "junction"}.then_some(Then::Nothing);
            }
            (Diagram::Architecture, false) => return (word == "in").then_some(Then::Nothing),
            (Diagram::Radar, true) => {
                return words! {word; "axis" "curve" "max" "min" "ticks" "showLegend" "graticule"}
                    .then_some(Then::Nothing);
            }
            _ => return None,
        };
        Some(then)
    }
}

impl<'t> Lexer<'t> {
    pub(crate) fn mermaid(&mut self, carried: Carried) -> Carried {
        let mut state = match carried {
            Carried::Mermaid(state) => state,
            _ => State::default(),
        };
        let text = self.text;
        let trimmed = text.trim_ascii();
        match state.open {
            Open::Front if trimmed == b"---" => {
                self.mermaid_rule();
                state.open = Open::Nothing;
                return state.carried();
            }
            Open::Front => {
                // A block scalar does not span lines here, because a front matter is a few keys.
                self.yaml(Carried::Code);
                return state.carried();
            }
            Open::Directive => {
                if !self.mermaid_directive(0) {
                    return state.carried();
                }
            }
            Open::Quoted => {
                if !self.closes(0, b"\"", Token::String) {
                    return state.carried();
                }
            }
            Open::Nothing if state.diagram == Diagram::Unnamed && trimmed == b"---" => {
                self.mermaid_rule();
                state.open = Open::Front;
                return state.carried();
            }
            Open::Nothing => {}
        }
        state.open = Open::Nothing;
        let diagram = state.diagram;
        // Whether the next word starts the line, and how the last keyword colors the rest.
        let (mut first, mut then) = (self.at == 0, Then::Nothing);
        // Whether the line has a link. In a class diagram, a `:` after a link starts a label.
        let mut linked = false;
        // Whether a word before a `:` is a key, as in a style or a node's `@{ … }`.
        let mut keyed = diagram.keyed();
        while let Some(b) = self.peek(0) {
            let from = self.at;
            let before = from.checked_sub(1).map(|at| text[at]);
            let starts = std::mem::replace(&mut first, false);
            let link =
                if b"-=.~<*(|}ox".contains(&b) { arrow(&text[from..], before, diagram) } else { 0 };
            match b {
                b' ' | b'\t' | b'\r' => {
                    self.at += 1;
                    first = starts;
                }
                b'%' if self.peek(1) == Some(b'%') => {
                    if self.peek(2) == Some(b'{') {
                        if !self.mermaid_directive(from) {
                            state.open = Open::Directive;
                            return state.carried();
                        }
                    } else {
                        self.color_rest(from, Token::Comment);
                    }
                }
                b'"' => {
                    self.at += 1;
                    if !self.closes(from, b"\"", Token::String) {
                        state.open = Open::Quoted;
                        return state.carried();
                    }
                }
                _ if link > 0 => {
                    self.at += link;
                    self.push(from, Token::Operator);
                    linked = true;
                    if diagram == Diagram::Flowchart
                        && matches!(&text[from..self.at], b"--" | b"==" | b"-.")
                    {
                        self.mermaid_edge_text();
                    }
                }
                b'|' if diagram == Diagram::Flowchart => {
                    self.at += 1;
                    if let Some(close) =
                        self.look.get_or_insert_default().bar.byte(&text[self.at..], b'|')
                    {
                        self.run_to(self.at + close, Token::String);
                        self.at += 1;
                    }
                }
                b'[' if diagram == Diagram::State && self.at(b"[*]") => {
                    self.at += 3;
                    self.push(from, Token::Builtin);
                }
                b'[' | b'(' | b'{' if diagram.shapes() && !matches!(then, Then::Styled { .. }) => {
                    if !self.mermaid_shape() {
                        state.open = Open::Quoted;
                        return state.carried();
                    }
                }
                // A `>` right after a name opens an asymmetric node, as in `a>Label]`.
                b'>' if diagram == Diagram::Flowchart && before.is_some_and(name_byte) => {
                    self.at += 1;
                    let close = text[self.at..].iter().position(|&b| b == b']');
                    let end = close.map_or(text.len(), |close| self.at + close);
                    self.run_to(end, Token::String);
                }
                b'@' if self.peek(1) == Some(b'{') => {
                    self.at += 2;
                    keyed = true;
                }
                b'}' => {
                    self.at += 1;
                    keyed = diagram.keyed();
                }
                b'<' if self.at(b"<<") => {
                    let close = text[from..].windows(2).position(|pair| pair == b">>");
                    self.at = close.map_or(text.len(), |close| from + close + 2);
                    self.push(from, Token::Decorator);
                }
                b':' if self.at(b":::") => {
                    self.at += 3;
                    self.push(from, Token::Operator);
                    then = Then::Name(Token::Class);
                }
                b':' if self.at(b"::icon(") => {
                    let close = text[from..].iter().position(|&b| b == b')');
                    self.at = close.map_or(text.len(), |close| from + close + 1);
                    self.push(from, Token::Decorator);
                }
                b':' => {
                    self.at += 1;
                    let labels = then == Then::Colon
                        || diagram.colon_labels()
                        || (diagram == Diagram::Class && linked);
                    if labels && !keyed {
                        self.skip_blanks();
                        let end = self.mermaid_comment().unwrap_or(text.len());
                        self.run_to(end, Token::String);
                    }
                }
                b'&' if diagram == Diagram::Flowchart => {
                    self.at += 1;
                    self.push(from, Token::Operator);
                }
                b'#' if hex(&text[from + 1..]) => {
                    self.at += 1 + hex_length(&text[from + 1..]);
                    self.push(from, Token::Number);
                }
                b'0'..=b'9' if !before.is_some_and(name_byte) => {
                    self.number_with(&[], Fraction::BeforeDigit, false);
                    // A date, a time or a range of bits goes on past a `-` or `:` before a digit.
                    while matches!(self.peek(0), Some(b'-' | b':'))
                        && self.peek(1).is_some_and(|b| b.is_ascii_digit())
                    {
                        self.at += 1;
                        self.number_with(&[], Fraction::BeforeDigit, false);
                    }
                    self.push(from, Token::Number);
                }
                b if name_start(b) => {
                    let unnamed = state.diagram == Diagram::Unnamed;
                    let token = self.mermaid_word(&mut state, starts, &mut then, keyed);
                    if let Some(token) = token {
                        self.push(from, token);
                    }
                    // The word after the diagram's name starts the line, as `title` does in `pie title Pets`.
                    first = unnamed && state.diagram != Diagram::Unnamed;
                    if then == Then::Label {
                        self.skip_blanks();
                        if self.peek(0) == Some(b':') {
                            self.at += 1;
                            self.skip_blanks();
                        }
                        let end = self.mermaid_comment().unwrap_or(text.len());
                        self.run_to(end, Token::String);
                    } else if matches!(then, Then::Styled { .. }) {
                        keyed = true;
                    }
                }
                _ => self.step(),
            }
        }
        state.carried()
    }

    /// Reads the word at the cursor and returns its token.
    fn mermaid_word(
        &mut self,
        state: &mut State,
        first: bool,
        then: &mut Then,
        keyed: bool,
    ) -> Option<Token> {
        let (text, from) = (self.text, self.at);
        let diagram = state.diagram;
        // A keyword such as `x-axis` has a hyphen. Any other word ends at a hyphen.
        let plain = text[from..].iter().take_while(|&&b| name_byte(b)).count();
        let hyphenated = self.look.get_or_insert_default().end.find(&text[from..], |rest| {
            let joins = rest[0] == b'-' && rest.get(1).is_some_and(|&b| name_byte(b));
            !name_byte(rest[0]) && !joins
        });
        let hyphenated = hyphenated.unwrap_or(text.len() - from);
        // No keyword is as long as `LONGEST`.
        let word = |length: usize| match length < LONGEST {
            true => std::str::from_utf8(&text[from..from + length]).unwrap_or_default(),
            false => "",
        };
        if diagram == Diagram::Unnamed {
            let kind = [hyphenated, plain]
                .into_iter()
                .find_map(|length| Some((length, Diagram::from_word(word(length))?)));
            self.at += plain;
            let (length, kind) = kind?;
            self.at = from + length;
            state.diagram = kind;
            return Some(Token::Keyword);
        }
        if hyphenated > plain
            && let Some((token, next)) = diagram.keyword(word(hyphenated), first)
        {
            self.at = from + hyphenated;
            *then = next;
            return Some(token);
        }
        // A key may have a hyphen, as `stroke-width:` does.
        if keyed && text.get(from + hyphenated) == Some(&b':') {
            self.at = from + hyphenated;
            return Some(Token::Key);
        }
        self.at = from + plain;
        match *then {
            Then::Name(token) => {
                *then = Then::Nothing;
                return Some(token);
            }
            Then::LastClass if text[self.at..].trim_ascii().is_empty() => {
                return Some(Token::Class);
            }
            Then::Styled { class: true } => {
                *then = Then::Styled { class: false };
                return Some(Token::Class);
            }
            _ => {}
        }
        if diagram == Diagram::C4 && text.get(self.at) == Some(&b'(') {
            return Some(Token::Function);
        }
        let (token, next) = diagram.keyword(word(plain), first)?;
        // A word such as `of` keeps the effect of the first keyword, as in `note right of a: label`.
        if next != Then::Nothing {
            *then = next;
        }
        Some(token)
    }

    /// Colors the `---` line that opens or closes a front matter.
    fn mermaid_rule(&mut self) {
        let end = self.trim();
        self.run_to(end, Token::Comment);
    }

    /// Reads a directive from `from` past its `}%%`, and returns whether it closed on this line.
    fn mermaid_directive(&mut self, from: usize) -> bool {
        self.closes(from, b"}%%", Token::Decorator)
    }

    /// Where a `%%` comment starts after the cursor.
    fn mermaid_comment(&self) -> Option<usize> {
        let rest = &self.text[self.at..];
        rest.windows(2).position(|pair| pair == b"%%").map(|at| self.at + at)
    }

    /// Colors the text of an edge, as in `a -- text --> b`.
    fn mermaid_edge_text(&mut self) {
        let text = self.text;
        let close = self.look.get_or_insert_default().edge.find(&text[self.at..], |rest| {
            let before = text[text.len() - rest.len() - 1];
            matches!(rest[0], b'-' | b'=' | b'.')
                && arrow(rest, Some(before), Diagram::Flowchart) > 0
        });
        if let Some(close) = close.map(|close| self.at + close) {
            self.skip_blanks();
            let end = close
                - text[self.at..close].iter().rev().take_while(|b| b.is_ascii_whitespace()).count();
            self.run_to(end.max(self.at), Token::String);
            self.at = close;
        }
    }

    /// Reads a node's brackets and colors its label.
    fn mermaid_shape(&mut self) -> bool {
        let text = self.text;
        let open = self.at;
        while self.at - open < 3 && matches!(self.peek(0), Some(b'[' | b'(' | b'{')) {
            self.at += 1;
        }
        if matches!(self.peek(0), Some(b'/' | b'\\')) {
            self.at += 1;
        }
        if self.peek(0) == Some(b'"') {
            let from = self.at;
            self.at += 1;
            if !self.closes(from, b"\"", Token::String) {
                return false;
            }
        } else {
            let close = text[self.at..].iter().position(|&b| matches!(b, b']' | b')' | b'}'));
            let mut end = close.map_or(text.len(), |close| self.at + close);
            if end > self.at && matches!(text[end - 1], b'/' | b'\\') {
                end -= 1;
            }
            self.run_to(end, Token::String);
        }
        while matches!(self.peek(0), Some(b'/' | b'\\' | b']' | b')' | b'}')) {
            self.at += 1;
        }
        true
    }
}

/// Measures the link that starts `text`, or gives 0 if none does.
///
/// A link has a body of two or more of `-`, `=`, `.` and `~`, with an optional head at each end, as in `<-.->`.
/// In a sequence or a requirement, one `-` before a head is enough, as in `->>`. `before` is the byte before `text`.
fn arrow(text: &[u8], before: Option<u8>, diagram: Diagram) -> usize {
    let lefts: &[&[u8]] = match diagram {
        Diagram::Er => &[b"||", b"|o", b"}|", b"}o"],
        Diagram::Sequence => &[b"<<", b"<"],
        _ => &[b"<|", b"()", b"<", b"*", b"o", b"x"],
    };
    let rights: &[&[u8]] = match diagram {
        Diagram::Er => &[b"||", b"o|", b"|{", b"o{"],
        Diagram::Sequence => &[b">>", b">", b"x", b")"],
        Diagram::Class => &[b"|>", b">", b"*", b"o"],
        _ => &[b">", b"x", b"o"],
    };
    // A head that is a letter cannot touch a name, as in `a --o b`. A message allows it, as in `a-xb`.
    let joins = |head: &[u8], b: Option<u8>| {
        diagram != Diagram::Sequence && matches!(head, b"o" | b"x") && b.is_some_and(name_byte)
    };
    let left = lefts
        .iter()
        .find(|&&head| text.starts_with(head) && !joins(head, before))
        .map_or(0, |head| head.len());
    let body = text[left..].iter().take_while(|&&b| matches!(b, b'-' | b'=' | b'.' | b'~')).count();
    let at = left + body;
    let right = rights
        .iter()
        .find(|&&head| {
            text[at..].starts_with(head) && !joins(head, text.get(at + head.len()).copied())
        })
        .map_or(0, |head| head.len());
    // One `-` makes a link in a message, and in a requirement, as in `a - satisfies -> b`.
    let single = match diagram {
        Diagram::Sequence => right > 0,
        Diagram::Requirement => right > 0 || left > 0 || text.get(at) == Some(&b' '),
        _ => false,
    };
    if body < 2 && !(body == 1 && single) {
        return 0;
    }
    let mut length = at + right;
    // A message's arrow may end in `+` or `-`, which activates or deactivates its target.
    if diagram == Diagram::Sequence && right > 0 && matches!(text.get(length), Some(b'+' | b'-')) {
        length += 1;
    }
    length
}

/// Whether `text` starts with a color of three to eight hex digits.
fn hex(text: &[u8]) -> bool {
    let length = hex_length(text);
    (3..=8).contains(&length) && !text.get(length).is_some_and(|&b| name_byte(b))
}

fn hex_length(text: &[u8]) -> usize {
    text.iter().take_while(|b| b.is_ascii_hexdigit()).count()
}

#[cfg(test)]
mod tests;
