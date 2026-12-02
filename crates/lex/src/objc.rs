//! Objective-C and Objective-C++.

use crate::c::C;
use crate::{Carried, Lexer, Token, name_byte};

/// The facts about Objective-C that the line being lexed tells the C lexer.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Objc {
    /// Whether the line declares a method.
    method: bool,
}

impl Lexer<'_> {
    pub(crate) fn objc(&mut self, carried: Carried) -> Carried {
        let rest = self.text.trim_ascii_start();
        let method = carried == Carried::Code
            && matches!(rest.first(), Some(b'-' | b'+'))
            && rest.get(1..).unwrap_or_default().trim_ascii_start().first() == Some(&b'(');
        self.scan(C { objc: Some(Objc { method }) }, carried)
    }

    /// An `@` at `from`.
    pub(crate) fn objc_at(&mut self, from: usize) -> Option<Carried> {
        self.at += 1;
        match self.peek(0) {
            Some(b'"') => {
                self.at += 1;
                return self.c_quoted(from);
            }
            Some(b'0'..=b'9') => {
                self.number(b"'");
                self.push(from, Token::Number);
                return None;
            }
            Some(b) if name_byte(b) => {}
            _ => return None,
        }
        let start = self.at;
        let word = self.word();
        match word {
            "property" => {
                self.push(from, Token::Keyword);
                self.objc_attributes();
            }
            "import" => {
                self.push(from, Token::Keyword);
                self.objc_module();
            }
            word if directive(word) => self.push(from, Token::Keyword),
            // Another name after `@` is not Objective-C, so it is lexed as a name of C.
            _ => self.at = start,
        }
        None
    }

    /// Classifies a name of Objective-C at `from`, giving none where the C lexer colors it.
    pub(crate) fn objc_word(&mut self, from: usize, word: &str, objc: Objc) -> Option<Token> {
        let next = self.peek(0);
        // A selector's parts are each followed by a colon, and C++ writes two colons after a namespace instead.
        let part = next == Some(b':') && self.peek(1) != Some(b':');
        let token = match word {
            _ if objc.method && (part || self.objc_first_part(from)) => Token::Function,
            word if let Some(token) = token(word) => token,
            _ if next == Some(b'(') => return None,
            // A class or a protocol is named in camel case, and a macro or a constant is named in capitals.
            word if word.starts_with(|c: char| c.is_ascii_uppercase())
                && word.bytes().any(|b| b.is_ascii_lowercase()) =>
            {
                Token::Type
            }
            _ => return None,
        };
        Some(token)
    }

    /// Whether the name at `from` is the first part of a method's selector.
    ///
    /// A parameter's name also follows a `)`, but only after the colon of its part.
    fn objc_first_part(&self, from: usize) -> bool {
        let before = self.text.get(..from).unwrap_or_default();
        before.trim_ascii_end().last() == Some(&b')') && !before.contains(&b':')
    }

    /// The attributes in the parentheses after `@property`, such as `nonatomic` and `copy`.
    fn objc_attributes(&mut self) {
        let rest = self.text.get(self.at..).unwrap_or_default();
        let spaces = rest.len() - rest.trim_ascii_start().len();
        if rest.get(spaces) != Some(&b'(') {
            return;
        }
        self.at += spaces + 1;
        while let Some(b) = self.peek(0) {
            match b {
                b')' => {
                    self.at += 1;
                    return;
                }
                b'=' => {
                    self.at += 1;
                    self.skip_blanks();
                    while self.peek(0).is_some_and(|b| name_byte(b) || b == b':') {
                        self.at += 1;
                    }
                }
                b if name_byte(b) => {
                    let from = self.at;
                    if attribute(self.word()) {
                        self.push(from, Token::Keyword);
                    }
                }
                _ => self.step(),
            }
        }
    }

    /// Colors the dotted name of the module after `@import`.
    fn objc_module(&mut self) {
        self.skip_blanks();
        let from = self.at;
        while self.peek(0).is_some_and(|b| name_byte(b) || b == b'.') {
            self.at += 1;
        }
        if self.at > from {
            self.push(from, Token::Module);
        }
    }
}

/// Whether `word` after an `@` is an Objective-C directive or boxed constant.
fn directive(word: &str) -> bool {
    words! {word;
        "autoreleasepool" "available" "catch" "class" "compatibility_alias" "defs" "dynamic" "encode" "end" "finally"
        "implementation" "interface" "optional" "package" "private" "protected" "protocol" "public" "required"
        "selector" "synchronized" "synthesize" "throw" "try" "YES" "NO" "true" "false"
    }
}

