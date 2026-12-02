use super::*;
use crate::tests::cases;

cases! {
    #![lang(Template(Handlebars, Html))]

    fn handlebars_colors_its_tags_over_the_html_around_them() {
        r#"<p class="{{kind}} x">{{format-date when "long" tz=zone}}</p>"# => [
            Keyword("p"), Decorator("class"), String("\""), Operator("{{"), Operator("}}"), String(" x\""),
            Operator("{{"), Function("format-date"), String(r#""long""#), Key("tz"), Operator("}}"), Keyword("p"),
        ],
    }

    fn handlebars_colors_blocks_partials_and_data() {
        "{{#each items as |item|}}{{@index}}{{this.name}}{{/each}}" => [
            Operator("{{"), Keyword("#each"), Keyword("as"), Operator("}}"), Operator("{{"), Builtin("@index"),
            Operator("}}"), Operator("{{"), Builtin("this"), Operator("}}"), Operator("{{"), Keyword("/each"),
            Operator("}}"),
        ],
        r#"{{~> layouts/main title=(t "home") ~}}"# => [
            Operator("{{~"), Operator(">"), Module("layouts/main"), Key("title"), Function("t"), String(r#""home""#),
            Operator("~}}"),
        ],
        "{{else if ready}}{{{body}}}{{../title}}" => [
            Operator("{{"), Keyword("else"), Keyword("if"), Operator("}}"), Operator("{{{"), Operator("}}}"),
            Operator("{{"), Operator("}}"),
        ],
    }

    fn a_handlebars_comment_spans_lines_and_may_hold_braces_between_dashes() {
        "<b>{{!-- a {{x}}" => (
            [Keyword("b"), Comment("{{!-- a {{x}}")],
            Template { tag: Some(State::Comment(Close::Dashes)), host: None },
        ),
        "b --}}<i>" => [Comment("b --}}"), Keyword("i")],
        "{{! note }}" => [Comment("{{! note }}")],
    }

    #[lang(Template(Handlebars, Text))]
    fn a_line_inside_a_handlebars_tag_may_start_with_an_angle_bracket() {
        "{{" => ([Operator("{{")], Template { tag: Some(State::Tag(Close::Braces)), host: None }),
        ">}}" => [Operator("}}")],
    }

    fn a_handlebars_raw_block_and_an_escaped_tag_are_the_hosts_text() {
        "{{{{raw}}}}{{x}}" => (
            [Operator("{{{{"), Keyword("raw"), Operator("}}}}")],
            Template { tag: Some(State::Raw(Close::RawBlock)), host: None },
        ),
        "<b>{{y}}</b>{{{{/raw}}}}{{z}}" => [
            Keyword("b"), Keyword("b"), Operator("{{{{"), Keyword("/raw"), Operator("}}}}"), Operator("{{"),
            Operator("}}"),
        ],
        r"\{{x}}" => [],
    }

    fn a_tag_inside_a_script_leaves_the_javascript_around_it() {
        "<script>" => ([Keyword("script")], Template { tag: None, host: Some(Html(crate::html::State::Script(None))) }),
        "let x = {{json data}}; // {{n}}" => (
            [
                Keyword("let"), Operator("="), Operator("{{"), Function("json"), Operator("}}"), Comment("// "),
                Operator("{{"), Operator("}}"),
            ],
            Template { tag: None, host: Some(Html(crate::html::State::Script(None))) },
        ),
        "</script>" => [Keyword("script")],
    }

    #[lang(Template(Jinja, Html))]
    fn jinja_colors_statements_expressions_filters_and_tests() {
        "{%- for x in items if x is not none -%}" => [
            Operator("{%-"), Keyword("for"), Keyword("in"), Keyword("if"), Keyword("is"), Keyword("not"),
            Keyword("none"), Operator("-%}"),
        ],
        r#"<a href="{{ url_for('tag', name=t) }}">{{ t.name|e|default("x") }}</a>"# => [
            Keyword("a"), Decorator("href"), String("\""), Operator("{{"), Function("url_for"), String("'tag'"),
            Operator("}}"), String("\""), Operator("{{"), Function("e").at(49), Function("default"), String(r#""x""#),
            Operator("}}"), Keyword("a"),
        ],
        "{% block title %}{{ loop.index + 1 }}{% endblock %}" => [
            Operator("{%"), Keyword("block"), Defined("title"), Operator("%}"), Operator("{{"), Builtin("loop"),
            Number("1"), Operator("}}"), Operator("{%"), Keyword("endblock"), Operator("%}"),
        ],
        "{{ a and not b }}" => [Operator("{{"), Keyword("and"), Keyword("not"), Operator("}}")],
    }

    #[lang(Template(Jinja, Html))]
    fn a_jinja_comment_spans_lines() {
        "<p>{# a" => ([Keyword("p"), Comment("{# a")], Template { tag: Some(State::Comment(Close::Hash)), host: None }),
        "<b> #}<i>" => [Comment("<b> #}"), Keyword("i")],
    }

    #[lang(Template(Jinja, Html))]
    fn a_jinja_raw_block_is_the_hosts_text_until_its_end() {
        "{% raw %}{{ x }}" => (
            [Operator("{%"), Keyword("raw"), Operator("%}")],
            Template { tag: Some(State::Raw(Close::EndRaw)), host: None },
        ),
        "<b>{{ y }}{%- endraw %}{{ z }}" => [
            Keyword("b"), Operator("{%-"), Keyword("endraw"), Operator("%}"), Operator("{{"), Operator("}}"),
        ],
    }

    #[lang(Template(Liquid, Html))]
    fn a_liquid_comment_block_is_a_comment_until_its_end() {
        "{% comment %}<b>" => (
            [Operator("{%"), Keyword("comment"), Operator("%}"), Comment("<b>")],
            Template { tag: Some(State::Comment(Close::EndComment)), host: None },
        ),
        "{{ x }}{% endcomment %}" => [Comment("{{ x }}"), Operator("{%"), Keyword("endcomment"), Operator("%}")],
        "{% # note %}" => [Operator("{%"), Comment("# note %}")],
    }

    #[lang(Template(Go, Yaml))]
    fn a_go_template_colors_actions_and_functions_over_yaml() {
        r#"  image: "{{ .Values.image }}:{{ .Chart.AppVersion | default "x" }}""# => [
            Key("image"), String("\""), Operator("{{"), Operator("}}"), String(":"), Operator("{{"),
            Function("default"), String(r#""x""#), Operator("}}"), String("\""),
        ],
        "{{- range $k, $v := .Values.env }}" => [Operator("{{-"), Keyword("range"), Operator("}}")],
        "{{- if and .A (gt (len .B) 0) -}}" => [
            Operator("{{-"), Keyword("if"), Function("and"), Function("gt"), Function("len"), Number("0"),
            Operator("-}}"),
        ],
    }

    #[lang(Template(Go, Yaml))]
    fn a_go_comment_takes_in_its_tag_and_spans_lines() {
        "{{/* a */}} b" => [Comment("{{/* a */}}"), String("b")],
        "{{- /*" => ([Comment("{{- /*")], Template { tag: Some(State::Comment(Close::Star)), host: None }),
        "note */ -}}" => [Comment("note */ -}}")],
    }

    #[lang(Template(Erb, Html))]
    fn erb_lexes_its_tags_as_ruby() {
        r#"<td class="<%= x.even? ? "a" : "b" %>"><%# note %></td>"# => [
            Keyword("td"), Decorator("class"), String("\""), Operator("<%="), String(r#""a""#), String(r#""b""#),
            Operator("%>"), String("\""), Comment("<%# note %>"), Keyword("td"),
        ],
        "<% items.each do |item| -%> <%% x" => [Operator("<%"), Keyword("do"), Operator("-%>")],
    }

    #[lang(Template(Erb, Html))]
    fn an_erb_tag_spans_lines() {
        "<% if a" => ([Operator("<%"), Keyword("if")], Template { tag: Some(State::Tag(Close::Angle)), host: None }),
        "  # note" => ([Comment("# note")], Template { tag: Some(State::Tag(Close::Angle)), host: None }),
        "%><b>" => [Operator("%>"), Keyword("b")],
    }

    #[lang(Template(Ejs, Html))]
    fn ejs_lexes_its_tags_as_javascript() {
        "<% if (n > 0) { _%><%- include('a') %>" => [
            Operator("<%"), Keyword("if"), Operator(">"), Number("0"), Operator("_%>"), Operator("<%-"),
            Function("include"), String("'a'"), Operator("%>"),
        ],
    }

    #[lang(Template(Jinja, Text))]
    fn a_template_of_plain_text_colors_only_its_tags() {
        "listen {{ port }}; # <b>" => [Operator("{{"), Operator("}}")],
    }

    fn a_template_carries_its_hosts_state_across_lines() {
        "<div class=\"{{a}}" => (
            [Keyword("div"), Decorator("class"), String("\""), Operator("{{"), Operator("}}")],
            Template { tag: None, host: Some(Html(crate::html::State::Tag { raw: None, quote: Some(b'"') })) },
        ),
        "b\">" => [String("b\"")],
    }

    #[lang(Markdown)]
    fn a_fence_of_a_template_colors_its_lines() {
        "```jinja" => (
            [Comment("```jinja")],
            Fence { mark: b'`', len: 3, lang: Some(Lang::Template(crate::Template::Jinja, Host::Html)), inner: Code },
        ),
        "{% if x %}<b>" => (
            [Operator("{%"), Keyword("if"), Operator("%}"), Keyword("b")],
            Fence { mark: b'`', len: 3, lang: Some(Lang::Template(crate::Template::Jinja, Host::Html)), inner: Code },
        ),
    }
}
