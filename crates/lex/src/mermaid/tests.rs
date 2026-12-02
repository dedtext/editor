use super::*;
use crate::tests::cases;

const fn inside(diagram: Diagram) -> State {
    State { diagram, open: Open::Nothing }
}

const SEQUENCE: State = inside(Diagram::Sequence);
const CLASS: State = inside(Diagram::Class);
const STATE: State = inside(Diagram::State);
const ER: State = inside(Diagram::Er);
const GANTT: State = inside(Diagram::Gantt);
const GIT: State = inside(Diagram::Git);

cases! {
    #![lang(Mermaid)]

    fn the_first_word_names_the_diagram_and_each_line_carries_it() {
        "flowchart LR" => ([Keyword("flowchart"), Keyword("LR")], Mermaid(FLOWCHART)),
        "    a --> b" => ([Operator("-->")], Mermaid(FLOWCHART)),
        (Code, "stateDiagram-v2") => ([Keyword("stateDiagram-v2")], Mermaid(STATE)),
        (Code, "pie title Pets adopted") => (
            [Keyword("pie"), Keyword("title"), String("Pets adopted")],
            Mermaid(inside(Diagram::Pie)),
        ),
        (Code, "not a diagram") => [],
    }

    fn a_comment_a_directive_and_a_front_matter_come_before_the_diagram() {
        "---" => ([Comment("---")], Mermaid(State { diagram: Diagram::Unnamed, open: Open::Front })),
        "title: Edits" => (
            [Key("title"), String("Edits")],
            Mermaid(State { diagram: Diagram::Unnamed, open: Open::Front }),
        ),
        "---" => [Comment("---")],
        "%%{init: {\"theme\": \"dark\"}}%%" => [Decorator("%%{init: {\"theme\": \"dark\"}}%%")],
        "%%{" => ([Decorator("%%{")], Mermaid(State { diagram: Diagram::Unnamed, open: Open::Directive })),
        "}%%" => [Decorator("}%%")],
        "%% a comment" => [Comment("%% a comment")],
        "graph TD" => ([Keyword("graph"), Keyword("TD")], Mermaid(FLOWCHART)),
        "a --> b %% why" => ([Operator("-->"), Comment("%% why")], Mermaid(FLOWCHART)),
    }

    fn a_flowchart_colors_its_labels_and_links() {
        (Mermaid(FLOWCHART), "a[Start] --> b{Is it?}") => (
            [String("Start"), Operator("-->"), String("Is it?")],
            Mermaid(FLOWCHART),
        ),
        "b -->|Yes| c((Done))" => ([Operator("-->"), String("Yes"), String("Done")], Mermaid(FLOWCHART)),
        "c -.-> d[(Disk)] ==> e[/Slant\\]" => (
            [Operator("-.->"), String("Disk"), Operator("==>"), String("Slant")],
            Mermaid(FLOWCHART),
        ),
        "e -- edge text --> f>Flag]" => (
            [Operator("--"), String("edge text"), Operator("-->"), String("Flag")],
            Mermaid(FLOWCHART),
        ),
        "g[\"quoted (label)\"] & h --o i --x j <--> k ~~~ l" => (
            [
                String("\"quoted (label)\""), Operator("&"), Operator("--o"), Operator("--x"), Operator("<-->"),
                Operator("~~~"),
            ],
            Mermaid(FLOWCHART),
        ),
        "o--o x" => ([Operator("o--o")], Mermaid(FLOWCHART)),
        "my-node --> oxen" => ([Operator("-->")], Mermaid(FLOWCHART)),
    }

    fn a_quoted_label_may_span_lines() {
        (Mermaid(FLOWCHART), "a[\"`one") => (
            [String("\"`one")],
            Mermaid(State { diagram: Diagram::Flowchart, open: Open::Quoted }),
        ),
        "two`\"] --> b" => ([String("two`\""), Operator("-->")], Mermaid(FLOWCHART)),
    }

    fn a_flowchart_names_its_subgraphs_and_classes_and_colors_its_styles() {
        (Mermaid(FLOWCHART), "subgraph lex [Lexing]") => (
            [Keyword("subgraph"), Defined("lex"), String("Lexing")],
            Mermaid(FLOWCHART),
        ),
        "  direction TB" => ([Keyword("direction"), Keyword("TB")], Mermaid(FLOWCHART)),
        "end" => ([Keyword("end")], Mermaid(FLOWCHART)),
        "classDef hot fill:#f96,stroke-width:2px" => (
            [Keyword("classDef"), Class("hot"), Key("fill"), Number("#f96"), Key("stroke-width"), Number("2px")],
            Mermaid(FLOWCHART),
        ),
        "class a,b hot" => ([Keyword("class"), Class("hot")], Mermaid(FLOWCHART)),
        "a:::hot --> b" => ([Operator(":::"), Class("hot"), Operator("-->")], Mermaid(FLOWCHART)),
        "style a fill:#bbf" => ([Keyword("style"), Key("fill"), Number("#bbf")], Mermaid(FLOWCHART)),
        "click a href \"https://example.com\"" => (
            [Keyword("click"), Keyword("href"), String("\"https://example.com\"")],
            Mermaid(FLOWCHART),
        ),
        "a@{ shape: rect, label: \"Hi\" }" => (
            [Key("shape"), Key("label"), String("\"Hi\"")],
            Mermaid(FLOWCHART),
        ),
    }

    fn a_sequence_colors_its_participants_messages_and_blocks() {
        (Mermaid(SEQUENCE), "participant A as Alice") => (
            [Keyword("participant"), Defined("A"), Keyword("as")],
            Mermaid(SEQUENCE),
        ),
        "Alice->>+John: Hello, John" => ([Operator("->>+"), String("Hello, John")], Mermaid(SEQUENCE)),
        "John-->>-Alice: Hi" => ([Operator("-->>-"), String("Hi")], Mermaid(SEQUENCE)),
        "Alice-xJohn: lost" => ([Operator("-x"), String("lost")], Mermaid(SEQUENCE)),
        "Alice-)John: async" => ([Operator("-)"), String("async")], Mermaid(SEQUENCE)),
        "loop Every minute" => ([Keyword("loop"), String("Every minute")], Mermaid(SEQUENCE)),
        "Note right of John: Rational thoughts" => (
            [Keyword("Note"), Keyword("right"), Keyword("of"), String("Rational thoughts")],
            Mermaid(SEQUENCE),
        ),
        "end" => ([Keyword("end")], Mermaid(SEQUENCE)),
    }

    fn a_class_diagram_colors_its_classes_relations_and_annotations() {
        (Mermaid(CLASS), "class Animal {") => ([Keyword("class"), Type("Animal")], Mermaid(CLASS)),
        "  +int age" => ([], Mermaid(CLASS)),
        "<<interface>> Shape" => ([Decorator("<<interface>>")], Mermaid(CLASS)),
        "Animal <|-- Duck : extends" => ([Operator("<|--"), String("extends")], Mermaid(CLASS)),
        "Animal : +isMammal()" => ([], Mermaid(CLASS)),
        "a *-- b" => ([Operator("*--")], Mermaid(CLASS)),
        "a o-- b" => ([Operator("o--")], Mermaid(CLASS)),
        "a ..|> b" => ([Operator("..|>")], Mermaid(CLASS)),
    }

    fn a_state_diagram_colors_its_start_end_and_transitions() {
        (Mermaid(STATE), "[*] --> Still") => ([Builtin("[*]"), Operator("-->")], Mermaid(STATE)),
        "Still --> Moving : push" => ([Operator("-->"), String("push")], Mermaid(STATE)),
        "state fork <<fork>>" => ([Keyword("state"), Decorator("<<fork>>")], Mermaid(STATE)),
    }

    fn an_entity_relation_colors_its_cardinalities_and_keys() {
        (Mermaid(ER), "CUSTOMER ||--o{ ORDER : places") => (
            [Operator("||--o{"), String("places")],
            Mermaid(ER),
        ),
        "ORDER }|..|{ ITEM : has" => ([Operator("}|..|{"), String("has")], Mermaid(ER)),
        "string id PK \"the key\"" => ([Keyword("PK"), String("\"the key\"")], Mermaid(ER)),
        "string title" => ([], Mermaid(ER)),
    }

    fn a_gantt_colors_its_sections_tags_and_dates() {
        (Mermaid(GANTT), "dateFormat YYYY-MM-DD") => ([Keyword("dateFormat")], Mermaid(GANTT)),
        "section Design" => ([Keyword("section"), String("Design")], Mermaid(GANTT)),
        "Sketch :done, s1, 2024-01-06, 3d" => (
            [Keyword("done"), Number("2024-01-06"), Number("3d")],
            Mermaid(GANTT),
        ),
        "Build :after s1, 12:30" => ([Keyword("after"), Number("12:30")], Mermaid(GANTT)),
    }

    fn a_key_of_a_commit_or_a_requirement_is_colored() {
        (Mermaid(GIT), "commit id: \"Alpha\" type: HIGHLIGHT") => (
            [Keyword("commit"), Key("id"), String("\"Alpha\""), Key("type"), Keyword("HIGHLIGHT")],
            Mermaid(GIT),
        ),
        "cherry-pick id: \"A\"" => ([Keyword("cherry-pick"), Key("id"), String("\"A\"")], Mermaid(GIT)),
        "requirementDiagram" => ([], Mermaid(GIT)),
        (Code, "requirementDiagram") => (
            [Keyword("requirementDiagram")],
            Mermaid(inside(Diagram::Requirement)),
        ),
        "a - satisfies -> b" => (
            [Operator("-"), Keyword("satisfies"), Operator("->")],
            Mermaid(inside(Diagram::Requirement)),
        ),
    }

    fn the_other_diagrams_color_their_own_words() {
        (Code, "quadrantChart") => ([Keyword("quadrantChart")], Mermaid(inside(Diagram::Quadrant))),
        "quadrant-1 Expand" => ([Keyword("quadrant-1"), String("Expand")], Mermaid(inside(Diagram::Quadrant))),
        "x-axis Low --> High" => ([Keyword("x-axis"), Operator("-->")], Mermaid(inside(Diagram::Quadrant))),
        "A: [0.3, 0.6]" => ([Number("0.3"), Number("0.6")], Mermaid(inside(Diagram::Quadrant))),
        (Code, "C4Context") => ([Keyword("C4Context")], Mermaid(inside(Diagram::C4))),
        "Person(a, \"Customer\")" => ([Function("Person"), String("\"Customer\"")], Mermaid(inside(Diagram::C4))),
        (Code, "mindmap") => ([Keyword("mindmap")], Mermaid(inside(Diagram::Mindmap))),
        "  root((Ideas))" => ([String("Ideas")], Mermaid(inside(Diagram::Mindmap))),
        "    ::icon(fa fa-book)" => ([Decorator("::icon(fa fa-book)")], Mermaid(inside(Diagram::Mindmap))),
        (Code, "timeline") => ([Keyword("timeline")], Mermaid(inside(Diagram::Timeline))),
        "2004 : Facebook" => ([Number("2004"), String("Facebook")], Mermaid(inside(Diagram::Timeline))),
        (Code, "architecture-beta") => ([Keyword("architecture-beta")], Mermaid(inside(Diagram::Architecture))),
        "service db(database)[Data] in api" => (
            [Keyword("service"), String("database"), String("Data"), Keyword("in")],
            Mermaid(inside(Diagram::Architecture)),
        ),
    }
}