/// Classifies a word that Objective-C adds to C, such as a qualifier.
///
/// A kind that the runtime or Foundation defines, such as `id` or `NSInteger`, is a type.
fn token(word: &str) -> Option<Token> {
    words! {word;
        Keyword: "in" "bycopy" "byref" "inout" "oneway" "nonnull" "nullable" "null_unspecified" "_Nonnull" "_Nullable"
            "_Null_unspecified" "__autoreleasing" "__block" "__bridge" "__bridge_retained" "__bridge_transfer"
            "__covariant" "__contravariant" "__kindof" "__strong" "__typeof__" "__unsafe_unretained" "__weak" "typeof"
            "YES" "NO" "nil" "Nil";
        Type: "id" "instancetype" "Class" "SEL" "IMP" "BOOL" "Protocol" "NSInteger" "NSUInteger" "CGFloat";
        Builtin: "self" "super";
    }
}

/// Whether `word` is an attribute of a property, as in `@property (nonatomic, copy)`.
fn attribute(word: &str) -> bool {
    words! {word;
        "assign" "atomic" "class" "copy" "direct" "getter" "nonatomic" "nonnull" "null_resettable" "null_unspecified"
        "nullable" "readonly" "readwrite" "retain" "setter" "strong" "unsafe_unretained" "weak"
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::cases;

    cases! {
        #![lang(ObjC)]

        fn an_interface_colors_its_directives_class_and_protocols() {
            "@interface Store : NSObject <NSCopying>" => [
                Keyword("@interface"), Type("Store"), Type("NSObject"), Operator("<"), Type("NSCopying"),
                Operator(">"),
            ],
            "@end" => [Keyword("@end")],
        }

        fn a_property_colors_its_attributes_but_not_the_method_of_its_getter() {
            "@property (nonatomic, copy, getter=isOn) NSString *name;" => [
                Keyword("@property"), Keyword("nonatomic"), Keyword("copy"), Keyword("getter"), Type("NSString"),
                Operator("*"),
            ],
            "[name copy];" => [],
        }

        fn a_method_declaration_colors_each_part_of_its_selector_and_not_its_parameters() {
            "- (void)setName:(nullable NSString *)name count:(NSInteger)count {" => [
                Operator("-"), Type("void"), Function("setName"), Keyword("nullable"), Type("NSString"),
                Operator("*"), Function("count"), Type("NSInteger"),
            ],
            "+ (instancetype)shared;" => [Operator("+"), Type("instancetype"), Function("shared")],
        }

        fn a_message_send_leaves_its_selector_plain() {
            "x = flag ? [self valueForKey:key] : nil;" => [
                Operator("="), Operator("?"), Builtin("self"), Keyword("nil"),
            ],
        }

        fn literals_take_their_at_sign() {
            r#"d = @{@"a": @1, @"b": @YES, @"c": @(n)};"# => [
                Operator("="), String("@\"a\""), Number("@1"), String("@\"b\""), Keyword("@YES"), String("@\"c\""),
            ],
            "x = @3.5;" => [Operator("="), Number("@3.5")],
        }

        fn an_at_sign_before_a_name_that_is_not_a_directive_leaves_the_name_to_c() {
            "@foo(x);" => [Function("foo")],
        }

        fn an_import_colors_its_header_or_its_module() {
            "#import <Foundation/Foundation.h>" => [Keyword("#import"), String("<Foundation/Foundation.h>")],
            "@import UIKit.UIView;" => [Keyword("@import"), Module("UIKit.UIView")],
        }

        fn a_call_to_a_capitalized_function_is_a_function_and_a_macro_in_capitals_a_constant() {
            r#"NSLog(@"x");"# => [Function("NSLog"), String(r#"@"x""#)],
            "NS_ASSUME_NONNULL_BEGIN" => [Number("NS_ASSUME_NONNULL_BEGIN")],
        }

        fn ownership_qualifiers_and_for_in_are_keywords() {
            "for (__weak id item in items) {" => [Keyword("for"), Keyword("__weak"), Type("id"), Keyword("in")],
        }

        fn a_string_continued_by_a_backslash_carries_into_the_next_line() {
            r#"s = @"one \"# => ([Operator("="), String("@\"one \\")], C(crate::c::State::Quoted)),
            "two\";" => [String("two\"")],
        }

        fn a_method_inside_a_block_comment_colors_nothing() {
            "/* a" => ([Comment("/* a")], C(crate::c::State::Block)),
            "- (void)run:(id)x */" => [Comment("- (void)run:(id)x */")],
        }
    }
}
