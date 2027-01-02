//! Code blocks: the language registry, a self-written generic
//! tokenizer for syntax highlighting, bracket/quote diagnostics,
//! completion candidates, fuzzy language search, and simple
//! node/edge parsing for mind-map and Graphviz diagrams.
//!
//! Everything here is pure text logic (no UI, no GPUI): the app
//! layer paints tokens with theme colours and draws diagrams
//! with native boxes and canvas lines. No webview anywhere.

use std::collections::HashMap;

/// What a fenced block renders as in the preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeKind {
    /// Ordinary source code: highlighted text.
    Code,
    /// Flowchart-like diagram (Mermaid / Graphviz / PlantUML):
    /// nodes and edges drawn as a graphic.
    Diagram,
    /// Mind map: an indented outline drawn as a tree graphic.
    Mindmap,
    /// Plain text: no highlighting, just the mono block.
    Plain,
}

/// One supported code-block language. The registry below is the
/// single source of truth for the language picker, the
/// highlighter, completion and diagnostics; adding a language is
/// one entry here and every surface picks it up.
#[derive(Debug, Clone, Copy)]
pub struct Language {
    /// Canonical fence info-string id (` ```rust `).
    pub id: &'static str,
    /// Display name in the picker.
    pub name: &'static str,
    /// Extra info-string spellings that resolve to this language.
    pub aliases: &'static [&'static str],
    /// File extensions (no dot) for search and detection.
    pub extensions: &'static [&'static str],
    /// Reserved words painted as keywords (and offered in
    /// completion).
    pub keywords: &'static [&'static str],
    /// Built-in type names painted as types.
    pub types: &'static [&'static str],
    /// Line-comment openers (`//`, `#`, `--`, …).
    pub line_comments: &'static [&'static str],
    /// Block-comment pairs (`/* */`, `<!-- -->`, …).
    pub block_comments: &'static [(&'static str, &'static str)],
    /// String delimiters. Multi-char delimiters (`"""`, `'''`)
    /// are matched before single-char ones.
    pub strings: &'static [&'static str],
    /// Snippet completions: (label, insert text). `$0` marks
    /// where the caret lands after insertion.
    pub snippets: &'static [(&'static str, &'static str)],
    pub kind: CodeKind,
    /// Keywords match case-insensitively (SQL, BASIC, Pascal…).
    pub case_insensitive: bool,
}

impl Language {
    const fn new(id: &'static str, name: &'static str) -> Self {
        Self {
            id,
            name,
            aliases: &[],
            extensions: &[],
            keywords: &[],
            types: &[],
            line_comments: &[],
            block_comments: &[],
            strings: &["\"", "'"],
            snippets: &[],
            kind: CodeKind::Code,
            case_insensitive: false,
        }
    }
    const fn aliases(mut self, v: &'static [&'static str]) -> Self {
        self.aliases = v;
        self
    }
    const fn ext(mut self, v: &'static [&'static str]) -> Self {
        self.extensions = v;
        self
    }
    const fn kw(mut self, v: &'static [&'static str]) -> Self {
        self.keywords = v;
        self
    }
    const fn types(mut self, v: &'static [&'static str]) -> Self {
        self.types = v;
        self
    }
    const fn line(mut self, v: &'static [&'static str]) -> Self {
        self.line_comments = v;
        self
    }
    const fn block(mut self, v: &'static [(&'static str, &'static str)]) -> Self {
        self.block_comments = v;
        self
    }
    const fn strings(mut self, v: &'static [&'static str]) -> Self {
        self.strings = v;
        self
    }
    const fn snippets(mut self, v: &'static [(&'static str, &'static str)]) -> Self {
        self.snippets = v;
        self
    }
    const fn kind(mut self, v: CodeKind) -> Self {
        self.kind = v;
        self
    }
    const fn ci(mut self) -> Self {
        self.case_insensitive = true;
        self
    }
}

// ---- Shared keyword families (languages extend by listing
// their own set when the family is not close enough) ----

const KW_C: &[&str] = &[
    "auto", "break", "case", "char", "const", "continue", "default", "do", "double", "else",
    "enum", "extern", "float", "for", "goto", "if", "inline", "int", "long", "register",
    "restrict", "return", "short", "signed", "sizeof", "static", "struct", "switch", "typedef",
    "union", "unsigned", "void", "volatile", "while", "_Bool", "_Complex", "_Generic",
];
const KW_CPP: &[&str] = &[
    "alignas",
    "alignof",
    "and",
    "auto",
    "bool",
    "break",
    "case",
    "catch",
    "char",
    "class",
    "concept",
    "const",
    "constexpr",
    "consteval",
    "constinit",
    "continue",
    "co_await",
    "co_return",
    "co_yield",
    "decltype",
    "default",
    "delete",
    "do",
    "double",
    "else",
    "enum",
    "explicit",
    "export",
    "extern",
    "false",
    "float",
    "for",
    "friend",
    "goto",
    "if",
    "inline",
    "int",
    "long",
    "mutable",
    "namespace",
    "new",
    "noexcept",
    "nullptr",
    "operator",
    "private",
    "protected",
    "public",
    "requires",
    "return",
    "short",
    "signed",
    "sizeof",
    "static",
    "static_assert",
    "struct",
    "switch",
    "template",
    "this",
    "throw",
    "true",
    "try",
    "typedef",
    "typeid",
    "typename",
    "union",
    "unsigned",
    "using",
    "virtual",
    "void",
    "volatile",
    "while",
];
const KW_JAVA: &[&str] = &[
    "abstract",
    "assert",
    "boolean",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extends",
    "final",
    "finally",
    "float",
    "for",
    "goto",
    "if",
    "implements",
    "import",
    "instanceof",
    "int",
    "interface",
    "long",
    "native",
    "new",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "short",
    "static",
    "strictfp",
    "super",
    "switch",
    "synchronized",
    "this",
    "throw",
    "throws",
    "transient",
    "try",
    "void",
    "volatile",
    "while",
    "var",
    "record",
    "sealed",
    "permits",
    "yield",
    "true",
    "false",
    "null",
];
const KW_JS: &[&str] = &[
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "import",
    "in",
    "instanceof",
    "let",
    "new",
    "null",
    "of",
    "return",
    "static",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "undefined",
    "var",
    "void",
    "while",
    "yield",
    "get",
    "set",
    "from",
    "as",
];
const KW_TS: &[&str] = &[
    "abstract",
    "any",
    "as",
    "async",
    "await",
    "boolean",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "declare",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "implements",
    "import",
    "in",
    "infer",
    "instanceof",
    "interface",
    "is",
    "keyof",
    "let",
    "namespace",
    "never",
    "new",
    "null",
    "number",
    "object",
    "of",
    "private",
    "protected",
    "public",
    "readonly",
    "return",
    "static",
    "string",
    "super",
    "switch",
    "symbol",
    "this",
    "throw",
    "true",
    "try",
    "type",
    "typeof",
    "undefined",
    "unknown",
    "var",
    "void",
    "while",
    "yield",
    "from",
];
const KW_PY: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield", "match", "case", "self", "print",
];
const KW_RUST: &[&str] = &[
    "as",
    "async",
    "await",
    "break",
    "const",
    "continue",
    "crate",
    "dyn",
    "else",
    "enum",
    "extern",
    "false",
    "fn",
    "for",
    "if",
    "impl",
    "in",
    "let",
    "loop",
    "match",
    "mod",
    "move",
    "mut",
    "pub",
    "ref",
    "return",
    "self",
    "Self",
    "static",
    "struct",
    "super",
    "trait",
    "true",
    "type",
    "unsafe",
    "use",
    "where",
    "while",
    "macro_rules",
];
const KW_GO: &[&str] = &[
    "break",
    "case",
    "chan",
    "const",
    "continue",
    "default",
    "defer",
    "else",
    "fallthrough",
    "for",
    "func",
    "go",
    "goto",
    "if",
    "import",
    "interface",
    "map",
    "package",
    "range",
    "return",
    "select",
    "struct",
    "switch",
    "type",
    "var",
    "true",
    "false",
    "nil",
    "iota",
];
const KW_SQL: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "INSERT",
    "INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE",
    "CREATE",
    "TABLE",
    "DROP",
    "ALTER",
    "ADD",
    "COLUMN",
    "INDEX",
    "VIEW",
    "JOIN",
    "LEFT",
    "RIGHT",
    "INNER",
    "OUTER",
    "FULL",
    "CROSS",
    "ON",
    "GROUP",
    "BY",
    "ORDER",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "UNION",
    "ALL",
    "DISTINCT",
    "AS",
    "AND",
    "OR",
    "NOT",
    "NULL",
    "IS",
    "IN",
    "LIKE",
    "BETWEEN",
    "EXISTS",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
    "END",
    "PRIMARY",
    "KEY",
    "FOREIGN",
    "REFERENCES",
    "UNIQUE",
    "CHECK",
    "DEFAULT",
    "CONSTRAINT",
    "BEGIN",
    "COMMIT",
    "ROLLBACK",
    "TRANSACTION",
    "GRANT",
    "REVOKE",
    "WITH",
    "RECURSIVE",
    "OVER",
    "PARTITION",
    "ROW_NUMBER",
    "COUNT",
    "SUM",
    "AVG",
    "MAX",
    "MIN",
    "CAST",
    "COALESCE",
    "NULLIF",
];
const KW_SHELL: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac",
    "function", "return", "break", "continue", "in", "echo", "export", "local", "readonly",
    "declare", "typeset", "set", "unset", "shift", "source", "alias", "unalias", "test", "exit",
    "exec", "eval", "trap", "select", "time", "coproc",
];
const KW_RUBY: &[&str] = &[
    "alias",
    "and",
    "begin",
    "BEGIN",
    "break",
    "case",
    "class",
    "def",
    "defined",
    "do",
    "else",
    "elsif",
    "end",
    "END",
    "ensure",
    "false",
    "for",
    "if",
    "in",
    "module",
    "next",
    "nil",
    "not",
    "or",
    "redo",
    "rescue",
    "retry",
    "return",
    "self",
    "super",
    "then",
    "true",
    "undef",
    "unless",
    "until",
    "when",
    "while",
    "yield",
    "require",
    "attr_accessor",
    "puts",
];
const KW_PHP: &[&str] = &[
    "abstract",
    "and",
    "array",
    "as",
    "break",
    "callable",
    "case",
    "catch",
    "class",
    "clone",
    "const",
    "continue",
    "declare",
    "default",
    "do",
    "echo",
    "else",
    "elseif",
    "empty",
    "enddeclare",
    "endfor",
    "endforeach",
    "endif",
    "endswitch",
    "endwhile",
    "extends",
    "final",
    "finally",
    "fn",
    "for",
    "foreach",
    "function",
    "global",
    "goto",
    "if",
    "implements",
    "include",
    "include_once",
    "instanceof",
    "insteadof",
    "interface",
    "isset",
    "list",
    "match",
    "namespace",
    "new",
    "or",
    "print",
    "private",
    "protected",
    "public",
    "require",
    "require_once",
    "return",
    "static",
    "switch",
    "throw",
    "trait",
    "try",
    "unset",
    "use",
    "var",
    "while",
    "xor",
    "yield",
    "true",
    "false",
    "null",
];
const KW_SWIFT: &[&str] = &[
    "associatedtype",
    "class",
    "deinit",
    "enum",
    "extension",
    "fileprivate",
    "func",
    "import",
    "init",
    "inout",
    "internal",
    "let",
    "open",
    "operator",
    "private",
    "precedencegroup",
    "protocol",
    "public",
    "rethrows",
    "static",
    "struct",
    "subscript",
    "typealias",
    "var",
    "break",
    "case",
    "continue",
    "default",
    "defer",
    "do",
    "else",
    "fallthrough",
    "for",
    "guard",
    "if",
    "in",
    "repeat",
    "return",
    "switch",
    "where",
    "while",
    "as",
    "Any",
    "catch",
    "false",
    "is",
    "nil",
    "super",
    "self",
    "Self",
    "throw",
    "throws",
    "true",
    "try",
    "async",
    "await",
    "actor",
    "some",
    "any",
];
const KW_KOTLIN: &[&str] = &[
    "as",
    "break",
    "class",
    "continue",
    "do",
    "else",
    "false",
    "for",
    "fun",
    "if",
    "in",
    "interface",
    "is",
    "null",
    "object",
    "package",
    "return",
    "super",
    "this",
    "throw",
    "true",
    "try",
    "typealias",
    "typeof",
    "val",
    "var",
    "when",
    "while",
    "by",
    "catch",
    "constructor",
    "delegate",
    "dynamic",
    "field",
    "finally",
    "get",
    "import",
    "init",
    "param",
    "property",
    "receiver",
    "set",
    "setparam",
    "where",
    "actual",
    "abstract",
    "annotation",
    "companion",
    "const",
    "crossinline",
    "data",
    "enum",
    "expect",
    "external",
    "final",
    "infix",
    "inline",
    "inner",
    "internal",
    "lateinit",
    "noinline",
    "open",
    "operator",
    "out",
    "override",
    "private",
    "protected",
    "public",
    "reified",
    "sealed",
    "suspend",
    "tailrec",
    "vararg",
];
const KW_SCALA: &[&str] = &[
    "abstract",
    "case",
    "catch",
    "class",
    "def",
    "do",
    "else",
    "extends",
    "false",
    "final",
    "finally",
    "for",
    "forSome",
    "if",
    "implicit",
    "import",
    "lazy",
    "match",
    "new",
    "null",
    "object",
    "override",
    "package",
    "private",
    "protected",
    "return",
    "sealed",
    "super",
    "this",
    "throw",
    "trait",
    "try",
    "true",
    "type",
    "val",
    "var",
    "while",
    "with",
    "yield",
    "given",
    "enum",
    "export",
    "extension",
    "inline",
    "opaque",
    "open",
    "transparent",
    "using",
];
const KW_HASKELL: &[&str] = &[
    "as",
    "case",
    "class",
    "data",
    "default",
    "deriving",
    "do",
    "else",
    "foreign",
    "if",
    "import",
    "in",
    "infix",
    "infixl",
    "infixr",
    "instance",
    "let",
    "module",
    "newtype",
    "of",
    "qualified",
    "then",
    "type",
    "where",
    "forall",
    "mdo",
    "proc",
    "rec",
    "pattern",
    "family",
    "role",
    "static",
    "True",
    "False",
    "Nothing",
    "Just",
];
const KW_LUA: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in",
    "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while", "print",
    "require", "pairs", "ipairs", "tostring", "tonumber",
];
const KW_PERL: &[&str] = &[
    "my", "our", "local", "sub", "return", "if", "elsif", "else", "unless", "while", "until",
    "for", "foreach", "next", "last", "redo", "goto", "use", "require", "package", "print", "say",
    "die", "warn", "eval", "BEGIN", "END", "given", "when", "default", "state", "shift", "push",
    "pop", "split", "join", "scalar", "defined", "undef", "bless", "tie",
];
const KW_HTML: &[&str] = &[
    "html",
    "head",
    "body",
    "div",
    "span",
    "p",
    "a",
    "img",
    "ul",
    "ol",
    "li",
    "table",
    "thead",
    "tbody",
    "tr",
    "td",
    "th",
    "form",
    "input",
    "button",
    "select",
    "option",
    "textarea",
    "label",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "footer",
    "nav",
    "main",
    "section",
    "article",
    "aside",
    "script",
    "style",
    "link",
    "meta",
    "title",
    "br",
    "hr",
    "strong",
    "em",
    "code",
    "pre",
    "blockquote",
    "figure",
    "figcaption",
    "video",
    "audio",
    "source",
    "canvas",
    "svg",
    "path",
    "template",
    "slot",
];
const KW_CSS: &[&str] = &[
    "color",
    "background",
    "background-color",
    "display",
    "position",
    "top",
    "left",
    "right",
    "bottom",
    "width",
    "height",
    "margin",
    "padding",
    "border",
    "border-radius",
    "font-size",
    "font-family",
    "font-weight",
    "line-height",
    "text-align",
    "flex",
    "grid",
    "gap",
    "align-items",
    "justify-content",
    "overflow",
    "opacity",
    "cursor",
    "transition",
    "transform",
    "animation",
    "box-shadow",
    "z-index",
    "content",
    "media",
    "import",
    "keyframes",
    "root",
    "hover",
    "focus",
    "active",
    "before",
    "after",
    "important",
    "var",
    "calc",
    "rgb",
    "rgba",
    "hsl",
    "url",
];
const KW_YAML: &[&str] = &["true", "false", "null", "yes", "no", "on", "off"];
const KW_TOML: &[&str] = &["true", "false"];
const KW_JSON: &[&str] = &["true", "false", "null"];
const KW_MERMAID: &[&str] = &[
    "graph",
    "flowchart",
    "sequenceDiagram",
    "classDiagram",
    "stateDiagram",
    "erDiagram",
    "gantt",
    "pie",
    "journey",
    "gitGraph",
    "mindmap",
    "timeline",
    "participant",
    "actor",
    "note",
    "loop",
    "alt",
    "opt",
    "par",
    "and",
    "else",
    "end",
    "subgraph",
    "direction",
    "class",
    "click",
    "style",
    "linkStyle",
    "title",
    "section",
    "dateFormat",
    "axisFormat",
    "TD",
    "TB",
    "BT",
    "LR",
    "RL",
];
const KW_DOT: &[&str] = &[
    "digraph",
    "graph",
    "strict",
    "subgraph",
    "node",
    "edge",
    "label",
    "shape",
    "color",
    "style",
    "rankdir",
    "bgcolor",
    "fontname",
    "fontsize",
    "arrowhead",
    "arrowtail",
    "dir",
    "weight",
    "cluster",
    "rank",
    "same",
    "min",
    "max",
    "source",
    "sink",
];
const KW_MINDMAP: &[&str] = &["root", "mindmap"];
const TYPES_COMMON: &[&str] = &[
    "String", "str", "int", "float", "double", "bool", "boolean", "char", "byte", "long", "short",
    "void", "Object", "List", "Map", "Set", "Array", "Vec", "Option", "Result", "Box", "i8", "i16",
    "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize", "f32", "f64",
    "char16_t", "size_t", "uint8_t", "uint16_t", "uint32_t", "uint64_t", "int8_t", "int16_t",
    "int32_t", "int64_t",
];
const C_COMMENTS: &[&str] = &["//"];
const C_BLOCK: &[(&str, &str)] = &[("/*", "*/")];
const HASH_COMMENT: &[&str] = &["#"];
const DASH_COMMENT: &[&str] = &["--"];
const SEMI_COMMENT: &[&str] = &[";"];
const PERCENT_COMMENT: &[&str] = &["%"];
const HTML_BLOCK: &[(&str, &str)] = &[("<!--", "-->")];
const STR_DQ: &[&str] = &["\""];
const STR_DQ_SQ_BT: &[&str] = &["\"", "'", "`"];
const STR_PY: &[&str] = &["\"\"\"", "'''", "\"", "'"];

/// Every supported language, in picker order (common first, then
/// the long tail alphabetically by family). The picker lists all
/// of them — search filters, nothing is hidden.
pub static LANGUAGES: &[Language] = &[
    Language::new("text", "纯文本 Plain Text")
        .aliases(&["plain", "plaintext", "txt", ""])
        .ext(&["txt", "text"])
        .strings(&[])
        .kind(CodeKind::Plain),
    Language::new("markdown", "Markdown")
        .aliases(&["md", "mkd"])
        .ext(&["md", "markdown", "mdx"])
        .kw(&["#", "##", "###", "-", "*", ">", "```"])
        .line(HASH_COMMENT)
        .block(HTML_BLOCK),
    Language::new("mermaid", "Mermaid 流程图/时序图")
        .aliases(&["mmd"])
        .ext(&["mmd", "mermaid"])
        .kw(KW_MERMAID)
        .line(&["%%"])
        .snippets(&[
            ("flowchart", "flowchart TD\n    A[开始] --> B{判断}\n    B -->|是| C[处理]\n    B -->|否| D[结束]\n    $0"),
            ("sequence", "sequenceDiagram\n    participant A as 甲\n    participant B as 乙\n    A->>B: 消息\n    B-->>A: 回复\n    $0"),
            ("subgraph", "subgraph 组名\n    $0\nend"),
        ])
        .kind(CodeKind::Diagram),
    Language::new("mindmap", "思维导图 Mind Map")
        .aliases(&["mind-map", "markmap", "思维导图"])
        .ext(&["mm", "mindmap"])
        .kw(KW_MINDMAP)
        .line(HASH_COMMENT)
        .snippets(&[("root", "中心主题\n  分支一\n    子项\n  分支二\n    子项\n$0")])
        .kind(CodeKind::Mindmap),
    Language::new("graphviz", "Graphviz DOT 流程图")
        .aliases(&["dot", "gv"])
        .ext(&["dot", "gv"])
        .kw(KW_DOT)
        .line(&["//", "#"])
        .block(C_BLOCK)
        .snippets(&[
            ("digraph", "digraph G {\n    rankdir=LR;\n    A [label=\"开始\"];\n    B [label=\"处理\"];\n    A -> B;\n    $0\n}"),
            ("node", "node [shape=box, style=rounded];\n$0"),
        ])
        .kind(CodeKind::Diagram),
    Language::new("plantuml", "PlantUML")
        .aliases(&["puml", "uml"])
        .ext(&["puml", "plantuml"])
        .kw(&["@startuml", "@enduml", "participant", "actor", "database", "entity", "control", "boundary", "collections", "queue", "activate", "deactivate", "note", "left", "right", "of", "as", "autonumber", "title", "skinparam", "if", "then", "else", "endif", "while", "endwhile", "repeat", "fork", "again", "end", "start", "stop", "class", "interface", "enum", "abstract", "extends", "implements"])
        .line(&["'"])
        .block(&[("/'", "'/")])
        .kind(CodeKind::Diagram),
    Language::new("sql", "SQL")
        .aliases(&["structured-query-language"])
        .ext(&["sql", "ddl", "dml"])
        .kw(KW_SQL)
        .types(&["INT", "INTEGER", "BIGINT", "SMALLINT", "VARCHAR", "CHAR", "TEXT", "DATE", "DATETIME", "TIMESTAMP", "BOOLEAN", "DECIMAL", "NUMERIC", "FLOAT", "DOUBLE", "BLOB", "JSON", "UUID", "SERIAL"])
        .line(DASH_COMMENT)
        .block(C_BLOCK)
        .strings(&["'", "\"", "`"])
        .snippets(&[
            ("select", "SELECT $0\nFROM 表名\nWHERE 条件;"),
            ("insert", "INSERT INTO 表名 (列1, 列2)\nVALUES ($0);"),
            ("update", "UPDATE 表名\nSET 列 = 值\nWHERE $0;"),
            ("delete", "DELETE FROM 表名\nWHERE $0;"),
            ("create table", "CREATE TABLE 表名 (\n    id INT PRIMARY KEY,\n    $0\n);"),
            ("join", "SELECT *\nFROM a\nJOIN b ON a.id = b.a_id\nWHERE $0;"),
        ])
        .ci(),
    Language::new("mysql", "MySQL").ext(&["mysql"]).kw(KW_SQL).line(&["--", "#"]).block(C_BLOCK).strings(&["'", "\"", "`"]).ci(),
    Language::new("postgresql", "PostgreSQL").aliases(&["postgres", "pgsql"]).ext(&["pgsql"]).kw(KW_SQL).line(DASH_COMMENT).block(C_BLOCK).strings(&["'", "\"", "$$"]).ci(),
    Language::new("sqlite", "SQLite").ext(&["sqlite"]).kw(KW_SQL).line(DASH_COMMENT).block(C_BLOCK).strings(&["'", "\"", "`"]).ci(),
    Language::new("plsql", "PL/SQL").aliases(&["oracle-sql"]).ext(&["pls", "plsql"]).kw(&["DECLARE", "BEGIN", "END", "EXCEPTION", "WHEN", "THEN", "IF", "ELSIF", "ELSE", "LOOP", "FOR", "WHILE", "PROCEDURE", "FUNCTION", "RETURN", "IS", "AS", "CURSOR", "OPEN", "FETCH", "CLOSE", "RAISE", "NULL", "SELECT", "INTO", "FROM", "WHERE", "INSERT", "UPDATE", "DELETE", "COMMIT", "ROLLBACK", "PACKAGE", "BODY", "TRIGGER", "TYPE", "RECORD", "TABLE", "INDEX", "BY", "ROWTYPE"]).line(DASH_COMMENT).block(C_BLOCK).ci(),
    Language::new("tsql", "T-SQL (SQL Server)").aliases(&["mssql", "sqlserver"]).ext(&["tsql"]).kw(KW_SQL).line(DASH_COMMENT).block(C_BLOCK).strings(&["'", "\""]).ci(),
    Language::new("soql", "SOQL (Salesforce)").kw(KW_SQL).line(DASH_COMMENT).block(C_BLOCK).ci(),
    Language::new("rust", "Rust")
        .aliases(&["rs"])
        .ext(&["rs"])
        .kw(KW_RUST)
        .types(TYPES_COMMON)
        .line(C_COMMENTS)
        .block(C_BLOCK)
        .snippets(&[
            ("fn", "fn name() {\n    $0\n}"),
            ("main", "fn main() {\n    $0\n}"),
            ("struct", "struct Name {\n    $0\n}"),
            ("impl", "impl Name {\n    $0\n}"),
            ("match", "match value {\n    _ => $0,\n}"),
            ("for", "for item in items {\n    $0\n}"),
            ("println!", "println!(\"$0\");"),
            ("test", "#[test]\nfn test_name() {\n    $0\n}"),
        ]),
    Language::new("python", "Python")
        .aliases(&["py", "python3"])
        .ext(&["py", "pyi", "pyw"])
        .kw(KW_PY)
        .types(&["int", "float", "str", "bool", "list", "dict", "set", "tuple", "bytes", "object", "None"])
        .line(HASH_COMMENT)
        .strings(STR_PY)
        .snippets(&[
            ("def", "def name():\n    $0"),
            ("class", "class Name:\n    def __init__(self):\n        $0"),
            ("if", "if condition:\n    $0"),
            ("for", "for item in items:\n    $0"),
            ("while", "while condition:\n    $0"),
            ("try", "try:\n    $0\nexcept Exception as e:\n    pass"),
            ("main", "if __name__ == \"__main__\":\n    $0"),
            ("print", "print($0)"),
        ]),
    Language::new("javascript", "JavaScript")
        .aliases(&["js", "node", "mjs", "cjs"])
        .ext(&["js", "mjs", "cjs"])
        .kw(KW_JS)
        .line(C_COMMENTS)
        .block(C_BLOCK)
        .strings(STR_DQ_SQ_BT)
        .snippets(&[
            ("function", "function name() {\n    $0\n}"),
            ("arrow", "const name = () => {\n    $0\n};"),
            ("if", "if (condition) {\n    $0\n}"),
            ("for", "for (const item of items) {\n    $0\n}"),
            ("console.log", "console.log($0);"),
            ("class", "class Name {\n    constructor() {\n        $0\n    }\n}"),
            ("try", "try {\n    $0\n} catch (error) {\n}"),
        ]),
    Language::new("typescript", "TypeScript")
        .aliases(&["ts"])
        .ext(&["ts", "mts", "cts"])
        .kw(KW_TS)
        .line(C_COMMENTS)
        .block(C_BLOCK)
        .strings(STR_DQ_SQ_BT)
        .snippets(&[
            ("function", "function name(): void {\n    $0\n}"),
            ("interface", "interface Name {\n    $0\n}"),
            ("type", "type Name = $0;"),
            ("class", "class Name {\n    $0\n}"),
            ("arrow", "const name = (): void => {\n    $0\n};"),
        ]),
    Language::new("jsx", "JSX (React)").ext(&["jsx"]).kw(KW_JS).line(C_COMMENTS).block(C_BLOCK).strings(STR_DQ_SQ_BT),
    Language::new("tsx", "TSX (React + TS)").ext(&["tsx"]).kw(KW_TS).line(C_COMMENTS).block(C_BLOCK).strings(STR_DQ_SQ_BT),
    Language::new("java", "Java")
        .ext(&["java"])
        .kw(KW_JAVA)
        .types(TYPES_COMMON)
        .line(C_COMMENTS)
        .block(C_BLOCK)
        .snippets(&[
            ("main", "public static void main(String[] args) {\n    $0\n}"),
            ("class", "public class Name {\n    $0\n}"),
            ("sout", "System.out.println($0);"),
            ("for", "for (int i = 0; i < n; i++) {\n    $0\n}"),
            ("if", "if (condition) {\n    $0\n}"),
            ("try", "try {\n    $0\n} catch (Exception e) {\n}"),
        ]),
    Language::new("c", "C")
        .aliases(&["h"])
        .ext(&["c", "h"])
        .kw(KW_C)
        .types(TYPES_COMMON)
        .line(C_COMMENTS)
        .block(C_BLOCK)
        .snippets(&[
            ("main", "int main(void) {\n    $0\n    return 0;\n}"),
            ("include", "#include <$0>"),
            ("printf", "printf(\"$0\\n\");"),
            ("for", "for (int i = 0; i < n; i++) {\n    $0\n}"),
            ("struct", "struct Name {\n    $0\n};"),
        ]),
    Language::new("cpp", "C++")
        .aliases(&["c++", "cxx", "cc", "hpp"])
        .ext(&["cpp", "cc", "cxx", "hpp", "hh", "hxx"])
        .kw(KW_CPP)
        .types(TYPES_COMMON)
        .line(C_COMMENTS)
        .block(C_BLOCK)
        .snippets(&[
            ("main", "int main() {\n    $0\n    return 0;\n}"),
            ("include", "#include <$0>"),
            ("cout", "std::cout << $0 << std::endl;"),
            ("class", "class Name {\npublic:\n    $0\n};"),
            ("for", "for (const auto& item : items) {\n    $0\n}"),
            ("namespace", "namespace name {\n$0\n}"),
        ]),
    Language::new("csharp", "C#")
        .aliases(&["c#", "cs", "dotnet"])
        .ext(&["cs", "csx"])
        .kw(&["abstract", "as", "base", "bool", "break", "byte", "case", "catch", "char", "checked", "class", "const", "continue", "decimal", "default", "delegate", "do", "double", "else", "enum", "event", "explicit", "extern", "false", "finally", "fixed", "float", "for", "foreach", "goto", "if", "implicit", "in", "int", "interface", "internal", "is", "lock", "long", "namespace", "new", "null", "object", "operator", "out", "override", "params", "private", "protected", "public", "readonly", "ref", "return", "sbyte", "sealed", "short", "sizeof", "stackalloc", "static", "string", "struct", "switch", "this", "throw", "true", "try", "typeof", "uint", "ulong", "unchecked", "unsafe", "ushort", "using", "virtual", "void", "volatile", "while", "async", "await", "var", "record", "init", "required", "scoped"])
        .line(C_COMMENTS)
        .block(C_BLOCK)
        .strings(&["\"", "'", "@\"", "$\""])
        .snippets(&[
            ("cw", "Console.WriteLine($0);"),
            ("class", "public class Name\n{\n    $0\n}"),
            ("foreach", "foreach (var item in items)\n{\n    $0\n}"),
        ]),
    Language::new("go", "Go")
        .aliases(&["golang"])
        .ext(&["go"])
        .kw(KW_GO)
        .types(&["bool", "byte", "complex64", "complex128", "error", "float32", "float64", "int", "int8", "int16", "int32", "int64", "rune", "string", "uint", "uint8", "uint16", "uint32", "uint64", "uintptr", "any"])
        .line(C_COMMENTS)
        .block(C_BLOCK)
        .strings(&["\"", "'", "`"])
        .snippets(&[
            ("main", "package main\n\nfunc main() {\n\t$0\n}"),
            ("func", "func name() {\n\t$0\n}"),
            ("if err", "if err != nil {\n\treturn err\n}\n$0"),
            ("for range", "for _, item := range items {\n\t$0\n}"),
            ("struct", "type Name struct {\n\t$0\n}"),
        ]),
    Language::new("php", "PHP")
        .ext(&["php", "phtml"])
        .kw(KW_PHP)
        .line(&["//", "#"])
        .block(C_BLOCK)
        .snippets(&[("echo", "echo $0;"), ("function", "function name() {\n    $0\n}"), ("foreach", "foreach ($items as $item) {\n    $0\n}")]),
    Language::new("ruby", "Ruby")
        .aliases(&["rb"])
        .ext(&["rb", "rake", "gemspec"])
        .kw(KW_RUBY)
        .line(HASH_COMMENT)
        .block(&[("=begin", "=end")])
        .snippets(&[("def", "def name\n  $0\nend"), ("class", "class Name\n  $0\nend"), ("each", "items.each do |item|\n  $0\nend")]),
    Language::new("swift", "Swift").ext(&["swift"]).kw(KW_SWIFT).line(C_COMMENTS).block(C_BLOCK)
        .snippets(&[("func", "func name() {\n    $0\n}"), ("struct", "struct Name {\n    $0\n}"), ("guard", "guard condition else { return }\n$0")]),
    Language::new("kotlin", "Kotlin").aliases(&["kt", "kts"]).ext(&["kt", "kts"]).kw(KW_KOTLIN).line(C_COMMENTS).block(C_BLOCK)
        .snippets(&[("fun", "fun name() {\n    $0\n}"), ("main", "fun main() {\n    $0\n}"), ("when", "when (value) {\n    else -> $0\n}")]),
    Language::new("scala", "Scala").ext(&["scala", "sc"]).kw(KW_SCALA).line(C_COMMENTS).block(C_BLOCK),
    Language::new("dart", "Dart").ext(&["dart"]).kw(&["abstract", "as", "assert", "async", "await", "break", "case", "catch", "class", "const", "continue", "covariant", "default", "deferred", "do", "dynamic", "else", "enum", "export", "extends", "extension", "external", "factory", "false", "final", "finally", "for", "Function", "get", "hide", "if", "implements", "import", "in", "interface", "is", "late", "library", "mixin", "new", "null", "of", "on", "operator", "part", "required", "rethrow", "return", "sealed", "set", "show", "static", "super", "switch", "sync", "this", "throw", "true", "try", "type", "typedef", "var", "void", "when", "while", "with", "yield"]).line(C_COMMENTS).block(C_BLOCK),
    Language::new("r", "R").ext(&["r", "rmd"]).kw(&["if", "else", "repeat", "while", "function", "for", "in", "next", "break", "TRUE", "FALSE", "NULL", "Inf", "NaN", "NA", "library", "require", "data.frame", "c", "list", "matrix", "print", "summary", "plot"]).line(HASH_COMMENT),
    Language::new("julia", "Julia").aliases(&["jl"]).ext(&["jl"]).kw(&["baremodule", "begin", "break", "catch", "const", "continue", "do", "else", "elseif", "end", "export", "false", "finally", "for", "function", "global", "if", "import", "let", "local", "macro", "module", "nothing", "quote", "return", "struct", "true", "try", "using", "while", "abstract", "mutable", "primitive", "where", "in", "isa"]).line(HASH_COMMENT).block(&[("#=", "=#")]),
    Language::new("lua", "Lua").ext(&["lua"]).kw(KW_LUA).line(DASH_COMMENT).block(&[("--[[", "]]")]),
    Language::new("perl", "Perl").aliases(&["pl"]).ext(&["pl", "pm"]).kw(KW_PERL).line(HASH_COMMENT).block(&[("=pod", "=cut")]),
    Language::new("haskell", "Haskell").aliases(&["hs"]).ext(&["hs", "lhs"]).kw(KW_HASKELL).line(DASH_COMMENT).block(&[("{-", "-}")]),
    Language::new("ocaml", "OCaml").aliases(&["ml"]).ext(&["ml", "mli"]).kw(&["and", "as", "assert", "begin", "class", "constraint", "do", "done", "downto", "else", "end", "exception", "external", "false", "for", "fun", "function", "functor", "if", "in", "include", "inherit", "initializer", "lazy", "let", "match", "method", "module", "mutable", "new", "nonrec", "object", "of", "open", "or", "private", "rec", "sig", "struct", "then", "to", "true", "try", "type", "val", "virtual", "when", "while", "with"]).block(&[("(*", "*)")]),
    Language::new("fsharp", "F#").aliases(&["f#", "fs"]).ext(&["fs", "fsx", "fsi"]).kw(&["abstract", "and", "as", "assert", "base", "begin", "class", "default", "delegate", "do", "done", "downcast", "downto", "elif", "else", "end", "exception", "extern", "false", "finally", "fixed", "for", "fun", "function", "global", "if", "in", "inherit", "inline", "interface", "internal", "lazy", "let", "match", "member", "module", "mutable", "namespace", "new", "null", "of", "open", "or", "override", "private", "public", "rec", "return", "sig", "static", "struct", "then", "to", "true", "try", "type", "upcast", "use", "val", "void", "when", "while", "with", "yield"]).line(C_COMMENTS).block(&[("(*", "*)")]),
    Language::new("erlang", "Erlang").aliases(&["erl"]).ext(&["erl", "hrl"]).kw(&["after", "and", "andalso", "band", "begin", "bnot", "bor", "bsl", "bsr", "bxor", "case", "catch", "cond", "div", "end", "fun", "if", "let", "not", "of", "or", "orelse", "query", "receive", "rem", "try", "when", "xor", "maybe", "else"]).line(PERCENT_COMMENT),
    Language::new("elixir", "Elixir").aliases(&["ex", "exs"]).ext(&["ex", "exs"]).kw(&["def", "defmodule", "defp", "defmacro", "defmacrop", "defprotocol", "defimpl", "defrecord", "defdelegate", "defstruct", "do", "end", "fn", "if", "else", "unless", "case", "cond", "when", "and", "or", "not", "in", "true", "false", "nil", "alias", "import", "require", "use", "with", "for", "try", "rescue", "catch", "after", "receive", "quote", "unquote", "super", "in"]).line(HASH_COMMENT),
    Language::new("clojure", "Clojure").aliases(&["clj", "cljs"]).ext(&["clj", "cljs", "cljc", "edn"]).kw(&["def", "defn", "defmacro", "defmethod", "defmulti", "defonce", "defprotocol", "defrecord", "deftype", "let", "if", "when", "cond", "case", "fn", "loop", "recur", "quote", "var", "try", "catch", "finally", "throw", "do", "ns", "require", "import", "true", "false", "nil", "and", "or", "not", "->", "->>", "as->", "some->"]).line(SEMI_COMMENT),
    Language::new("lisp", "Common Lisp").aliases(&["commonlisp", "cl", "elisp", "emacs-lisp"]).ext(&["lisp", "cl", "el"]).kw(&["defun", "defvar", "defparameter", "defconstant", "defmacro", "defclass", "defmethod", "defgeneric", "let", "let*", "lambda", "if", "when", "unless", "cond", "case", "loop", "dolist", "dotimes", "progn", "quote", "setf", "setq", "car", "cdr", "cons", "list", "nil", "t", "and", "or", "not", "function", "declare", "in-package", "require", "provide"]).line(SEMI_COMMENT).block(&[("#|", "|#")]),
    Language::new("scheme", "Scheme").aliases(&["scm", "racket", "rkt"]).ext(&["scm", "rkt", "ss"]).kw(&["define", "lambda", "let", "let*", "letrec", "if", "cond", "case", "and", "or", "not", "begin", "quote", "quasiquote", "set!", "define-syntax", "syntax-rules", "require", "provide", "struct", "match", "when", "unless", "for", "for/list", "module", "display", "newline"]).line(SEMI_COMMENT).block(&[("#|", "|#")]),
    Language::new("html", "HTML")
        .aliases(&["htm", "xhtml"])
        .ext(&["html", "htm"])
        .kw(KW_HTML)
        .block(HTML_BLOCK)
        .snippets(&[
            ("html5", "<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n  <meta charset=\"utf-8\">\n  <title>$0</title>\n</head>\n<body>\n</body>\n</html>"),
            ("div", "<div class=\"$0\"></div>"),
            ("a", "<a href=\"$0\"></a>"),
            ("img", "<img src=\"$0\" alt=\"\">"),
        ]),
    Language::new("css", "CSS").ext(&["css"]).kw(KW_CSS).block(C_BLOCK)
        .snippets(&[("flex center", "display: flex;\nalign-items: center;\njustify-content: center;\n$0"), ("media", "@media (max-width: 768px) {\n  $0\n}")]),
    Language::new("scss", "SCSS").aliases(&["sass"]).ext(&["scss", "sass"]).kw(KW_CSS).line(C_COMMENTS).block(C_BLOCK),
    Language::new("less", "Less").ext(&["less"]).kw(KW_CSS).line(C_COMMENTS).block(C_BLOCK),
    Language::new("vue", "Vue").ext(&["vue"]).kw(&["template", "script", "style", "setup", "defineProps", "defineEmits", "ref", "reactive", "computed", "watch", "onMounted", "v-if", "v-else", "v-for", "v-model", "v-bind", "v-on", "v-show", "slot", "name", "lang", "scoped"]).block(HTML_BLOCK),
    Language::new("svelte", "Svelte").ext(&["svelte"]).kw(&["script", "style", "export", "let", "const", "function", "if", "else", "each", "await", "then", "catch", "bind", "on", "class", "slot"]).block(HTML_BLOCK),
    Language::new("xml", "XML").ext(&["xml", "xsd", "xsl", "svg", "rss", "atom", "plist"]).kw(KW_HTML).block(HTML_BLOCK),
    Language::new("svg", "SVG").ext(&["svg"]).kw(&["svg", "path", "circle", "rect", "line", "polyline", "polygon", "ellipse", "text", "g", "defs", "use", "viewBox", "fill", "stroke", "d", "cx", "cy", "r", "x", "y", "width", "height"]).block(HTML_BLOCK),
    Language::new("json", "JSON").ext(&["json", "jsonc"]).kw(KW_JSON).line(C_COMMENTS).block(C_BLOCK).strings(STR_DQ),
    Language::new("json5", "JSON5").ext(&["json5"]).kw(KW_JSON).line(C_COMMENTS).block(C_BLOCK),
    Language::new("yaml", "YAML").aliases(&["yml"]).ext(&["yaml", "yml"]).kw(KW_YAML).line(HASH_COMMENT),
    Language::new("toml", "TOML").ext(&["toml"]).kw(KW_TOML).line(HASH_COMMENT).strings(&["\"\"\"", "'''", "\"", "'"]),
    Language::new("ini", "INI / 配置").aliases(&["cfg", "conf", "properties"]).ext(&["ini", "cfg", "conf", "properties"]).kw(KW_YAML).line(&[";", "#"]),
    Language::new("dotenv", ".env 环境变量").aliases(&["env"]).ext(&["env"]).line(HASH_COMMENT),
    Language::new("dockerfile", "Dockerfile").aliases(&["docker"]).ext(&["dockerfile"]).kw(&["FROM", "RUN", "CMD", "LABEL", "MAINTAINER", "EXPOSE", "ENV", "ADD", "COPY", "ENTRYPOINT", "VOLUME", "USER", "WORKDIR", "ARG", "ONBUILD", "STOPSIGNAL", "HEALTHCHECK", "SHELL", "AS"]).line(HASH_COMMENT).ci(),
    Language::new("makefile", "Makefile").aliases(&["make", "mk"]).ext(&["mk", "makefile"]).kw(&["ifeq", "ifneq", "ifdef", "ifndef", "else", "endif", "include", "export", "unexport", "override", "define", "endef", "undefine", "private", "vpath", "PHONY", "SUFFIXES", "DEFAULT", "PRECIOUS", "INTERMEDIATE", "SECONDARY", "SECONDEXPANSION", "DELETE_ON_ERROR", "IGNORE", "LOW_RESOLUTION_TIME", "SILENT", "EXPORT_ALL_VARIABLES", "NOTPARALLEL", "ONESHELL", "POSIX"]).line(HASH_COMMENT),
    Language::new("cmake", "CMake").ext(&["cmake"]).kw(&["cmake_minimum_required", "project", "add_executable", "add_library", "target_link_libraries", "target_include_directories", "find_package", "set", "option", "if", "elseif", "else", "endif", "foreach", "endforeach", "while", "endwhile", "function", "endfunction", "macro", "endmacro", "include", "install", "message", "list", "string", "file", "add_subdirectory", "enable_testing", "add_test"]).line(HASH_COMMENT),
    Language::new("bash", "Bash / Shell")
        .aliases(&["sh", "shell", "zsh", "ksh"])
        .ext(&["sh", "bash", "zsh"])
        .kw(KW_SHELL)
        .line(HASH_COMMENT)
        .snippets(&[
            ("shebang", "#!/usr/bin/env bash\nset -euo pipefail\n$0"),
            ("if", "if [[ condition ]]; then\n  $0\nfi"),
            ("for", "for item in \"${items[@]}\"; do\n  $0\ndone"),
            ("function", "name() {\n  $0\n}"),
        ]),
    Language::new("fish", "Fish Shell").ext(&["fish"]).kw(&["function", "end", "if", "else", "switch", "case", "while", "for", "in", "begin", "set", "echo", "source", "alias", "abbr", "export", "return", "break", "continue", "and", "or", "not", "test"]).line(HASH_COMMENT),
    Language::new("powershell", "PowerShell").aliases(&["ps1", "pwsh", "posh"]).ext(&["ps1", "psm1", "psd1"]).kw(&["function", "param", "begin", "process", "end", "if", "elseif", "else", "switch", "foreach", "for", "while", "do", "until", "break", "continue", "return", "try", "catch", "finally", "throw", "trap", "class", "enum", "using", "namespace", "in", "filter", "workflow", "parallel", "sequence", "inlinescript", "configuration", "dynamicparam"]).line(HASH_COMMENT).block(&[("<#", "#>")]),
    Language::new("batch", "Batch 批处理").aliases(&["bat", "cmd"]).ext(&["bat", "cmd"]).kw(&["echo", "set", "if", "else", "for", "in", "do", "goto", "call", "exit", "rem", "pause", "start", "shift", "setlocal", "endlocal", "errorlevel", "exist", "defined", "not"]).line(&["REM", "::"]).ci(),
    Language::new("awk", "AWK").ext(&["awk"]).kw(&["BEGIN", "END", "if", "else", "while", "for", "do", "break", "continue", "next", "exit", "function", "return", "print", "printf", "getline", "delete", "in"]).line(HASH_COMMENT),
    Language::new("vimscript", "Vimscript").aliases(&["vim"]).ext(&["vim", "vimrc"]).kw(&["set", "let", "if", "elseif", "else", "endif", "for", "endfor", "while", "endwhile", "function", "endfunction", "return", "call", "execute", "source", "map", "nmap", "imap", "vmap", "nnoremap", "inoremap", "autocmd", "augroup", "command", "highlight", "colorscheme", "syntax", "filetype", "plugin", "runtime"]).line(&["\""]).strings(STR_DQ),
    Language::new("latex", "LaTeX / TeX").aliases(&["tex"]).ext(&["tex", "sty", "cls"]).kw(&["documentclass", "usepackage", "begin", "end", "section", "subsection", "subsubsection", "paragraph", "chapter", "part", "title", "author", "date", "maketitle", "tableofcontents", "textbf", "textit", "emph", "underline", "href", "url", "includegraphics", "caption", "label", "ref", "cite", "footnote", "item", "enumerate", "itemize", "description", "figure", "table", "equation", "align", "frac", "sqrt", "sum", "int", "lim", "infty", "alpha", "beta", "gamma", "delta", "theta", "lambda", "mu", "pi", "sigma", "omega"]).line(PERCENT_COMMENT),
    Language::new("bibtex", "BibTeX").aliases(&["bib"]).ext(&["bib"]).kw(&["article", "book", "inproceedings", "incollection", "inbook", "phdthesis", "mastersthesis", "techreport", "misc", "unpublished", "manual", "proceedings", "conference", "author", "title", "journal", "year", "volume", "number", "pages", "publisher", "address", "edition", "editor", "series", "month", "note", "url", "doi", "isbn", "issn", "abstract", "keywords"]).line(PERCENT_COMMENT),
    Language::new("matlab", "MATLAB").aliases(&["octave"]).ext(&["m"]).kw(&["break", "case", "catch", "classdef", "continue", "else", "elseif", "end", "for", "function", "global", "if", "otherwise", "parfor", "persistent", "return", "spmd", "switch", "try", "while", "properties", "methods", "events", "enumeration", "arguments"]).line(PERCENT_COMMENT).block(&[("%{", "%}")]),
    Language::new("fortran", "Fortran").aliases(&["f90", "f95"]).ext(&["f90", "f95", "f03", "f08", "f", "for"]).kw(&["program", "end", "subroutine", "function", "module", "use", "implicit", "none", "integer", "real", "double", "precision", "complex", "logical", "character", "type", "class", "if", "then", "else", "endif", "do", "while", "select", "case", "where", "forall", "allocate", "deallocate", "open", "close", "read", "write", "print", "call", "return", "stop", "contains", "interface", "procedure", "abstract", "extends", "parameter", "dimension", "intent", "optional", "pointer", "target", "allocatable", "save", "data", "common", "equivalence"]).line(&["!"]).ci(),
    Language::new("pascal", "Pascal / Delphi").aliases(&["delphi", "objectpascal"]).ext(&["pas", "dpr", "dpk", "pp", "inc"]).kw(&["and", "array", "as", "asm", "begin", "case", "class", "const", "constructor", "destructor", "div", "do", "downto", "else", "end", "except", "exports", "file", "finalization", "finally", "for", "function", "goto", "if", "implementation", "in", "inherited", "initialization", "inline", "interface", "is", "label", "library", "mod", "nil", "not", "object", "of", "on", "operator", "or", "out", "packed", "procedure", "program", "property", "raise", "record", "repeat", "resourcestring", "set", "shl", "shr", "string", "then", "threadvar", "to", "try", "type", "unit", "until", "uses", "var", "while", "with", "xor"]).line(C_COMMENTS).block(&[("{", "}"), ("(*", "*)")]).ci(),
    Language::new("ada", "Ada").ext(&["adb", "ads"]).kw(&["abort", "abs", "abstract", "accept", "access", "aliased", "all", "and", "array", "at", "begin", "body", "case", "constant", "declare", "delay", "delta", "digits", "do", "else", "elsif", "end", "entry", "exception", "exit", "for", "function", "generic", "goto", "if", "in", "interface", "is", "limited", "loop", "mod", "new", "not", "null", "of", "or", "others", "out", "overriding", "package", "pragma", "private", "procedure", "protected", "raise", "range", "record", "rem", "renames", "requeue", "return", "reverse", "select", "separate", "some", "subtype", "synchronized", "tagged", "task", "terminate", "then", "type", "until", "use", "when", "while", "with", "xor"]).line(DASH_COMMENT).ci(),
    Language::new("cobol", "COBOL").aliases(&["cbl"]).ext(&["cbl", "cob", "cpy"]).kw(&["IDENTIFICATION", "DIVISION", "PROGRAM-ID", "ENVIRONMENT", "DATA", "PROCEDURE", "WORKING-STORAGE", "SECTION", "PIC", "PICTURE", "VALUE", "PERFORM", "IF", "ELSE", "END-IF", "MOVE", "TO", "ADD", "SUBTRACT", "MULTIPLY", "DIVIDE", "COMPUTE", "DISPLAY", "ACCEPT", "OPEN", "CLOSE", "READ", "WRITE", "STOP", "RUN", "EXIT", "CALL", "EVALUATE", "WHEN", "OTHER", "END-EVALUATE", "UNTIL", "VARYING", "FROM", "BY", "GIVING", "REMAINDER", "NOT", "AND", "OR"]).line(&["*>"]).ci(),
    Language::new("assembly", "Assembly 汇编").aliases(&["asm", "nasm", "gas", "x86asm"]).ext(&["asm", "s", "S", "nasm"]).kw(&["mov", "push", "pop", "call", "ret", "jmp", "je", "jne", "jz", "jnz", "jg", "jge", "jl", "jle", "ja", "jb", "cmp", "test", "add", "sub", "mul", "imul", "div", "idiv", "inc", "dec", "neg", "and", "or", "xor", "not", "shl", "shr", "sar", "sal", "lea", "nop", "hlt", "int", "syscall", "loop", "section", "global", "extern", "db", "dw", "dd", "dq", "resb", "resw", "resd", "equ", "times", "org", "bits", "rax", "rbx", "rcx", "rdx", "rsi", "rdi", "rbp", "rsp", "eax", "ebx", "ecx", "edx", "esi", "edi", "ebp", "esp", "ax", "bx", "cx", "dx", "al", "bl", "cl", "dl"]).line(&[";", "#", "//"]).ci(),
    Language::new("llvm", "LLVM IR").aliases(&["ll"]).ext(&["ll"]).kw(&["define", "declare", "global", "constant", "private", "internal", "available_externally", "linkonce", "weak", "common", "appending", "extern_weak", "linkonce_odr", "weak_odr", "external", "dllimport", "dllexport", "target", "triple", "datalayout", "type", "opaque", "attributes", "module", "asm", "sideeffect", "alignstack", "gc", "prefix", "prologue", "personality", "landingpad", "catch", "filter", "cleanup", "ret", "br", "switch", "indirectbr", "invoke", "callbr", "resume", "unreachable", "add", "sub", "mul", "div", "rem", "and", "or", "xor", "shl", "lshr", "ashr", "icmp", "fcmp", "phi", "select", "call", "load", "store", "alloca", "getelementptr", "extractvalue", "insertvalue", "extractelement", "insertelement", "shufflevector"]).line(SEMI_COMMENT),
    Language::new("wasm", "WebAssembly (WAT)").aliases(&["wat", "webassembly"]).ext(&["wat", "wast"]).kw(&["module", "func", "param", "result", "local", "global", "memory", "table", "import", "export", "start", "elem", "data", "type", "block", "loop", "if", "then", "else", "end", "br", "br_if", "br_table", "return", "call", "call_indirect", "drop", "select", "local.get", "local.set", "local.tee", "global.get", "global.set", "i32.load", "i64.load", "f32.load", "f64.load", "i32.store", "i64.store", "i32.const", "i64.const", "f32.const", "f64.const", "i32.add", "i32.sub", "i32.mul", "unreachable", "nop"]).line(&[";;"]).block(&[("(;", ";)")]),
    Language::new("solidity", "Solidity").aliases(&["sol"]).ext(&["sol"]).kw(&["pragma", "solidity", "import", "contract", "interface", "library", "is", "function", "modifier", "event", "struct", "enum", "mapping", "address", "uint", "int", "bool", "string", "bytes", "memory", "storage", "calldata", "public", "private", "internal", "external", "pure", "view", "payable", "virtual", "override", "returns", "return", "if", "else", "for", "while", "do", "break", "continue", "emit", "require", "assert", "revert", "new", "delete", "unchecked", "assembly", "constructor", "fallback", "receive", "constant", "immutable", "indexed", "anonymous", "using", "type"]).line(C_COMMENTS).block(C_BLOCK),
    Language::new("move", "Move").ext(&["move"]).kw(&["module", "script", "fun", "public", "entry", "native", "struct", "has", "copy", "drop", "store", "key", "const", "let", "mut", "if", "else", "while", "loop", "break", "continue", "return", "abort", "as", "use", "friend", "spec", "invariant", "pragma", "acquires", "phantom", "true", "false"]).line(C_COMMENTS).block(C_BLOCK),
    Language::new("zig", "Zig").ext(&["zig"]).kw(&["addrspace", "align", "allowzero", "and", "anyframe", "anytype", "asm", "async", "await", "break", "callconv", "catch", "comptime", "const", "continue", "defer", "else", "enum", "errdefer", "error", "export", "extern", "false", "fn", "for", "if", "inline", "linksection", "noalias", "noinline", "nosuspend", "null", "opaque", "or", "orelse", "packed", "pub", "resume", "return", "struct", "suspend", "switch", "test", "threadlocal", "true", "try", "type", "undefined", "union", "unreachable", "usingnamespace", "var", "volatile", "while"]).line(C_COMMENTS),
    Language::new("nim", "Nim").ext(&["nim", "nims", "nimble"]).kw(&["addr", "and", "as", "asm", "bind", "block", "break", "case", "cast", "concept", "const", "continue", "converter", "defer", "discard", "distinct", "div", "do", "elif", "else", "end", "enum", "except", "export", "finally", "for", "from", "func", "if", "import", "in", "include", "interface", "is", "isnot", "iterator", "let", "macro", "method", "mixin", "mod", "nil", "not", "notin", "object", "of", "or", "out", "proc", "ptr", "raise", "ref", "result", "return", "shl", "shr", "static", "struct", "subtype", "template", "try", "tuple", "type", "using", "var", "when", "while", "xor", "yield"]).line(HASH_COMMENT).block(&[("#[", "]#")]),
    Language::new("crystal", "Crystal").aliases(&["cr"]).ext(&["cr", "ecr"]).kw(KW_RUBY).line(HASH_COMMENT),
    Language::new("d", "D").aliases(&["dlang"]).ext(&["d", "di"]).kw(&["abstract", "alias", "align", "asm", "assert", "auto", "body", "bool", "break", "byte", "case", "cast", "catch", "cdouble", "cent", "cfloat", "char", "class", "const", "continue", "creal", "dchar", "debug", "default", "delegate", "delete", "deprecated", "do", "double", "else", "enum", "export", "extern", "false", "final", "finally", "float", "for", "foreach", "foreach_reverse", "function", "goto", "idouble", "if", "ifloat", "immutable", "import", "in", "inout", "int", "interface", "invariant", "ireal", "is", "lazy", "long", "macro", "mixin", "module", "new", "nothrow", "null", "out", "override", "package", "pragma", "private", "protected", "public", "pure", "real", "ref", "return", "scope", "shared", "short", "static", "struct", "super", "switch", "synchronized", "template", "this", "throw", "true", "try", "typeid", "typeof", "ubyte", "ucent", "uint", "ulong", "union", "unittest", "ushort", "version", "void", "volatile", "wchar", "while", "with"]).line(C_COMMENTS).block(&[("/*", "*/"), ("/+", "+/")]),
    Language::new("groovy", "Groovy").aliases(&["gvy", "gradle"]).ext(&["groovy", "gvy", "gy", "gsh", "gradle"]).kw(&["as", "assert", "break", "case", "catch", "class", "const", "continue", "def", "default", "do", "else", "enum", "extends", "false", "final", "finally", "for", "goto", "if", "implements", "import", "in", "instanceof", "interface", "new", "null", "package", "return", "super", "switch", "this", "throw", "throws", "trait", "true", "try", "while", "var"]).line(C_COMMENTS).block(C_BLOCK),
    Language::new("objectivec", "Objective-C").aliases(&["objc", "objective-c", "m"]).ext(&["m", "mm"]).kw(&["@interface", "@implementation", "@protocol", "@end", "@public", "@private", "@protected", "@property", "@synthesize", "@dynamic", "@selector", "@encode", "@defs", "@autoreleasepool", "@try", "@catch", "@finally", "@throw", "@synchronized", "@compatibility_alias", "@class", "@import", "self", "super", "nil", "YES", "NO", "id", "instancetype", "IBOutlet", "IBAction", "nonatomic", "atomic", "strong", "weak", "copy", "assign", "retain", "readonly", "readwrite", "getter", "setter"]).line(C_COMMENTS).block(C_BLOCK),
    Language::new("vba", "VBA / VBScript").aliases(&["vb", "vbscript", "vbnet", "visual-basic"]).ext(&["bas", "vba", "vbs", "vb"]).kw(&["Dim", "As", "Sub", "End", "Function", "If", "Then", "Else", "ElseIf", "For", "Next", "To", "Step", "While", "Wend", "Do", "Loop", "Until", "Select", "Case", "Set", "Let", "Const", "Public", "Private", "Protected", "Friend", "Static", "ReDim", "Preserve", "ByVal", "ByRef", "Optional", "ParamArray", "Exit", "Return", "GoTo", "On", "Error", "Resume", "With", "New", "Me", "MyBase", "MyClass", "Inherits", "Implements", "Overrides", "Overloads", "Overridable", "MustOverride", "NotOverridable", "Shadows", "Shared", "ReadOnly", "WriteOnly", "Property", "Get", "Class", "Module", "Namespace", "Imports", "True", "False", "Nothing", "And", "Or", "Not", "Xor", "Mod", "Is", "IsNot", "Like", "TypeOf"]).line(&["'"]).ci(),
    Language::new("graphql", "GraphQL").aliases(&["gql"]).ext(&["graphql", "gql"]).kw(&["query", "mutation", "subscription", "fragment", "on", "type", "input", "enum", "interface", "union", "scalar", "schema", "extend", "directive", "implements", "true", "false", "null"]).line(HASH_COMMENT),
    Language::new("protobuf", "Protocol Buffers").aliases(&["proto"]).ext(&["proto"]).kw(&["syntax", "package", "import", "option", "message", "enum", "service", "rpc", "returns", "repeated", "optional", "required", "reserved", "extensions", "extend", "oneof", "map", "stream", "double", "float", "int32", "int64", "uint32", "uint64", "sint32", "sint64", "fixed32", "fixed64", "sfixed32", "sfixed64", "bool", "string", "bytes", "true", "false"]).line(C_COMMENTS).block(C_BLOCK),
    Language::new("terraform", "Terraform / HCL").aliases(&["hcl", "tf"]).ext(&["tf", "tfvars", "hcl"]).kw(&["resource", "data", "module", "variable", "output", "locals", "provider", "terraform", "backend", "required_providers", "required_version", "count", "for_each", "depends_on", "lifecycle", "provisioner", "connection", "dynamic", "content", "default", "description", "type", "sensitive", "validation", "true", "false", "null"]).line(&["#", "//"]).block(C_BLOCK),
    Language::new("nginx", "Nginx 配置").ext(&["nginx", "conf"]).kw(&["server", "location", "listen", "server_name", "root", "index", "proxy_pass", "proxy_set_header", "upstream", "events", "http", "worker_processes", "worker_connections", "access_log", "error_log", "try_files", "rewrite", "return", "if", "set", "ssl_certificate", "ssl_certificate_key", "gzip", "client_max_body_size", "keepalive_timeout", "sendfile", "tcp_nopush", "include", "types", "default_type", "charset", "add_header", "expires", "fastcgi_pass", "fastcgi_param", "alias"]).line(HASH_COMMENT),
    Language::new("apache", "Apache 配置").aliases(&["apacheconf", "htaccess"]).ext(&["htaccess", "apacheconf"]).kw(&["ServerName", "ServerAdmin", "DocumentRoot", "Directory", "VirtualHost", "Listen", "LoadModule", "Options", "AllowOverride", "Require", "Order", "Allow", "Deny", "RewriteEngine", "RewriteCond", "RewriteRule", "Redirect", "Alias", "ErrorLog", "CustomLog", "LogLevel", "DirectoryIndex", "SSLEngine", "SSLCertificateFile", "SSLCertificateKeyFile"]).line(HASH_COMMENT).ci(),
    Language::new("regex", "正则表达式 Regex").aliases(&["regexp"]).ext(&["regex"]).kw(&[]).strings(&[]),
    Language::new("diff", "Diff / Patch").aliases(&["patch"]).ext(&["diff", "patch"]).kw(&[]).strings(&[]),
    Language::new("csv", "CSV").ext(&["csv"]).kw(&[]),
    Language::new("tsv", "TSV").ext(&["tsv"]).kw(&[]).strings(&[]),
    Language::new("verilog", "Verilog / SystemVerilog").aliases(&["systemverilog", "sv"]).ext(&["v", "sv", "svh", "vh"]).kw(&["module", "endmodule", "input", "output", "inout", "wire", "reg", "logic", "bit", "byte", "shortint", "int", "longint", "integer", "time", "real", "realtime", "genvar", "parameter", "localparam", "assign", "always", "always_ff", "always_comb", "always_latch", "initial", "begin", "end", "if", "else", "case", "casex", "casez", "endcase", "default", "for", "foreach", "while", "repeat", "forever", "function", "endfunction", "task", "endtask", "generate", "endgenerate", "interface", "endinterface", "package", "endpackage", "class", "endclass", "extends", "virtual", "typedef", "enum", "struct", "union", "packed", "signed", "unsigned", "posedge", "negedge", "return", "break", "continue", "void", "const", "var", "automatic", "static", "import", "export", "extern", "pure", "new", "this", "super", "null", "fork", "join", "join_any", "join_none", "wait", "disable", "clocking", "endclocking", "program", "endprogram", "property", "endproperty", "sequence", "endsequence", "assert", "assume", "cover", "expect", "bind", "checker", "endchecker", "config", "endconfig", "primitive", "endprimitive", "table", "endtable", "defparam", "specify", "endspecify", "specparam", "tri", "tri0", "tri1", "wand", "wor", "supply0", "supply1", "strong", "weak", "pull0", "pull1", "highz0", "highz1"]).line(C_COMMENTS).block(C_BLOCK),
    Language::new("vhdl", "VHDL").ext(&["vhd", "vhdl"]).kw(&["abs", "access", "after", "alias", "all", "and", "architecture", "array", "assert", "attribute", "begin", "block", "body", "buffer", "bus", "case", "component", "configuration", "constant", "context", "disconnect", "downto", "else", "elsif", "end", "entity", "exit", "file", "for", "force", "function", "generate", "generic", "group", "guarded", "if", "impure", "in", "inertial", "inout", "is", "label", "library", "linkage", "literal", "loop", "map", "mod", "nand", "new", "next", "nor", "not", "null", "of", "on", "open", "or", "others", "out", "package", "parameter", "port", "postponed", "procedure", "process", "protected", "pure", "range", "record", "register", "reject", "release", "rem", "report", "return", "rol", "ror", "select", "sequence", "severity", "signal", "shared", "sla", "sll", "sra", "srl", "subtype", "then", "to", "transport", "type", "unaffected", "units", "until", "use", "variable", "vmode", "vprop", "vunit", "wait", "when", "while", "with", "xnor", "xor"]).line(DASH_COMMENT).ci(),
    Language::new("glsl", "GLSL").ext(&["glsl", "vert", "frag", "geom", "tesc", "tese", "comp"]).kw(&["attribute", "const", "uniform", "varying", "buffer", "shared", "coherent", "volatile", "restrict", "readonly", "writeonly", "atomic_uint", "noperspective", "break", "continue", "do", "for", "while", "if", "else", "in", "out", "inout", "float", "double", "int", "void", "bool", "true", "false", "invariant", "centroid", "discard", "return", "lowp", "mediump", "highp", "precision", "sampler1D", "sampler2D", "sampler3D", "samplerCube", "sampler1DShadow", "sampler2DShadow", "samplerCubeShadow", "sampler1DArray", "sampler2DArray", "sampler1DArrayShadow", "sampler2DArrayShadow", "isampler1D", "isampler2D", "isampler3D", "isamplerCube", "isampler1DArray", "isampler2DArray", "usampler1D", "usampler2D", "usampler3D", "usamplerCube", "usampler1DArray", "usampler2DArray", "struct", "layout", "location", "binding", "offset", "index", "component", "std140", "std430", "row_major", "column_major", "vec2", "vec3", "vec4", "ivec2", "ivec3", "ivec4", "bvec2", "bvec3", "bvec4", "uvec2", "uvec3", "uvec4", "dvec2", "dvec3", "dvec4", "mat2", "mat3", "mat4", "mat2x2", "mat2x3", "mat2x4", "mat3x2", "mat3x3", "mat3x4", "mat4x2", "mat4x3", "mat4x4"]).line(C_COMMENTS).block(C_BLOCK),
    Language::new("hlsl", "HLSL").ext(&["hlsl", "hlsli", "fx", "fxh", "cg", "cginc"]).kw(&["asm", "asm_fragment", "blend_state", "bool", "break", "buffer", "case", "cbuffer", "centroid", "class", "column_major", "compile", "compile_fragment", "const", "continue", "default", "depth_stencil_state", "discard", "do", "double", "else", "export", "extern", "false", "float", "for", "fxgroup", "globallycoherent", "groupshared", "half", "if", "in", "inline", "inout", "int", "interface", "line", "linear", "lineadj", "matrix", "min10float", "min16float", "min12int", "min16int", "min16uint", "namespace", "nointerpolation", "noperspective", "NULL", "out", "packoffset", "pass", "pixelfragment", "point", "precise", "rasterizer_state", "register", "return", "row_major", "sample", "sampler", "sampler_state", "shared", "snorm", "stateblock", "stateblock_state", "static", "string", "struct", "switch", "tbuffer", "technique", "technique10", "technique11", "texture", "texture1D", "texture2D", "texture3D", "textureCUBE", "true", "typedef", "triangle", "triangleadj", "uint", "uniform", "unorm", "unsigned", "vector", "vertexfragment", "void", "volatile", "while"]).line(C_COMMENTS).block(C_BLOCK),
    Language::new("cuda", "CUDA").aliases(&["cu"]).ext(&["cu", "cuh"]).kw(KW_CPP).line(C_COMMENTS).block(C_BLOCK),
    Language::new("gdscript", "GDScript (Godot)").aliases(&["gd"]).ext(&["gd"]).kw(&["and", "as", "assert", "await", "break", "breakpoint", "class", "class_name", "const", "continue", "elif", "else", "enum", "extends", "false", "for", "func", "if", "in", "is", "lambda", "match", "not", "null", "or", "pass", "preload", "return", "self", "signal", "static", "super", "true", "var", "void", "while", "yield", "PI", "TAU", "INF", "NAN"]).line(HASH_COMMENT),
    Language::new("qml", "QML").ext(&["qml", "qrc"]).kw(KW_JS).line(C_COMMENTS).block(C_BLOCK).strings(STR_DQ_SQ_BT),
    Language::new("apex", "Apex (Salesforce)").ext(&["apex", "cls", "trigger"]).kw(KW_JAVA).line(C_COMMENTS).block(C_BLOCK),
    Language::new("abap", "ABAP").ext(&["abap"]).kw(&["REPORT", "PROGRAM", "DATA", "TYPES", "CONSTANTS", "PARAMETERS", "SELECT-OPTIONS", "WRITE", "IF", "ELSEIF", "ELSE", "ENDIF", "DO", "ENDDO", "WHILE", "ENDWHILE", "LOOP", "ENDLOOP", "AT", "SELECT", "FROM", "INTO", "TABLE", "WHERE", "AND", "OR", "NOT", "MOVE", "ADD", "SUBTRACT", "MULTIPLY", "DIVIDE", "COMPUTE", "CALL", "FUNCTION", "METHOD", "CLASS", "ENDCLASS", "INTERFACE", "ENDINTERFACE", "FORM", "ENDFORM", "PERFORM", "USING", "CHANGING", "RETURNING", "RAISING", "EXCEPTIONS", "TRY", "CATCH", "CLEANUP", "ENDTRY", "MESSAGE", "TYPE", "LIKE", "VALUE", "OCCURS", "BEGIN", "OF", "END", "APPEND", "INSERT", "MODIFY", "DELETE", "READ", "SORT", "CLEAR", "REFRESH", "FREE", "ASSIGN", "FIELD-SYMBOLS", "CHECK", "EXIT", "CONTINUE", "RETURN", "STOP", "LEAVE", "SUBMIT", "COMMIT", "ROLLBACK", "WORK", "AUTHORITY-CHECK", "OBJECT", "ID", "FIELD", "DUMMY"]).line(&["*", "\""]).ci(),
    Language::new("sas", "SAS").ext(&["sas"]).kw(&["data", "proc", "run", "quit", "set", "merge", "by", "if", "then", "else", "do", "end", "output", "keep", "drop", "rename", "length", "format", "informat", "label", "array", "retain", "where", "libname", "filename", "options", "title", "footnote", "ods", "macro", "mend", "let", "put", "global", "local", "symput", "call", "select", "when", "otherwise", "until", "while", "goto", "link", "return", "abort", "stop", "delete", "infile", "input", "cards", "datalines"]).line(&["*"]).block(C_BLOCK).ci(),
    Language::new("stata", "Stata").aliases(&["do"]).ext(&["do", "ado"]).kw(&["generate", "replace", "drop", "keep", "rename", "sort", "merge", "append", "collapse", "reshape", "egen", "regress", "summarize", "tabulate", "list", "display", "local", "global", "scalar", "matrix", "program", "end", "syntax", "if", "else", "foreach", "forvalues", "while", "capture", "quietly", "noisily", "by", "bysort", "egen", "label", "define", "values", "variable", "data", "notes", "compress", "destring", "tostring", "encode", "decode", "order", "move", "format", "count", "assert", "confirm", "use", "save", "clear", "set", "version", "exit", "return", "ereturn", "sreturn", "tempvar", "tempname", "tempfile", "preserve", "restore"]).line(&["*", "//"]).block(C_BLOCK),
    Language::new("prolog", "Prolog").aliases(&["plg"]).ext(&["pro", "prolog"]).kw(&["is", "mod", "rem", "div", "rdiv", "abs", "max", "min", "sqrt", "sin", "cos", "tan", "asin", "acos", "atan", "exp", "log", "round", "floor", "ceiling", "truncate", "float", "integer", "atom", "atomic", "number", "var", "nonvar", "compound", "ground", "call", "once", "repeat", "fail", "true", "false", "halt", "write", "writeln", "read", "nl", "assert", "asserta", "assertz", "retract", "abolish", "findall", "bagof", "setof", "forall", "between", "succ", "plus", "length", "append", "member", "select", "permutation", "reverse", "sort", "msort", "keysort"]).line(PERCENT_COMMENT).block(C_BLOCK),
    Language::new("idris", "Idris").aliases(&["idr"]).ext(&["idr", "lidr"]).kw(KW_HASKELL).line(DASH_COMMENT).block(&[("{-", "-}")]),
    Language::new("agda", "Agda").ext(&["agda", "lagda"]).kw(&["abstract", "coinductive", "constructor", "data", "do", "eta-equality", "field", "forall", "hiding", "import", "in", "inductive", "infix", "infixl", "infixr", "instance", "let", "macro", "module", "mutual", "no-eta-equality", "open", "overlap", "pattern", "postulate", "primitive", "private", "public", "quote", "quoteGoal", "quoteContext", "quoteTerm", "record", "renaming", "rewrite", "Set", "syntax", "tactic", "unquote", "unquoteDecl", "unquoteDef", "using", "variable", "where", "with"]).line(DASH_COMMENT).block(&[("{-", "-}")]),
    Language::new("coq", "Coq / Rocq").aliases(&["rocq", "v"]).ext(&["v"]).kw(&["Definition", "Theorem", "Lemma", "Proof", "Qed", "Admitted", "Inductive", "CoInductive", "Fixpoint", "CoFixpoint", "Record", "Class", "Instance", "Module", "End", "Import", "Export", "Require", "Load", "Declare", "Notation", "Tactic", "Ltac", "Goal", "Hypothesis", "Variable", "Variables", "Parameter", "Parameters", "Axiom", "Conjecture", "Corollary", "Proposition", "Example", "Remark", "Fact", "Observation", "Scheme", "Combined", "Mutual", "Function", "Program", "Obligation", "Next", "Solve", "All", "Obligations", "Unshelve", "Shelve", "Grab", "Existential", "Variables", "Context", "Universe", "Constraint", "Polymorphic", "Monomorphic", "Cumulative", "NonCumulative", "Private", "Local", "Global", "Canonical", "Coercion", "Identity", "SubClass", "Existing", "Instance", "Hint", "Resolve", "Constructors", "Unfold", "Transparent", "Opaque", "Strategy", "Expand", "Level", "Type", "Prop", "Set", "forall", "fun", "match", "with", "end", "if", "then", "else", "let", "in", "as", "return", "struct", "fix", "cofix", "where", "at", "by", "using", "only", "below", "above", "after", "before", "first", "last", "left", "right", "top", "bottom", "all", "any", "some", "none", "one", "two"]).block(&[("(*", "*)")]),
    Language::new("lean", "Lean 4").aliases(&["lean4"]).ext(&["lean"]).kw(&["def", "theorem", "lemma", "example", "axiom", "inductive", "structure", "class", "instance", "namespace", "end", "section", "variable", "variables", "open", "import", "export", "private", "protected", "partial", "noncomputable", "unsafe", "mutual", "where", "match", "with", "fun", "let", "if", "then", "else", "do", "return", "for", "in", "while", "repeat", "until", "break", "continue", "try", "catch", "finally", "throw", "macro", "syntax", "elab", "term", "command", "tactic", "by", "calc", "have", "show", "from", "suffices", "obtain", "rcases", "rintro", "intro", "intros", "apply", "exact", "refine", "rw", "simp", "aesop", "omega", "decide", "native_decide", "rfl", "trivial", "contradiction", "cases", "induction", "generalizing", "revert", "clear", "rename", "subst", "congr", "ext", "funext", "propext"]).line(DASH_COMMENT).block(&[("/-", "-/")]),
    Language::new("elm", "Elm").ext(&["elm"]).kw(&["module", "exposing", "import", "as", "type", "alias", "port", "if", "then", "else", "case", "of", "let", "in", "where", "True", "False"]).line(DASH_COMMENT).block(&[("{-", "-}")]),
    Language::new("purescript", "PureScript").aliases(&["purs"]).ext(&["purs"]).kw(KW_HASKELL).line(DASH_COMMENT).block(&[("{-", "-}")]),
    Language::new("reason", "ReasonML").aliases(&["reasonml", "re"]).ext(&["re", "rei"]).kw(&["let", "rec", "and", "as", "assert", "begin", "class", "constraint", "do", "done", "downto", "else", "end", "exception", "external", "false", "for", "fun", "function", "functor", "if", "in", "include", "inherit", "initializer", "lazy", "match", "method", "module", "mutable", "new", "nonrec", "object", "of", "open", "or", "private", "public", "sig", "struct", "switch", "then", "to", "true", "try", "type", "val", "virtual", "when", "while", "with"]).block(C_BLOCK),
    Language::new("rescript", "ReScript").aliases(&["res"]).ext(&["res", "resi"]).kw(&["let", "rec", "and", "as", "assert", "begin", "class", "constraint", "do", "done", "downto", "else", "end", "exception", "external", "false", "for", "fun", "function", "functor", "if", "in", "include", "inherit", "initializer", "lazy", "module", "mutable", "new", "nonrec", "object", "of", "open", "or", "private", "public", "sig", "struct", "switch", "then", "to", "true", "try", "type", "val", "virtual", "when", "while", "with"]).line(C_COMMENTS).block(C_BLOCK),
    Language::new("coffeescript", "CoffeeScript").aliases(&["coffee"]).ext(&["coffee", "litcoffee", "iced"]).kw(&["and", "break", "catch", "class", "continue", "delete", "do", "else", "extends", "false", "finally", "for", "if", "in", "instanceof", "is", "isnt", "loop", "new", "no", "not", "null", "of", "off", "on", "or", "return", "super", "switch", "then", "this", "throw", "true", "try", "typeof", "undefined", "unless", "until", "when", "while", "yes", "yield"]).line(HASH_COMMENT).block(&[("###", "###")]),
    Language::new("haxe", "Haxe").aliases(&["hx"]).ext(&["hx", "hxsl"]).kw(&["abstract", "break", "case", "cast", "catch", "class", "continue", "default", "do", "dynamic", "else", "enum", "extends", "extern", "false", "final", "for", "function", "if", "implements", "import", "in", "inline", "interface", "macro", "new", "null", "operator", "overload", "override", "package", "private", "public", "return", "static", "super", "switch", "this", "throw", "true", "try", "typedef", "untyped", "using", "var", "while"]).line(C_COMMENTS).block(C_BLOCK),
    Language::new("applescript", "AppleScript").aliases(&["scpt"]).ext(&["applescript", "scpt"]).kw(&["about", "above", "after", "against", "and", "apart", "around", "as", "aside", "at", "back", "before", "beginning", "behind", "below", "beneath", "beside", "between", "but", "by", "considering", "contain", "contains", "continue", "div", "does", "eighth", "else", "end", "equal", "equals", "error", "every", "exit", "false", "fifth", "first", "for", "fourth", "from", "front", "get", "given", "global", "if", "ignoring", "in", "instead", "into", "is", "it", "its", "last", "local", "me", "middle", "mod", "my", "ninth", "not", "of", "off", "on", "onto", "or", "out", "over", "prop", "property", "put", "ref", "reference", "repeat", "return", "script", "second", "set", "seventh", "since", "sixth", "some", "tell", "tenth", "that", "the", "then", "third", "through", "thru", "timeout", "times", "to", "transaction", "true", "try", "until", "where", "while", "whose", "with", "without"]).line(DASH_COMMENT).block(&[("(*", "*)")]).ci(),
    Language::new("autohotkey", "AutoHotkey").aliases(&["ahk"]).ext(&["ahk", "ahkl"]).kw(&["if", "else", "loop", "while", "for", "in", "return", "break", "continue", "goto", "gosub", "global", "local", "static", "class", "extends", "new", "this", "super", "try", "catch", "finally", "throw", "switch", "case", "default", "until"]).line(SEMI_COMMENT).block(C_BLOCK).ci(),
    Language::new("tcl", "Tcl").ext(&["tcl", "tk", "wish"]).kw(&["after", "append", "apply", "array", "bgerror", "binary", "break", "catch", "cd", "chan", "clock", "close", "concat", "continue", "dict", "encoding", "eof", "error", "eval", "exec", "exit", "expr", "fblocked", "fconfigure", "fcopy", "file", "fileevent", "flush", "for", "foreach", "format", "gets", "glob", "global", "history", "if", "incr", "info", "interp", "join", "lappend", "lassign", "lindex", "linsert", "list", "llength", "load", "lrange", "lrepeat", "lreplace", "lreverse", "lsearch", "lset", "lsort", "memory", "msgcat", "namespace", "open", "package", "parray", "pid", "proc", "puts", "pwd", "read", "regexp", "registry", "regsub", "rename", "return", "scan", "seek", "set", "socket", "source", "split", "string", "subst", "switch", "tell", "time", "trace", "unknown", "unset", "update", "uplevel", "upvar", "variable", "vwait", "while"]).line(HASH_COMMENT),
    Language::new("smalltalk", "Smalltalk").aliases(&["st"]).ext(&["st", "cs"]).kw(&["self", "super", "nil", "true", "false", "thisContext"]).block(&[("\"", "\"")]).strings(&["'"]),
    Language::new("forth", "Forth").aliases(&["fth"]).ext(&["fth", "forth", "f83", "fb", "fpm"]).kw(&[":", ";", "IF", "ELSE", "THEN", "BEGIN", "UNTIL", "WHILE", "REPEAT", "DO", "LOOP", "+LOOP", "CASE", "OF", "ENDOF", "ENDCASE", "VARIABLE", "CONSTANT", "CREATE", "DOES>", "EXIT", "QUIT", "ABORT", "DUP", "DROP", "SWAP", "OVER", "ROT", "PICK", "ROLL", "DEPTH"]).line(&["\\"]).block(&[("(", ")")]).ci(),
    Language::new("asciidoc", "AsciiDoc").aliases(&["adoc"]).ext(&["adoc", "asciidoc"]).kw(&[]).line(C_COMMENTS).block(&[("////", "////")]),
    Language::new("restructuredtext", "reStructuredText").aliases(&["rst"]).ext(&["rst"]).kw(&[]).line(&[".."]),
    Language::new("org", "Org Mode").aliases(&["orgmode"]).ext(&["org"]).kw(&["#+TITLE", "#+AUTHOR", "#+DATE", "#+BEGIN_SRC", "#+END_SRC", "#+BEGIN_EXAMPLE", "#+END_EXAMPLE", "#+BEGIN_QUOTE", "#+END_QUOTE", "TODO", "DONE", "NEXT", "WAITING", "DELEGATED", "CANCELLED"]).line(HASH_COMMENT),
    Language::new("mediawiki", "MediaWiki").aliases(&["wiki", "wikitext"]).ext(&["mediawiki", "wiki"]).kw(&[]).block(HTML_BLOCK),
    Language::new("liquid", "Liquid 模板").ext(&["liquid"]).kw(&["assign", "capture", "endcapture", "case", "when", "endcase", "comment", "endcomment", "cycle", "for", "endfor", "break", "continue", "if", "elsif", "else", "endif", "include", "render", "layout", "liquid", "raw", "endraw", "tablerow", "endtablerow", "unless", "endunless", "true", "false", "nil", "null", "empty", "blank"]).block(&[("{% comment %}", "{% endcomment %}")]),
    Language::new("jinja", "Jinja2 模板").aliases(&["jinja2", "j2"]).ext(&["jinja", "jinja2", "j2"]).kw(&["extends", "block", "endblock", "include", "import", "from", "macro", "endmacro", "call", "endcall", "filter", "endfilter", "for", "endfor", "if", "elif", "else", "endif", "set", "endset", "with", "endwith", "autoescape", "endautoescape", "trans", "endtrans", "pluralize", "do", "debug", "super", "self", "true", "false", "none", "True", "False", "None"]).block(&[("{#", "#}")]),
    Language::new("handlebars", "Handlebars / Mustache").aliases(&["hbs", "mustache"]).ext(&["hbs", "handlebars", "mustache"]).kw(&["if", "else", "unless", "each", "with", "lookup", "log", "raw"]).block(&[("{{!--", "--}}"), ("{{!", "}}")]),
    Language::new("twig", "Twig 模板").ext(&["twig"]).kw(&["extends", "block", "endblock", "include", "embed", "endembed", "use", "macro", "endmacro", "import", "from", "for", "endfor", "if", "elseif", "else", "endif", "set", "endset", "filter", "endfilter", "verbatim", "endverbatim", "apply", "endapply", "autoescape", "endautoescape", "sandbox", "endsandbox", "true", "false", "null", "none"]).block(&[("{#", "#}")]),
    Language::new("erb", "ERB 模板").aliases(&["ejs"]).ext(&["erb", "ejs", "rhtml"]).kw(KW_RUBY).block(&[("<%#", "%>")]),
    Language::new("pug", "Pug 模板").aliases(&["jade"]).ext(&["pug", "jade"]).kw(KW_JS).line(C_COMMENTS).block(C_BLOCK),
    Language::new("haml", "Haml").ext(&["haml"]).kw(KW_RUBY).line(&["-#"]),
    Language::new("gleam", "Gleam").ext(&["gleam"]).kw(&["as", "assert", "auto", "case", "const", "delegate", "derive", "echo", "else", "fn", "if", "implement", "import", "let", "macro", "match", "opaque", "panic", "pub", "test", "todo", "type", "use"]).line(C_COMMENTS),
    Language::new("v", "V 语言").aliases(&["vlang"]).ext(&["v", "vsh"]).kw(&["as", "asm", "assert", "atomic", "break", "const", "continue", "defer", "else", "enum", "fn", "for", "go", "goto", "if", "import", "in", "interface", "is", "lock", "match", "module", "mut", "none", "or", "pub", "return", "rlock", "select", "shared", "sizeof", "static", "struct", "type", "typeof", "union", "unsafe", "volatile"]).line(C_COMMENTS).block(C_BLOCK),
    Language::new("odin", "Odin").ext(&["odin"]).kw(&["align_of", "asm", "auto_cast", "break", "case", "cast", "const", "context", "continue", "defer", "distinct", "do", "dynamic", "else", "enum", "fallthrough", "for", "foreign", "if", "import", "in", "map", "matrix", "not_in", "offset_of", "or_break", "or_continue", "or_else", "or_return", "package", "proc", "return", "size_of", "struct", "switch", "transmute", "type_of", "typeid_of", "union", "using", "when", "where"]).line(C_COMMENTS).block(C_BLOCK),
    Language::new("mojo", "Mojo").aliases(&["🔥"]).ext(&["mojo", "🔥"]).kw(KW_PY).line(HASH_COMMENT).strings(STR_PY),
    Language::new("carbon", "Carbon").ext(&["carbon"]).kw(&["abstract", "addr", "alias", "and", "api", "as", "auto", "base", "break", "case", "choice", "class", "constraint", "continue", "default", "destructor", "else", "extend", "extern", "false", "final", "fn", "for", "forall", "friend", "if", "impl", "impls", "import", "in", "interface", "internal", "let", "library", "match", "namespace", "not", "observe", "or", "override", "package", "partial", "private", "protected", "require", "return", "returned", "self", "Self", "template", "then", "true", "type", "var", "virtual", "where", "while"]).line(C_COMMENTS),
    Language::new("basic", "BASIC").aliases(&["vb6", "qbasic", "freebasic"]).ext(&["bas", "bi"]).kw(&["DIM", "AS", "SUB", "END", "FUNCTION", "IF", "THEN", "ELSE", "ELSEIF", "FOR", "NEXT", "TO", "STEP", "WHILE", "WEND", "DO", "LOOP", "UNTIL", "SELECT", "CASE", "SET", "LET", "CONST", "PUBLIC", "PRIVATE", "STATIC", "REDIM", "PRESERVE", "BYVAL", "BYREF", "OPTIONAL", "EXIT", "RETURN", "GOTO", "GOSUB", "ON", "ERROR", "RESUME", "WITH", "NEW", "PRINT", "INPUT", "OPEN", "CLOSE", "READ", "WRITE", "DATA", "RESTORE", "REM", "AND", "OR", "NOT", "XOR", "MOD", "TRUE", "FALSE"]).line(&["'", "REM"]).ci(),
    Language::new("nix", "Nix").ext(&["nix"]).kw(&["assert", "else", "if", "in", "inherit", "let", "or", "rec", "then", "with", "true", "false", "null"]).line(HASH_COMMENT).block(C_BLOCK),
    Language::new("prisma", "Prisma").ext(&["prisma"]).kw(&["model", "enum", "type", "datasource", "generator", "provider", "url", "env", "relation", "fields", "references", "onDelete", "onUpdate", "map", "unique", "index", "id", "default", "autoincrement", "now", "uuid", "cuid", "dbgenerated", "updatedAt", "ignore", "schema", "schemas", "extensions", "previewFeatures", "binaryTargets", "output", "engineType"]).line(C_COMMENTS),
    Language::new("astro", "Astro").ext(&["astro"]).kw(KW_JS).block(HTML_BLOCK).strings(STR_DQ_SQ_BT),
    Language::new("razor", "Razor / Blazor").aliases(&["cshtml", "blazor"]).ext(&["cshtml", "razor"]).kw(&["@page", "@model", "@using", "@inject", "@namespace", "@inherits", "@layout", "@section", "@functions", "@code", "@if", "@else", "@foreach", "@for", "@while", "@switch", "@case", "@default", "@try", "@catch", "@finally", "@lock", "@await", "@addTagHelper", "@removeTagHelper", "@tagHelperPrefix", "@attribute", "@implements", "@typeparam", "@preservewhitespace", "@rendermode", "@streamRendering", "@bind", "@onclick", "@onchange", "@oninput"]).block(&[("@*", "*@")]),
    Language::new("blade", "Blade (Laravel)").ext(&["blade.php"]).kw(&["@extends", "@section", "@endsection", "@yield", "@include", "@includeIf", "@includeWhen", "@includeUnless", "@includeFirst", "@each", "@if", "@elseif", "@else", "@endif", "@unless", "@endunless", "@isset", "@endisset", "@empty", "@endempty", "@auth", "@endauth", "@guest", "@endguest", "@production", "@endproduction", "@env", "@endenv", "@hasSection", "@sectionMissing", "@switch", "@case", "@break", "@default", "@endswitch", "@for", "@endfor", "@foreach", "@endforeach", "@forelse", "@empty", "@endforelse", "@while", "@endwhile", "@continue", "@php", "@endphp", "@verbatim", "@endverbatim", "@csrf", "@method", "@error", "@enderror", "@class", "@checked", "@selected", "@disabled", "@readonly", "@required", "@style", "@props", "@aware", "@component", "@endcomponent", "@slot", "@endslot", "@push", "@endpush", "@stack", "@prepend", "@endprepend", "@once", "@endonce", "@pushOnce", "@endPushOnce", "@prependOnce", "@endPrependOnce", "@can", "@elsecan", "@endcan", "@cannot", "@elsecannot", "@endcannot", "@canany", "@elsecanany", "@endcanany"]).block(&[("{{--", "--}}")]),
    Language::new("typst", "Typst").aliases(&["typ"]).ext(&["typ"]).kw(&["let", "set", "show", "if", "else", "for", "in", "while", "break", "continue", "return", "import", "include", "as", "context", "none", "auto", "true", "false"]).line(C_COMMENTS).block(C_BLOCK),
    Language::new("d2", "D2 图表").ext(&["d2"]).kw(&["direction", "shape", "label", "style", "fill", "stroke", "stroke-width", "stroke-dash", "border-radius", "opacity", "font-size", "font-color", "bold", "italic", "underline", "text-transform", "multiple", "double-border", "shadow", "3d", "animated", "filled", "near", "width", "height", "top", "left", "grid-rows", "grid-columns", "grid-gap", "vertical-gap", "horizontal-gap", "class", "vars", "tooltip", "link", "icon", "constraint", "source-arrowhead", "target-arrowhead"]).line(HASH_COMMENT).kind(CodeKind::Diagram),
    Language::new("cypher", "Cypher (Neo4j)").aliases(&["neo4j"]).ext(&["cypher", "cyp"]).kw(&["MATCH", "OPTIONAL", "WHERE", "RETURN", "CREATE", "MERGE", "SET", "DELETE", "DETACH", "REMOVE", "WITH", "UNWIND", "ORDER", "BY", "SKIP", "LIMIT", "DISTINCT", "AS", "AND", "OR", "NOT", "XOR", "IN", "IS", "NULL", "STARTS", "ENDS", "CONTAINS", "CASE", "WHEN", "THEN", "ELSE", "END", "FOREACH", "LOAD", "CSV", "FROM", "CALL", "YIELD", "UNION", "ALL", "EXISTS", "COUNT", "COLLECT", "SHORTESTPATH", "ALLSHORTESTPATHS"]).line(C_COMMENTS).block(C_BLOCK).ci(),
    Language::new("sparql", "SPARQL").aliases(&["rq"]).ext(&["sparql", "rq"]).kw(&["SELECT", "CONSTRUCT", "ASK", "DESCRIBE", "WHERE", "PREFIX", "BASE", "FROM", "NAMED", "GRAPH", "OPTIONAL", "UNION", "FILTER", "BIND", "VALUES", "SERVICE", "MINUS", "EXISTS", "NOT", "IN", "AS", "DISTINCT", "REDUCED", "ORDER", "BY", "ASC", "DESC", "LIMIT", "OFFSET", "GROUP", "HAVING", "COUNT", "SUM", "MIN", "MAX", "AVG", "SAMPLE", "GROUP_CONCAT", "INSERT", "DELETE", "DATA", "INTO", "CLEAR", "DROP", "CREATE", "COPY", "MOVE", "ADD", "SILENT", "DEFAULT", "ALL"]).line(HASH_COMMENT).ci(),
    Language::new("promql", "PromQL").kw(&["sum", "min", "max", "avg", "group", "stddev", "stdvar", "count", "count_values", "bottomk", "topk", "quantile", "by", "without", "on", "ignoring", "group_left", "group_right", "offset", "bool", "and", "or", "unless", "rate", "irate", "increase", "delta", "deriv", "predict_linear", "histogram_quantile", "label_replace", "label_join", "abs", "ceil", "floor", "exp", "ln", "log2", "log10", "sqrt", "round", "sort", "sort_desc", "time", "timestamp", "vector", "scalar", "clamp", "clamp_max", "clamp_min"]).line(HASH_COMMENT),
    Language::new("http", "HTTP 请求").aliases(&["rest", "restclient"]).ext(&["http", "rest"]).kw(&["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "TRACE", "CONNECT", "HTTP/1.1", "HTTP/2", "Host", "Content-Type", "Authorization", "Accept", "User-Agent", "Cookie", "Cache-Control"]).line(HASH_COMMENT),
    Language::new("gitignore", ".gitignore").aliases(&["gitconfig", "gitattributes", "editorconfig", "npmrc", "dockerignore"]).ext(&["gitignore", "gitattributes", "editorconfig", "npmrc", "dockerignore"]).line(HASH_COMMENT).strings(&[]),
    Language::new("crontab", "Crontab 定时任务").aliases(&["cron"]).ext(&["cron", "crontab"]).kw(&["@reboot", "@yearly", "@annually", "@monthly", "@weekly", "@daily", "@midnight", "@hourly"]).line(HASH_COMMENT),
    Language::new("systemd", "systemd Unit").aliases(&["unit", "service", "timer", "socket", "mount", "automount", "swap", "target", "path", "slice", "scope"]).ext(&["service", "timer", "socket", "mount", "target", "path", "slice", "scope", "conf"]).kw(&["Unit", "Service", "Install", "Timer", "Socket", "Mount", "Automount", "Swap", "Path", "Slice", "Scope", "Description", "Documentation", "After", "Before", "Wants", "Requires", "Conflicts", "OnFailure", "Type", "ExecStart", "ExecStop", "ExecReload", "Restart", "RestartSec", "User", "Group", "WorkingDirectory", "Environment", "EnvironmentFile", "StandardOutput", "StandardError", "WantedBy", "RequiredBy", "Also", "Alias", "OnCalendar", "OnBootSec", "OnUnitActiveSec", "Persistent", "ListenStream", "ListenDatagram", "Accept", "What", "Where", "Options", "TimeoutSec", "KillMode", "PIDFile", "RemainAfterExit", "GuessMainPID", "Nice", "OOMScoreAdjust", "LimitNOFILE", "ProtectSystem", "ProtectHome", "PrivateTmp", "NoNewPrivileges", "CapabilityBoundingSet", "AmbientCapabilities"]).line(&["#", ";"]),
    Language::new("sshconfig", "SSH Config").aliases(&["ssh-config"]).kw(&["Host", "HostName", "User", "Port", "IdentityFile", "ProxyJump", "ProxyCommand", "ForwardAgent", "ForwardX11", "LocalForward", "RemoteForward", "DynamicForward", "ServerAliveInterval", "ServerAliveCountMax", "StrictHostKeyChecking", "UserKnownHostsFile", "GlobalKnownHostsFile", "PreferredAuthentications", "PubkeyAuthentication", "PasswordAuthentication", "ChallengeResponseAuthentication", "KbdInteractiveAuthentication", "GSSAPIAuthentication", "UseRoaming", "Compression", "TCPKeepAlive", "ConnectTimeout", "ConnectionAttempts", "ControlMaster", "ControlPath", "ControlPersist", "RequestTTY", "RemoteCommand", "SendEnv", "SetEnv", "Include", "Match", "CanonicalizeHostname", "CanonicalDomains", "CanonicalizeMaxDots", "CanonicalizeFallbackLocal", "CanonicalizePermittedCNAMEs", "PermitLocalCommand", "LocalCommand", "VisualHostKey", "VerifyHostKeyDNS", "UpdateHostKeys", "FingerprintHash", "HostKeyAlgorithms", "KexAlgorithms", "Ciphers", "MACs", "PubkeyAcceptedAlgorithms", "CASignatureAlgorithms", "CertificateFile", "IdentitiesOnly", "AddKeysToAgent", "PKCS11Provider", "SecurityKeyProvider", "LogLevel", "SyslogFacility", "BatchMode", "CheckHostIP", "HashKnownHosts", "HostbasedAuthentication", "RhostsRSAAuthentication", "RSAAuthentication", "Protocol", "EscapeChar", "ForkAfterAuthentication", "GatewayPorts", "ExitOnForwardFailure", "ClearAllForwardings", "PermitRemoteOpen", "StreamLocalBindMask", "StreamLocalBindUnlink", "Tunnel", "TunnelDevice", "PermitTunnel", "IPQoS", "RekeyLimit", "ServerAliveInterval"]).line(HASH_COMMENT).ci(),
    Language::new("jsonnet", "Jsonnet").aliases(&["libsonnet"]).ext(&["jsonnet", "libsonnet"]).kw(&["assert", "else", "error", "false", "for", "function", "if", "import", "importstr", "importbin", "in", "local", "null", "tailstrict", "then", "self", "super", "true"]).line(&["#", "//"]).block(C_BLOCK),
    Language::new("starlark", "Starlark / Bazel").aliases(&["bazel", "bzl", "build", "workspace", "buck", "pants"]).ext(&["bzl", "bazel", "star", "sky"]).kw(KW_PY).line(HASH_COMMENT).strings(STR_PY),
    Language::new("dhall", "Dhall").ext(&["dhall"]).kw(&["let", "in", "if", "then", "else", "forall", "Some", "None", "True", "False", "Natural", "Integer", "Double", "Text", "Bool", "List", "Optional", "Type", "Kind", "Sort", "merge", "toMap", "assert", "with", "using", "as"]).line(DASH_COMMENT).block(&[("{-", "-}")]),
    Language::new("cue", "CUE").ext(&["cue"]).kw(&["package", "import", "for", "in", "if", "let", "true", "false", "null", "string", "int", "float", "bool", "bytes", "number", "uint", "int8", "int16", "int32", "int64", "int128", "rune", "uint8", "uint16", "uint32", "uint64", "uint128", "float32", "float64"]).line(C_COMMENTS),
    Language::new("just", "just 命令运行器").aliases(&["justfile"]).ext(&["just", "justfile"]).kw(&["set", "alias", "export", "import", "mod", "shell", "dotenv-load", "positional-arguments", "windows-shell", "windows-powershell", "ignore-comments", "quiet", "tempdir", "working-directory", "fallback", "unstable", "allow-duplicate-recipes", "allow-duplicate-variables"]).line(HASH_COMMENT),
    Language::new("cairo", "Cairo (Starknet)").ext(&["cairo"]).kw(KW_RUST).line(C_COMMENTS).block(C_BLOCK),
    Language::new("tact", "Tact (TON)").ext(&["tact"]).kw(&["import", "contract", "trait", "struct", "message", "fun", "let", "var", "const", "if", "else", "while", "do", "until", "repeat", "foreach", "in", "return", "throw", "try", "catch", "native", "virtual", "override", "abstract", "extends", "init", "receive", "external", "get", "mutates", "true", "false", "null", "self", "map", "bounced", "sender", "context", "nativeThrow", "nativeRandom", "nativeSendMessage", "nativeReserve", "nativeDeploy", "nativeDeployContract", "nativeComputeDataSize", "nativeComputeContractAddress", "nativeComputeBasechainAddress", "nativeSetData", "nativeGetData"]).line(C_COMMENTS).block(C_BLOCK),
    Language::new("func", "FunC (TON)").aliases(&["funclib"]).ext(&["fc", "func"]).kw(&["int", "slice", "cell", "builder", "cont", "tuple", "var", "forall", "impure", "inline", "inline_ref", "method_id", "return", "if", "elseif", "else", "while", "do", "until", "repeat", "try", "catch", "throw", "throw_if", "throw_unless", "global", "const", "asm", "pragma", "version", "not-version", "allow-post-modification", "compute-asm-ltr", "msg-value", "msg-value-to", "recv_internal", "recv_external", "run_ticktock", "get_public_key", "seqno"]).line(&[";;"]).block(&[("{-", "-}")]),
];

/// Resolve a fence info string (or alias / extension) to a
/// language. Unknown ids fall back to plain text so the block
/// still renders as a code block, never as raw Markdown.
pub fn language(id: &str) -> &'static Language {
    let want = id.trim().to_ascii_lowercase();
    if want.is_empty() {
        return &LANGUAGES[0];
    }
    LANGUAGES
        .iter()
        .find(|lang| {
            lang.id == want
                || lang.aliases.iter().any(|a| a.eq_ignore_ascii_case(&want))
                || lang.extensions.iter().any(|e| *e == want)
        })
        .unwrap_or(&LANGUAGES[0])
}

/// Whether `id` is a known language id/alias (empty = plain).
pub fn is_known_language(id: &str) -> bool {
    let want = id.trim().to_ascii_lowercase();
    want.is_empty()
        || LANGUAGES.iter().any(|lang| {
            lang.id == want || lang.aliases.iter().any(|a| a.eq_ignore_ascii_case(&want))
        })
}

/// Fuzzy score: subsequence match with bonuses for prefix,
/// word-boundary and consecutive hits. `None` = no match.
/// Higher is better; used by the picker and completion.
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let q: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    let c: Vec<char> = candidate.chars().flat_map(char::to_lowercase).collect();
    let mut score = 0i32;
    let mut ci = 0usize;
    let mut prev_hit: Option<usize> = None;
    for (qi, qc) in q.iter().enumerate() {
        let mut found = None;
        while ci < c.len() {
            if c[ci] == *qc {
                found = Some(ci);
                ci += 1;
                break;
            }
            ci += 1;
        }
        let at = found?;
        score += 10;
        if at == 0 {
            score += 30;
        } else if matches!(c[at - 1], ' ' | '-' | '_' | '/' | '.' | '(') {
            score += 20;
        }
        if prev_hit == Some(at.wrapping_sub(1)) && qi > 0 {
            score += 15;
        }
        // Penalise gaps a little so tight matches win.
        if let Some(prev) = prev_hit {
            score -= (at - prev - 1).min(10) as i32;
        }
        prev_hit = Some(at);
    }
    // Exact / prefix matches of the whole candidate win outright.
    if c == q {
        score += 200;
    } else if c.starts_with(&q) {
        score += 80;
    }
    Some(score)
}

/// Languages matching `query` (name, id, alias, extension),
/// best first. Empty query returns the whole registry in
/// picker order — the list is never truncated.
pub fn search_languages(query: &str) -> Vec<&'static Language> {
    let query = query.trim();
    if query.is_empty() {
        return LANGUAGES.iter().collect();
    }
    let mut scored: Vec<(i32, usize, &'static Language)> = LANGUAGES
        .iter()
        .enumerate()
        .filter_map(|(index, lang)| {
            let mut best = fuzzy_score(query, lang.name)
                .into_iter()
                .chain(fuzzy_score(query, lang.id))
                .chain(lang.aliases.iter().filter_map(|a| fuzzy_score(query, a)))
                .chain(
                    lang.extensions
                        .iter()
                        .filter_map(|e| fuzzy_score(query, &format!(".{e}"))),
                )
                .max()?;
            // Exact id/alias hits always lead.
            if lang.id.eq_ignore_ascii_case(query)
                || lang.aliases.iter().any(|a| a.eq_ignore_ascii_case(query))
            {
                best += 500;
            }
            Some((best, index, lang))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, lang)| lang).collect()
}

// ---- Fenced block parsing ----

/// A parsed fenced code block (``` or ~~~).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FencedCode {
    /// Info-string language id as written (may be empty/unknown).
    pub info: String,
    /// Code body (no trailing newline).
    pub body: String,
    /// Fence character and length, preserved on rewrite.
    pub fence: char,
    pub fence_len: usize,
    /// False when the closing fence is missing.
    pub closed: bool,
}

/// Parse a block as a fenced code block. `None` when the first
/// line is not a fence. Indented (4-space) code blocks are not
/// claimed here — TextView still renders those.
pub fn parse_fence(block: &str) -> Option<FencedCode> {
    let trimmed = block.trim_matches(['\n', '\r']);
    let mut lines = trimmed.lines();
    let first = lines.next()?.trim_start();
    let fence = first.chars().next()?;
    if fence != '`' && fence != '~' {
        return None;
    }
    let fence_len = first.chars().take_while(|c| *c == fence).count();
    if fence_len < 3 {
        return None;
    }
    let info = first[fence_len..].trim();
    // A backtick fence's info string may not contain backticks.
    if fence == '`' && info.contains('`') {
        return None;
    }
    let info = info.split_whitespace().next().unwrap_or("").to_owned();
    let rest: Vec<&str> = lines.collect();
    let mut body_lines: Vec<&str> = Vec::new();
    let mut closed = false;
    for line in &rest {
        let t = line.trim();
        if t.len() >= fence_len && t.chars().all(|c| c == fence) {
            closed = true;
            break;
        }
        body_lines.push(line);
    }
    // No auto empty last line: trailing blank lines inside the
    // fence are not code lines (rendered card / copied code /
    // PNG must not show or carry one). Middle blanks stay.
    while body_lines.last().is_some_and(|line| line.trim().is_empty()) {
        body_lines.pop();
    }
    Some(FencedCode {
        info,
        body: body_lines.join("\n"),
        fence,
        fence_len,
        closed,
    })
}

/// Rewrite a fenced block with a new language id, keeping the
/// fence style and body byte-for-byte.
pub fn set_fence_language(block: &str, language_id: &str) -> Option<String> {
    let parsed = parse_fence(block)?;
    let fence: String = std::iter::repeat_n(parsed.fence, parsed.fence_len).collect();
    let mut out = format!("{fence}{language_id}\n{}", parsed.body);
    if !parsed.body.is_empty() {
        out.push('\n');
    }
    out.push_str(&fence);
    Some(out)
}

/// Find the fenced block containing byte `cursor` in a whole
/// document (source-editor completion). Returns (language id,
/// body, body byte range in the document).
pub fn fence_at(text: &str, cursor: usize) -> Option<(String, String, std::ops::Range<usize>)> {
    let mut offset = 0usize;
    let mut open: Option<(String, char, usize, usize)> = None; // info, fence, len, body start
    for line in text.split_inclusive('\n') {
        let line_start = offset;
        offset += line.len();
        let t = line.trim_start();
        match &open {
            None => {
                if let Some(f) = t.chars().next().filter(|c| *c == '`' || *c == '~') {
                    let len = t.chars().take_while(|c| *c == f).count();
                    if len >= 3 && !(f == '`' && t[len..].contains('`')) {
                        let info = t[len..].split_whitespace().next().unwrap_or("").to_owned();
                        open = Some((info, f, len, offset));
                    }
                }
            }
            Some((info, fence, len, body_start)) => {
                let tt = line.trim();
                if tt.len() >= *len && tt.chars().all(|c| c == *fence) {
                    if cursor >= *body_start && cursor <= line_start {
                        return Some((
                            info.clone(),
                            text[*body_start..line_start]
                                .trim_end_matches('\n')
                                .to_owned(),
                            *body_start..line_start,
                        ));
                    }
                    open = None;
                }
            }
        }
    }
    // Unclosed fence running to EOF still counts while typing.
    if let Some((info, _, _, body_start)) = open
        && cursor >= body_start
    {
        return Some((
            info,
            text[body_start..].trim_end_matches('\n').to_owned(),
            body_start..text.len(),
        ));
    }
    None
}

// ---- Tokenizer ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Plain,
    Keyword,
    Type,
    Function,
    String,
    Comment,
    Number,
    Operator,
    Punctuation,
    /// `@decorator`, `#include`, `$variable`, `::path` lead-ins.
    Meta,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub text: String,
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '$' || (c as u32) >= 0x80
}
fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$' || (c as u32) >= 0x80
}

/// Tokenize `code` for `lang`. Generic by design: comments and
/// strings come from the registry, keywords/types from its
/// lists, capitalised identifiers read as types, an identifier
/// directly followed by `(` reads as a function call. The
/// tokens always concatenate back to the exact input.
pub fn tokenize(lang: &Language, code: &str) -> Vec<Token> {
    if lang.kind == CodeKind::Plain {
        return vec![Token {
            kind: TokenKind::Plain,
            text: code.to_owned(),
        }];
    }
    let bytes = code.as_bytes();
    let mut tokens: Vec<Token> = Vec::new();
    let push = |kind: TokenKind, text: &str, tokens: &mut Vec<Token>| {
        if text.is_empty() {
            return;
        }
        if let Some(last) = tokens.last_mut()
            && last.kind == kind
            && matches!(kind, TokenKind::Plain | TokenKind::Operator)
        {
            last.text.push_str(text);
            return;
        }
        tokens.push(Token {
            kind,
            text: text.to_owned(),
        });
    };
    let mut i = 0usize;
    let mut line_start = true;
    while i < code.len() {
        let rest = &code[i..];
        let c = rest.chars().next().unwrap_or('\0');
        // Whitespace.
        if c.is_whitespace() {
            let end = rest
                .find(|ch: char| !ch.is_whitespace())
                .unwrap_or(rest.len());
            if rest[..end].contains('\n') {
                line_start = true;
            }
            push(TokenKind::Plain, &rest[..end], &mut tokens);
            i += end;
            continue;
        }
        // Block comments (longest opener wins).
        if let Some((open, close)) = lang
            .block_comments
            .iter()
            .filter(|(open, _)| rest.starts_with(open))
            .max_by_key(|(open, _)| open.len())
        {
            let end = rest[open.len()..]
                .find(close)
                .map(|at| open.len() + at + close.len())
                .unwrap_or(rest.len());
            push(TokenKind::Comment, &rest[..end], &mut tokens);
            i += end;
            line_start = false;
            continue;
        }
        // Line comments. `#` in C-like languages is a
        // preprocessor line, painted as meta instead — those
        // languages do not list `#` as a line comment, so this
        // branch is only for real comment markers.
        if let Some(marker) = lang
            .line_comments
            .iter()
            .filter(|m| rest.starts_with(**m))
            .max_by_key(|m| m.len())
        {
            // `--` must not eat a decrement / arrow in languages
            // where it is also an operator when directly glued
            // to an identifier on both sides; SQL/Lua/Haskell
            // treat it as comment regardless, keep it simple.
            let _ = marker;
            let end = rest.find('\n').unwrap_or(rest.len());
            push(TokenKind::Comment, &rest[..end], &mut tokens);
            i += end;
            continue;
        }
        // Preprocessor / directive line.
        if c == '#' && line_start && lang.line_comments.is_empty() {
            let end = rest.find('\n').unwrap_or(rest.len());
            push(TokenKind::Meta, &rest[..end], &mut tokens);
            i += end;
            continue;
        }
        // Strings (longest delimiter first).
        if let Some(delim) = lang
            .strings
            .iter()
            .filter(|d| !d.is_empty() && rest.starts_with(**d))
            .max_by_key(|d| d.len())
        {
            let triple = delim.len() >= 3;
            let mut j = delim.len();
            let inner = &rest[j..];
            let mut closed_at = None;
            let mut chars = inner.char_indices().peekable();
            while let Some((at, ch)) = chars.next() {
                if ch == '\\' && *delim != "`" {
                    // Skip the escaped char (raw strings in
                    // Rust/C# are approximated; highlighting
                    // only).
                    chars.next();
                    continue;
                }
                if inner[at..].starts_with(delim) {
                    closed_at = Some(at);
                    break;
                }
                if ch == '\n' && !triple && *delim != "`" {
                    break;
                }
            }
            j += closed_at
                .map(|at| at + delim.len())
                .unwrap_or_else(|| inner.find('\n').unwrap_or(inner.len()));
            push(TokenKind::String, &rest[..j], &mut tokens);
            i += j;
            line_start = false;
            continue;
        }
        // Numbers (hex/binary/octal, floats, exponents, suffixes).
        if c.is_ascii_digit()
            || (c == '.' && rest[1..].chars().next().is_some_and(|d| d.is_ascii_digit()))
        {
            let mut end = 0usize;
            let rb = rest.as_bytes();
            if rest.starts_with("0x") || rest.starts_with("0X") {
                end = 2 + rb[2..]
                    .iter()
                    .take_while(|b| b.is_ascii_hexdigit() || **b == b'_')
                    .count();
            } else if rest.starts_with("0b") || rest.starts_with("0B") {
                end = 2 + rb[2..]
                    .iter()
                    .take_while(|b| **b == b'0' || **b == b'1' || **b == b'_')
                    .count();
            } else {
                while end < rb.len()
                    && (rb[end].is_ascii_digit() || rb[end] == b'_' || rb[end] == b'.')
                {
                    // `1.method()` / `1..2` must not swallow dots.
                    if rb[end] == b'.' && !rb.get(end + 1).is_some_and(|b| b.is_ascii_digit()) {
                        break;
                    }
                    end += 1;
                }
                if end < rb.len() && (rb[end] == b'e' || rb[end] == b'E') {
                    let mut k = end + 1;
                    if k < rb.len() && (rb[k] == b'+' || rb[k] == b'-') {
                        k += 1;
                    }
                    if k < rb.len() && rb[k].is_ascii_digit() {
                        while k < rb.len() && rb[k].is_ascii_digit() {
                            k += 1;
                        }
                        end = k;
                    }
                }
            }
            // Unit / literal suffix (10px, 1.5f, 100ms, 5u64).
            while end < rb.len() && (rb[end].is_ascii_alphabetic() || rb[end] == b'%') {
                end += 1;
            }
            push(TokenKind::Number, &rest[..end], &mut tokens);
            i += end;
            line_start = false;
            continue;
        }
        // Decorators / attributes / variables with a sigil.
        if (c == '@' || c == '$' || c == '%')
            && rest[1..].chars().next().is_some_and(is_ident_start)
        {
            let end = 1 + rest[1..]
                .find(|ch: char| !is_ident_char(ch))
                .unwrap_or(rest.len() - 1);
            push(TokenKind::Meta, &rest[..end], &mut tokens);
            i += end;
            line_start = false;
            continue;
        }
        // Identifiers / keywords / types / calls. Hyphenated
        // names (CSS properties, Lisp) join when the language
        // lists hyphenated keywords or is CSS-like.
        if is_ident_start(c) {
            let hyphen_ok = lang.id == "css"
                || lang.id == "scss"
                || lang.id == "less"
                || lang.keywords.iter().any(|k| k.contains('-'));
            let mut end = rest
                .find(|ch: char| !is_ident_char(ch) && !(hyphen_ok && ch == '-'))
                .unwrap_or(rest.len());
            if hyphen_ok {
                while end > 0 && rest.as_bytes()[end - 1] == b'-' {
                    end -= 1;
                }
            }
            let word = &rest[..end];
            let is_kw = lang.keywords.iter().any(|k| {
                if lang.case_insensitive {
                    k.eq_ignore_ascii_case(word)
                } else {
                    *k == word
                }
            });
            let after = rest[end..].trim_start_matches([' ', '\t']);
            let kind = if is_kw {
                TokenKind::Keyword
            } else if lang.types.contains(&word)
                || word.chars().next().is_some_and(|ch| ch.is_uppercase())
                    && word.chars().any(|ch| ch.is_lowercase())
            {
                TokenKind::Type
            } else if after.starts_with('(') {
                TokenKind::Function
            } else {
                TokenKind::Plain
            };
            push(kind, word, &mut tokens);
            i += end;
            line_start = false;
            continue;
        }
        // Operators (multi-char first).
        const OPS: &[&str] = &[
            "===", "!==", "...", "..=", "->>", "-->>", "->", "=>", "==", "!=", "<=", ">=", "&&",
            "||", "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<", ">>", "::",
            ":=", "?.", "??", "**", "//", "/*", "*/", "<-", " |>", "|>", "<|", "~~", "=~", "!~",
        ];
        if let Some(op) = OPS.iter().find(|op| rest.starts_with(**op)) {
            push(TokenKind::Operator, op, &mut tokens);
            i += op.len();
            line_start = false;
            continue;
        }
        if "()[]{}<>,.;:".contains(c) {
            push(TokenKind::Punctuation, &rest[..c.len_utf8()], &mut tokens);
        } else if "+-*/%=!&|^~?".contains(c) {
            push(TokenKind::Operator, &rest[..c.len_utf8()], &mut tokens);
        } else {
            push(TokenKind::Plain, &rest[..c.len_utf8()], &mut tokens);
        }
        i += c.len_utf8();
        if c != '\n' {
            line_start = false;
        }
        let _ = bytes;
    }
    tokens
}

// ---- Diagnostics ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeProblem {
    /// Opening bracket never closed (line of the opener).
    UnclosedBracket(char),
    /// Closing bracket with no matching opener.
    UnmatchedBracket(char),
    /// Closing bracket does not match the innermost opener.
    MismatchedBracket { open: char, close: char },
    /// String literal runs to end of line / block unclosed.
    UnclosedString,
    /// Block comment never closed.
    UnclosedComment,
    /// Fence itself missing its closing fence.
    UnclosedFence,
    /// Diagram line the parser could not use.
    DiagramLine,
    /// Mind-map indentation jumps more than one level.
    MindmapIndent,
    /// Graphviz: missing digraph/graph header or closing brace.
    GraphvizShape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodeDiagnostic {
    /// 1-based line inside the code body.
    pub line: usize,
    pub problem: CodeProblem,
}

fn line_of(code: &str, byte: usize) -> usize {
    code[..byte.min(code.len())].matches('\n').count() + 1
}

/// Syntax problems worth showing under the block: bracket /
/// quote / comment pairing for code, plus diagram-shape checks
/// for Mermaid (via the existing parser), Graphviz and
/// mind maps. Deliberately conservative — only structural
/// mistakes a generic checker can be sure about, never a
/// guess at full grammar.
pub fn diagnostics(lang: &Language, code: &str) -> Vec<CodeDiagnostic> {
    let mut out: Vec<CodeDiagnostic> = Vec::new();
    match lang.id {
        "mermaid" => {
            for d in crate::mermaid_diagnostics(code) {
                out.push(CodeDiagnostic {
                    line: d.line,
                    problem: CodeProblem::DiagramLine,
                });
            }
            return out;
        }
        "mindmap" => return mindmap_diagnostics(code),
        "graphviz" => {
            out.extend(graphviz_diagnostics(code));
            // Fall through to bracket checks too (braces).
        }
        _ => {}
    }
    if lang.kind == CodeKind::Plain {
        return out;
    }
    // Walk tokens; strings/comments are single tokens, so
    // brackets inside them never count. An unterminated string
    // token is one that does not end with its delimiter.
    let tokens = tokenize(lang, code);
    let mut offset = 0usize;
    let mut stack: Vec<(char, usize)> = Vec::new();
    for token in &tokens {
        let start = offset;
        offset += token.text.len();
        match token.kind {
            TokenKind::String => {
                let text = token.text.as_str();
                let delim = lang
                    .strings
                    .iter()
                    .filter(|d| text.starts_with(**d))
                    .max_by_key(|d| d.len());
                if let Some(delim) = delim
                    && (text.len() < delim.len() * 2 || !text.ends_with(delim))
                {
                    out.push(CodeDiagnostic {
                        line: line_of(code, start),
                        problem: CodeProblem::UnclosedString,
                    });
                }
            }
            TokenKind::Comment => {
                if let Some((_open, close)) = lang
                    .block_comments
                    .iter()
                    .find(|(open, _)| token.text.starts_with(open))
                    && !token.text.ends_with(close)
                {
                    out.push(CodeDiagnostic {
                        line: line_of(code, start),
                        problem: CodeProblem::UnclosedComment,
                    });
                }
            }
            TokenKind::Punctuation => {
                for (at, ch) in token.text.char_indices() {
                    match ch {
                        '(' | '[' | '{' => stack.push((ch, start + at)),
                        ')' | ']' | '}' => {
                            let want = match ch {
                                ')' => '(',
                                ']' => '[',
                                _ => '{',
                            };
                            match stack.pop() {
                                None => out.push(CodeDiagnostic {
                                    line: line_of(code, start + at),
                                    problem: CodeProblem::UnmatchedBracket(ch),
                                }),
                                Some((open, _)) if open != want => {
                                    out.push(CodeDiagnostic {
                                        line: line_of(code, start + at),
                                        problem: CodeProblem::MismatchedBracket { open, close: ch },
                                    });
                                }
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    // Report the innermost unclosed opener only — one clear
    // pointer beats a cascade.
    if let Some((open, at)) = stack.last() {
        out.push(CodeDiagnostic {
            line: line_of(code, *at),
            problem: CodeProblem::UnclosedBracket(*open),
        });
    }
    out.sort_by_key(|d| d.line);
    out.dedup();
    out.truncate(5);
    out
}

fn mindmap_diagnostics(code: &str) -> Vec<CodeDiagnostic> {
    let mut out = Vec::new();
    let mut prev_level: Option<usize> = None;
    for (index, raw) in code.lines().enumerate() {
        if raw.trim().is_empty() {
            continue;
        }
        let level = mindmap_level(raw);
        if let Some(prev) = prev_level
            && level > prev + 1
        {
            out.push(CodeDiagnostic {
                line: index + 1,
                problem: CodeProblem::MindmapIndent,
            });
        }
        prev_level = Some(level);
    }
    out.truncate(5);
    out
}

fn graphviz_diagnostics(code: &str) -> Vec<CodeDiagnostic> {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return vec![CodeDiagnostic {
            line: 1,
            problem: CodeProblem::GraphvizShape,
        }];
    }
    let lower = trimmed.to_ascii_lowercase();
    let head_ok = ["digraph", "graph", "strict digraph", "strict graph"]
        .iter()
        .any(|h| lower.starts_with(h));
    if !head_ok || !trimmed.contains('{') {
        return vec![CodeDiagnostic {
            line: 1,
            problem: CodeProblem::GraphvizShape,
        }];
    }
    Vec::new()
}

// ---- Completion ----

/// Candidate category, IDEA-style: the dropdown shows an icon
/// and a label per category so a keyword never looks like a
/// variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
    Keyword,
    Snippet,
    Type,
    Variable,
    Constant,
    Function,
    Method,
    Class,
    Field,
    Parameter,
}

/// Where a candidate comes from (shown as the source note).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionSource {
    /// Reserved word of the block's selected language.
    LanguageKeyword,
    /// Built-in type of the selected language.
    BuiltinType,
    /// Built-in / standard-library function of the language.
    BuiltinFunction,
    /// Snippet template for the selected language.
    Snippet,
    /// Identifier defined earlier in this same code block
    /// (1-based line of its definition).
    DefinedInBlock { line: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    pub label: String,
    /// Text inserted in place of the typed prefix; `$0` is the
    /// caret landing spot (removed on insert).
    pub insert: String,
    pub kind: CompletionKind,
    pub source: CompletionSource,
}

/// One identifier defined in a code block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinedSymbol {
    pub name: String,
    pub kind: CompletionKind,
    /// 1-based definition line inside the block.
    pub line: usize,
    /// Byte offset of the definition name.
    pub offset: usize,
}

/// The identifier prefix ending at `cursor` (byte offset) and
/// its start. Empty when the caret is not after an identifier.
pub fn completion_prefix(code: &str, cursor: usize) -> (usize, String) {
    let cursor = cursor.min(code.len());
    let mut start = cursor;
    for (at, ch) in code[..cursor].char_indices().rev() {
        if is_ident_char(ch) || ch == '-' {
            start = at;
        } else {
            break;
        }
    }
    (start, code[start..cursor].to_owned())
}

/// Blank out strings and comments (keeping byte offsets and
/// newlines) so definition scanning never reads inside them.
fn blank_strings_comments(lang: &Language, code: &str) -> String {
    let mut out = String::with_capacity(code.len());
    for token in tokenize(lang, code) {
        if matches!(token.kind, TokenKind::String | TokenKind::Comment) {
            for ch in token.text.chars() {
                out.push(if ch == '\n' { '\n' } else { ' ' });
            }
        } else {
            out.push_str(&token.text);
        }
    }
    out
}

fn is_all_caps(name: &str) -> bool {
    name.chars().any(|c| c.is_alphabetic())
        && name.chars().all(|c| !c.is_alphabetic() || c.is_uppercase())
}

fn ident_at(text: &str) -> Option<(&str, usize)> {
    let start = text.find(|c: char| is_ident_start(c))?;
    // Only whitespace / sigils may precede the name.
    if !text[..start]
        .chars()
        .all(|c| c.is_whitespace() || matches!(c, '*' | '&' | '$' | '@' | '#' | '('))
    {
        return None;
    }
    let rest = &text[start..];
    let end = rest.find(|c: char| !is_ident_char(c)).unwrap_or(rest.len());
    Some((&rest[..end], start))
}

/// Extract identifiers defined in this block, classified:
/// variables, constants, functions, methods (defined inside a
/// class body), classes/types, fields and parameters. Generic
/// line-pattern scanning across language families — it reads
/// definition introducers (`let`/`const`/`fn`/`def`/`class`/…)
/// and assignment shapes, never guesses from mere uses, so a
/// name only becomes a candidate after it is defined.
pub fn defined_symbols(lang: &Language, code: &str) -> Vec<DefinedSymbol> {
    let blanked = blank_strings_comments(lang, code);
    let mut symbols: Vec<DefinedSymbol> = Vec::new();
    let mut class_indent: Option<usize> = None;
    let mut fn_indent: Option<usize> = None;
    let mut offset = 0usize;
    let add = |symbols: &mut Vec<DefinedSymbol>,
               name: &str,
               kind: CompletionKind,
               line: usize,
               at: usize| {
        if name.chars().count() < 2
            || lang.keywords.contains(&name)
            || matches!(
                name,
                "self" | "this" | "super" | "true" | "false" | "null" | "nil" | "None"
            )
        {
            return;
        }
        // First definition wins for the source note; a later
        // redefinition only upgrades a variable to a constant
        // shape never happens, keep it simple.
        if symbols.iter().any(|s| s.name == name) {
            return;
        }
        symbols.push(DefinedSymbol {
            name: name.to_owned(),
            kind,
            line,
            offset: at,
        });
    };
    for (index, raw_line) in blanked.lines().enumerate() {
        let line_no = index + 1;
        let line_start = offset;
        offset += raw_line.len() + 1;
        let indent = raw_line.len() - raw_line.trim_start().len();
        let line = raw_line.trim_start();
        if line.is_empty() {
            continue;
        }
        if fn_indent.is_some_and(|fi| indent <= fi) && !line.starts_with(['}', ')', ']']) {
            fn_indent = None;
        }
        if class_indent.is_some_and(|ci| indent <= ci) && !line.starts_with(['}', ')', ']']) {
            // Dedented back out of the class body (brace
            // languages keep class_indent until a dedent line
            // that is not the closing brace).
            if indent < class_indent.unwrap_or(0) {
                class_indent = None;
            }
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        // Skip visibility / modifier lead-ins.
        let mut w = 0usize;
        while w < words.len()
            && matches!(
                words[w],
                "pub"
                    | "public"
                    | "private"
                    | "protected"
                    | "static"
                    | "async"
                    | "export"
                    | "default"
                    | "abstract"
                    | "final"
                    | "override"
                    | "virtual"
                    | "inline"
                    | "extern"
                    | "unsafe"
                    | "suspend"
                    | "open"
                    | "internal"
                    | "sealed"
                    | "data"
                    | "late"
                    | "declare"
                    | "readonly"
            )
        {
            w += 1;
        }
        let head = words.get(w).copied().unwrap_or("");
        let after_head = line
            .splitn(w + 2, char::is_whitespace)
            .nth(w + 1)
            .unwrap_or("");
        let in_class = class_indent.is_some_and(|ci| indent > ci);
        match head {
            // Functions / methods.
            "fn" | "def" | "func" | "function" | "fun" | "sub" | "proc" | "method"
            | "procedure" | "FUNCTION" | "PROCEDURE" => {
                if let Some((name, at)) = ident_at(after_head) {
                    let kind = if in_class {
                        CompletionKind::Method
                    } else {
                        CompletionKind::Function
                    };
                    fn_indent = Some(indent);
                    add(&mut symbols, name, kind, line_no, line_start + indent + at);
                    // Parameters of this definition.
                    if let Some(open) = line.find('(')
                        && let Some(close) = line[open..].find(')')
                    {
                        for param in line[open + 1..open + close].split(',') {
                            let param = param.trim().trim_start_matches("mut ");
                            if let Some((pname, _)) = ident_at(param)
                                && !matches!(pname, "self" | "this" | "cls")
                            {
                                add(
                                    &mut symbols,
                                    pname,
                                    CompletionKind::Parameter,
                                    line_no,
                                    line_start + indent,
                                );
                            }
                        }
                    }
                }
                continue;
            }
            // Classes and type-like definitions.
            "class" | "struct" | "enum" | "interface" | "trait" | "protocol" | "module"
            | "namespace" | "object" | "record" | "impl" | "type" | "typedef" | "union"
            | "actor" | "extension" | "CLASS" | "STRUCT" => {
                if let Some((name, at)) = ident_at(after_head) {
                    add(
                        &mut symbols,
                        name,
                        CompletionKind::Class,
                        line_no,
                        line_start + indent + at,
                    );
                    if matches!(head, "class" | "struct" | "interface" | "trait" | "object") {
                        class_indent = Some(indent);
                    }
                }
                continue;
            }
            // Constants.
            "const" | "constexpr" | "constant" | "CONST" | "define" => {
                if let Some((name, at)) = ident_at(after_head.trim_start_matches("mut ")) {
                    add(
                        &mut symbols,
                        name,
                        CompletionKind::Constant,
                        line_no,
                        line_start + indent + at,
                    );
                }
                continue;
            }
            // Variables with an introducer (possibly several:
            // let a = 1, b = 2).
            "let" | "var" | "val" | "local" | "dim" | "my" | "our" | "mut" | "auto" | "set"
            | "declare" | "final" => {
                let rest = after_head.trim_start_matches("mut ");
                for part in rest.split(',') {
                    if let Some((name, at)) = ident_at(part) {
                        let kind = if is_all_caps(name) {
                            CompletionKind::Constant
                        } else {
                            CompletionKind::Variable
                        };
                        add(&mut symbols, name, kind, line_no, line_start + indent + at);
                    }
                    // Only the first name when an initializer
                    // with commas follows (call arguments etc.).
                    if part.contains('=') || part.contains('(') {
                        break;
                    }
                }
                continue;
            }
            // Loop variables.
            "for" | "foreach" => {
                let rest = after_head.trim_start_matches(['(', ' ']);
                let rest = rest
                    .strip_prefix("let ")
                    .or_else(|| rest.strip_prefix("var "))
                    .or_else(|| rest.strip_prefix("const "))
                    .unwrap_or(rest);
                if let Some((name, at)) = ident_at(rest) {
                    add(
                        &mut symbols,
                        name,
                        CompletionKind::Variable,
                        line_no,
                        line_start + indent + at,
                    );
                }
                continue;
            }
            _ => {}
        }
        // C-family declaration: `int count = 0;` / `String name;`
        // (type word, then name, then = ; , ( or [).
        if words.len() >= 2
            && (lang.types.contains(&head) || head.chars().next().is_some_and(|c| c.is_uppercase()))
            && let Some((name, at)) = ident_at(after_head)
            && after_head[at + name.len()..]
                .trim_start()
                .starts_with(['=', ';', ',', '(', '[', ':'])
            && !after_head[at + name.len()..].trim_start().starts_with("==")
        {
            let kind = if after_head[at + name.len()..].trim_start().starts_with('(') {
                if in_class {
                    CompletionKind::Method
                } else {
                    CompletionKind::Function
                }
            } else if in_class {
                CompletionKind::Field
            } else if is_all_caps(name) {
                CompletionKind::Constant
            } else {
                CompletionKind::Variable
            };
            add(&mut symbols, name, kind, line_no, line_start + indent + at);
            continue;
        }
        // Field assignment: self.x = / this.x = / obj.x =
        if let Some(dot) = line.find('.')
            && let Some((name, at)) = ident_at(&line[dot + 1..])
            && line[dot + 1 + at + name.len()..]
                .trim_start()
                .starts_with('=')
            && !line[dot + 1 + at + name.len()..]
                .trim_start()
                .starts_with("==")
        {
            add(
                &mut symbols,
                name,
                CompletionKind::Field,
                line_no,
                line_start + indent + dot + 1 + at,
            );
            continue;
        }
        // Plain assignment definition: name = / name := / name <-
        // at line start (Python, Ruby, Lua, Go, R, shell…).
        if let Some((name, at)) = ident_at(line)
            && at == 0
        {
            let rest = line[name.len()..].trim_start();
            if (rest.starts_with('=') && !rest.starts_with("==") && !rest.starts_with("=>"))
                || rest.starts_with(":=")
                || rest.starts_with("<-")
            {
                let kind = if is_all_caps(name) {
                    CompletionKind::Constant
                } else if in_class && fn_indent.is_none() {
                    // Directly in the class body: a field.
                    // Inside a method it is a local variable.
                    CompletionKind::Field
                } else {
                    CompletionKind::Variable
                };
                add(&mut symbols, name, kind, line_no, line_start + indent);
                continue;
            }
            // CSS custom property / selector-ish definitions.
            if lang.id == "css" || lang.id == "scss" || lang.id == "less" {
                continue;
            }
        }
        // Struct/class field line: `name: Type,` inside a class.
        if in_class
            && let Some((name, at)) = ident_at(line)
            && at == 0
            && line[name.len()..].trim_start().starts_with(':')
        {
            add(
                &mut symbols,
                name,
                CompletionKind::Field,
                line_no,
                line_start + indent,
            );
        }
    }
    // Inline definitions sharing a line with other code
    // (`fn main() { let counter = 0; }`): scan introducer
    // words anywhere in the block.
    let mut line_offset = 0usize;
    for (index, raw_line) in blanked.lines().enumerate() {
        let this_line = line_offset;
        line_offset += raw_line.len() + 1;
        let mut search_from = 0usize;
        while search_from < raw_line.len() {
            let rest = &raw_line[search_from..];
            let Some(word_start) = rest.find(|c: char| is_ident_start(c)) else {
                break;
            };
            let word_at = search_from + word_start;
            let word_end = raw_line[word_at..]
                .find(|c: char| !is_ident_char(c))
                .map(|at| word_at + at)
                .unwrap_or(raw_line.len());
            let word = &raw_line[word_at..word_end];
            let kind = match word {
                "let" | "var" | "val" | "local" => Some(CompletionKind::Variable),
                "const" | "constexpr" => Some(CompletionKind::Constant),
                "fn" | "def" | "func" | "function" | "fun" => Some(CompletionKind::Function),
                "class" | "struct" | "enum" | "interface" | "trait" => Some(CompletionKind::Class),
                _ => None,
            };
            if let Some(kind) = kind {
                let after = raw_line[word_end..].trim_start_matches("mut ");
                if let Some((name, at)) = ident_at(after) {
                    // `if let Some(x)` binds a pattern, not a
                    // variable named Some.
                    let pattern = kind == CompletionKind::Variable
                        && name.chars().next().is_some_and(|c| c.is_uppercase());
                    if !pattern {
                        add(
                            &mut symbols,
                            name,
                            kind,
                            index + 1,
                            this_line + word_end + at,
                        );
                    }
                }
            }
            search_from = word_end.max(word_at + 1);
        }
    }
    symbols
}

/// True when the caret sits where a *new* name is being
/// defined (right after `let`/`const`/`fn`/`class`/…): the
/// first definition gets no completion — you are inventing
/// the name, there is nothing to complete from yet.
pub fn at_definition_site(code: &str, prefix_start: usize) -> bool {
    let before = &code[..prefix_start.min(code.len())];
    let line = before.rsplit('\n').next().unwrap_or("");
    let words: Vec<&str> = line.split_whitespace().collect();
    let Some(last) = words.last() else {
        return false;
    };
    // The prefix must be the first identifier after the
    // introducer (modifiers may sit between: `let mut cou`,
    // `pub fn cou`, `static final COU`).
    let introducers = [
        "let",
        "var",
        "val",
        "const",
        "constexpr",
        "fn",
        "def",
        "func",
        "function",
        "fun",
        "class",
        "struct",
        "enum",
        "interface",
        "trait",
        "protocol",
        "module",
        "namespace",
        "object",
        "record",
        "type",
        "local",
        "dim",
        "my",
        "our",
        "sub",
        "proc",
        "method",
        "procedure",
        "actor",
        "extension",
        "union",
        "typedef",
        "impl",
    ];
    let modifiers = [
        "pub",
        "public",
        "private",
        "protected",
        "static",
        "async",
        "export",
        "abstract",
        "final",
        "mut",
        "readonly",
        "declare",
        "late",
        "sealed",
        "data",
        "open",
        "internal",
        "override",
        "virtual",
        "inline",
        "extern",
        "unsafe",
    ];
    let mut i = words.len();
    // Walk back over modifiers to the introducer.
    while i > 0 && modifiers.contains(&words[i - 1]) {
        i -= 1;
    }
    if i > 0 && introducers.contains(&words[i - 1]) {
        // Everything before the introducer on the line must be
        // modifiers only, otherwise this is an expression
        // (`x = let` is not a thing, but `return fn` closures
        // still define a name — allow a short lead-in).
        return true;
    }
    let _ = last;
    false
}

/// Completion candidates for `prefix` at `cursor` (byte offset
/// inside the block body) in the block's selected language:
/// defined identifiers from this block first (variables,
/// constants, functions, methods, classes, fields,
/// parameters — only after they are defined; variables and
/// friends must be defined before the caret, functions and
/// classes may be forward-referenced), then the language's
/// keywords (typing the first letters is enough), snippets
/// and built-in types. At a definition site there are no
/// candidates at all.
pub fn completions(
    lang: &Language,
    code: &str,
    prefix: &str,
    cursor: usize,
    limit: usize,
) -> Vec<Completion> {
    let (prefix_start, _) = completion_prefix(code, cursor);
    if at_definition_site(code, prefix_start) {
        return Vec::new();
    }
    let mut scored: Vec<(i32, Completion)> = Vec::new();
    let mut consider =
        |label: &str, insert: String, kind: CompletionKind, source: CompletionSource| {
            if label == prefix {
                return;
            }
            let Some(mut score) = fuzzy_score(prefix, label) else {
                return;
            };
            if label
                .to_ascii_lowercase()
                .starts_with(&prefix.to_ascii_lowercase())
            {
                score += 120;
            }
            score += match kind {
                // Defined identifiers are what you usually want;
                // keywords next (first-letters typing), then
                // snippets and types.
                CompletionKind::Variable
                | CompletionKind::Constant
                | CompletionKind::Parameter
                | CompletionKind::Field => 60,
                CompletionKind::Function | CompletionKind::Method => 55,
                CompletionKind::Class => 50,
                CompletionKind::Keyword => 40,
                CompletionKind::Snippet => 30,
                CompletionKind::Type => 20,
            };
            scored.push((
                score,
                Completion {
                    label: label.to_owned(),
                    insert,
                    kind,
                    source,
                },
            ));
        };
    for symbol in defined_symbols(lang, code) {
        // Scope rule: variables/constants/parameters/fields
        // only complete after their definition; functions,
        // methods and classes are visible block-wide.
        let block_wide = matches!(
            symbol.kind,
            CompletionKind::Function | CompletionKind::Method | CompletionKind::Class
        );
        if !block_wide && symbol.offset >= prefix_start {
            continue;
        }
        // The name being typed right now is not its own
        // candidate (its definition is this very spot).
        if symbol.offset == prefix_start {
            continue;
        }
        let insert = if matches!(
            symbol.kind,
            CompletionKind::Function | CompletionKind::Method
        ) {
            format!("{}($0)", symbol.name)
        } else {
            symbol.name.clone()
        };
        consider(
            &symbol.name.clone(),
            insert,
            symbol.kind,
            CompletionSource::DefinedInBlock { line: symbol.line },
        );
    }
    for kw in lang.keywords {
        consider(
            kw,
            (*kw).to_owned(),
            CompletionKind::Keyword,
            CompletionSource::LanguageKeyword,
        );
    }
    for name in crate::code_builtins::builtins_for(lang.id) {
        // Plain/dotted identifiers and macros insert as a call;
        // directives, properties and tags insert as-is.
        let callable = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '!' | '$'));
        let insert = if callable {
            format!("{name}($0)")
        } else {
            (*name).to_owned()
        };
        consider(
            name,
            insert,
            CompletionKind::Function,
            CompletionSource::BuiltinFunction,
        );
    }
    for ty in lang.types {
        consider(
            ty,
            (*ty).to_owned(),
            CompletionKind::Type,
            CompletionSource::BuiltinType,
        );
    }
    for (label, insert) in lang.snippets {
        consider(
            label,
            (*insert).to_owned(),
            CompletionKind::Snippet,
            CompletionSource::Snippet,
        );
    }
    // Same label from several sources (println! is both a
    // snippet and a builtin): keep the richer entry — defined
    // in block, then snippet/keyword/type — over the builtin.
    let rich: std::collections::HashSet<String> = scored
        .iter()
        .filter(|(_, c)| c.source != CompletionSource::BuiltinFunction)
        .map(|(_, c)| c.label.clone())
        .collect();
    scored.retain(|(_, c)| {
        c.source != CompletionSource::BuiltinFunction || !rich.contains(c.label.as_str())
    });
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.label.cmp(&b.1.label)));
    scored.dedup_by(|a, b| a.1.label == b.1.label && a.1.kind == b.1.kind);
    scored.truncate(limit);
    scored.into_iter().map(|(_, c)| c).collect()
}

/// Apply a completion: replace `prefix_start..cursor` with the
/// insert text; returns (new code, new caret). `$0` in the
/// insert marks the caret; without it the caret lands after.
pub fn apply_completion(
    code: &str,
    prefix_start: usize,
    cursor: usize,
    insert: &str,
) -> (String, usize) {
    let (clean, caret_in_insert) = match insert.find("$0") {
        Some(at) => (format!("{}{}", &insert[..at], &insert[at + 2..]), at),
        None => (insert.to_owned(), insert.len()),
    };
    let mut out = String::with_capacity(code.len() + clean.len());
    out.push_str(&code[..prefix_start.min(code.len())]);
    out.push_str(&clean);
    out.push_str(&code[cursor.min(code.len())..]);
    (out, prefix_start + caret_in_insert)
}

// ---- Diagrams (mind map + Graphviz) ----

/// One node of a parsed diagram, ready for native drawing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagramNode {
    pub id: String,
    pub label: String,
    /// Tree depth for mind maps; BFS layer hint for Graphviz.
    pub depth: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagramEdge {
    pub from: usize,
    pub to: usize,
    pub label: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diagram {
    pub nodes: Vec<DiagramNode>,
    pub edges: Vec<DiagramEdge>,
    /// Left-to-right instead of top-to-bottom.
    pub horizontal: bool,
}

fn mindmap_level(raw: &str) -> usize {
    let mut level = 0usize;
    let chars = raw.chars();
    // Heading markers count as levels too (# root, ## branch).
    let trimmed = raw.trim_start();
    if trimmed.starts_with('#') {
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with([' ', '\t']) {
            return hashes - 1;
        }
    }
    for c in chars {
        match c {
            ' ' => level += 1,
            '\t' => level += 2,
            _ => break,
        }
    }
    // Two spaces per level is the common outline step.
    level.div_ceil(2)
}

fn mindmap_label(raw: &str) -> String {
    let mut text = raw.trim();
    // Strip outline markers: #, -, *, +, 1. and Mermaid
    // mindmap shapes root((x)) / id[x] / id(x).
    text = text.trim_start_matches('#').trim_start();
    for marker in ["- ", "* ", "+ "] {
        if let Some(rest) = text.strip_prefix(marker) {
            text = rest.trim_start();
            break;
        }
    }
    if let Some(rest) = text.strip_prefix("root") {
        let rest = rest.trim_start();
        if let Some(inner) = rest
            .strip_prefix("((")
            .and_then(|r| r.strip_suffix("))"))
            .or_else(|| rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')))
            .or_else(|| rest.strip_prefix('[').and_then(|r| r.strip_suffix(']')))
        {
            return inner.trim().to_owned();
        }
    }
    // `id[label]` / `id(label)` / `id{{label}}`.
    if let Some(open) = text.find(['[', '(', '{'])
        && text.ends_with([']', ')', '}'])
    {
        let inner = &text[open + 1..text.len() - 1];
        let inner = inner.trim_matches(['[', ']', '(', ')', '{', '}']).trim();
        if !inner.is_empty() {
            return inner.to_owned();
        }
    }
    text.trim_matches(['"', '\'']).to_owned()
}

/// Parse a mind map: indented outline, Markdown headings/lists,
/// or Mermaid `mindmap` syntax. Parent = nearest previous line
/// one level up.
pub fn parse_mindmap(code: &str) -> Diagram {
    let mut diagram = Diagram {
        horizontal: true,
        ..Default::default()
    };
    let mut stack: Vec<(usize, usize)> = Vec::new(); // (level, node index)
    for raw in code.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed == "mindmap" || trimmed.starts_with("%%") {
            continue;
        }
        let level = mindmap_level(raw);
        let label = mindmap_label(raw);
        if label.is_empty() {
            continue;
        }
        let index = diagram.nodes.len();
        diagram.nodes.push(DiagramNode {
            id: format!("n{index}"),
            label,
            depth: level,
        });
        while stack.last().is_some_and(|(l, _)| *l >= level) {
            stack.pop();
        }
        if let Some((_, parent)) = stack.last() {
            diagram.edges.push(DiagramEdge {
                from: *parent,
                to: index,
                label: None,
            });
        }
        stack.push((level, index));
    }
    diagram
}

/// Parse Graphviz DOT (the common subset): `digraph { a -> b
/// [label="x"]; c [label="节点"]; rankdir=LR; }`. Unknown
/// attributes are ignored, never fatal.
pub fn parse_graphviz(code: &str) -> Diagram {
    let mut diagram = Diagram::default();
    let mut index_of: HashMap<String, usize> = HashMap::new();
    let node = |diagram: &mut Diagram, index_of: &mut HashMap<String, usize>, id: &str| {
        if let Some(&at) = index_of.get(id) {
            return at;
        }
        let at = diagram.nodes.len();
        diagram.nodes.push(DiagramNode {
            id: id.to_owned(),
            label: id.trim_matches('"').to_owned(),
            depth: 0,
        });
        index_of.insert(id.to_owned(), at);
        at
    };
    // Strip comments, then split statements on ; and newlines
    // outside brackets/quotes (approximation is fine here).
    let mut cleaned = String::with_capacity(code.len());
    let mut rest = code;
    loop {
        if let Some(at) = rest.find("/*") {
            cleaned.push_str(&rest[..at]);
            match rest[at..].find("*/") {
                Some(end) => rest = &rest[at + end + 2..],
                None => break,
            }
        } else {
            cleaned.push_str(rest);
            break;
        }
    }
    let body = match (cleaned.find('{'), cleaned.rfind('}')) {
        (Some(open), Some(close)) if close > open => &cleaned[open + 1..close],
        _ => cleaned.as_str(),
    };
    for statement in body.split([';', '\n']) {
        let statement = statement.trim().trim_end_matches(',');
        if statement.is_empty() || statement.starts_with("//") || statement.starts_with('#') {
            continue;
        }
        let lower = statement.to_ascii_lowercase();
        if lower.starts_with("rankdir") {
            if lower.contains("lr") || lower.contains("rl") {
                diagram.horizontal = true;
            }
            continue;
        }
        if lower.starts_with("graph ")
            || lower.starts_with("node ")
            || lower.starts_with("edge ")
            || lower.starts_with("subgraph")
            || statement == "}"
        {
            continue;
        }
        // Split off [attrs].
        let (main, attrs) = match statement.find('[') {
            Some(at) => (
                statement[..at].trim(),
                statement[at..].trim_matches(['[', ']']),
            ),
            None => (statement, ""),
        };
        let label = dot_attr(attrs, "label");
        // Edge chain a -> b -> c / a -- b.
        let arrow = if main.contains("->") {
            Some("->")
        } else if main.contains("--") {
            Some("--")
        } else {
            None
        };
        if let Some(arrow) = arrow {
            let ids: Vec<&str> = main
                .split(arrow)
                .map(|s| s.trim().trim_matches('"'))
                .filter(|s| !s.is_empty())
                .collect();
            let mut prev: Option<usize> = None;
            for id in ids {
                let at = node(&mut diagram, &mut index_of, id);
                if let Some(from) = prev {
                    diagram.edges.push(DiagramEdge {
                        from,
                        to: at,
                        label: label.clone(),
                    });
                }
                prev = Some(at);
            }
        } else if !main.contains('=') {
            // Node declaration, possibly `a, b, c [label=..]`.
            for id in main.split(',') {
                let id = id.trim().trim_matches('"');
                if id.is_empty() {
                    continue;
                }
                let at = node(&mut diagram, &mut index_of, id);
                if let Some(label) = &label {
                    diagram.nodes[at].label = label.clone();
                }
            }
        }
    }
    diagram
}

fn dot_attr(attrs: &str, key: &str) -> Option<String> {
    for part in attrs.split([',', ' ']) {
        let part = part.trim();
        if let Some((k, v)) = part.split_once('=')
            && k.trim().eq_ignore_ascii_case(key)
        {
            return Some(v.trim().trim_matches('"').to_owned());
        }
    }
    // label="two words" — the split above breaks it; retry on
    // the raw attribute text.
    let lower = attrs.to_ascii_lowercase();
    let at = lower.find(&format!("{key}="))?;
    let rest = attrs[at + key.len() + 1..].trim_start();
    if let Some(quoted) = rest.strip_prefix('"') {
        let end = quoted.find('"').unwrap_or(quoted.len());
        return Some(quoted[..end].to_owned());
    }
    None
}

/// Diagram for a block, when its language renders as one
/// (mind map / Graphviz; Mermaid keeps its own richer parser).
pub fn diagram_for(lang: &Language, code: &str) -> Option<Diagram> {
    match lang.id {
        "mindmap" => Some(parse_mindmap(code)),
        "graphviz" | "d2" => Some(parse_graphviz(code)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_is_large_and_unique() {
        assert!(LANGUAGES.len() >= 150, "only {} languages", LANGUAGES.len());
        let mut ids: Vec<&str> = LANGUAGES.iter().map(|l| l.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), LANGUAGES.len(), "duplicate language ids");
        for lang in LANGUAGES {
            assert!(!lang.name.is_empty(), "{} has no name", lang.id);
        }
        // The required families are all present.
        for id in ["sql", "mindmap", "mermaid", "graphviz", "rust", "python"] {
            assert_eq!(language(id).id, id);
        }
        assert_eq!(language("rs").id, "rust");
        assert_eq!(language("C++").id, "cpp");
        assert_eq!(language("dot").id, "graphviz");
        assert_eq!(language("no-such-lang").id, "text");
        assert_eq!(language("").id, "text");
    }

    #[test]
    fn fuzzy_search_finds_languages() {
        assert_eq!(search_languages("").len(), LANGUAGES.len());
        assert_eq!(search_languages("rust")[0].id, "rust");
        assert_eq!(search_languages("pyth")[0].id, "python");
        assert!(search_languages("思维").iter().any(|l| l.id == "mindmap"));
        assert!(search_languages("流程").iter().any(|l| l.id == "mermaid"));
        assert!(search_languages("zzzzqq").is_empty());
        // Subsequence fuzzy: "jvscr" still finds JavaScript.
        assert!(
            search_languages("jvscr")
                .iter()
                .any(|l| l.id == "javascript")
        );
    }

    #[test]
    fn fence_parse_and_rewrite() {
        let block = "```rust\nfn main() {}\n```";
        let parsed = parse_fence(block).unwrap();
        assert_eq!(parsed.info, "rust");
        assert_eq!(parsed.body, "fn main() {}");
        assert!(parsed.closed);
        assert_eq!(
            set_fence_language(block, "python").unwrap(),
            "```python\nfn main() {}\n```"
        );
        let tilde = "~~~sql\nSELECT 1;\n~~~";
        assert_eq!(parse_fence(tilde).unwrap().info, "sql");
        assert_eq!(
            set_fence_language(tilde, "mysql").unwrap(),
            "~~~mysql\nSELECT 1;\n~~~"
        );
        assert!(!parse_fence("```rust\nlet x = 1;").unwrap().closed);
        assert!(parse_fence("普通段落").is_none());
        assert!(parse_fence("``不是围栏``").is_none());
    }

    #[test]
    fn fence_at_finds_cursor_block() {
        let text = "前言\n\n```python\nprint(1)\n```\n\n后记\n";
        let cursor = text.find("print").unwrap();
        let (info, body, _) = fence_at(text, cursor).unwrap();
        assert_eq!(info, "python");
        assert_eq!(body, "print(1)");
        assert!(fence_at(text, 0).is_none());
    }

    #[test]
    fn tokenizer_round_trips_and_classifies() {
        let code =
            "fn main() { // 入口\n    let s = \"hi {x}\";\n    println!(\"{}\", 42 + 0xFF);\n}";
        let tokens = tokenize(language("rust"), code);
        let joined: String = tokens.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(joined, code);
        let kinds: Vec<(TokenKind, &str)> =
            tokens.iter().map(|t| (t.kind, t.text.as_str())).collect();
        assert!(kinds.contains(&(TokenKind::Keyword, "fn")));
        assert!(kinds.contains(&(TokenKind::Function, "main")));
        assert!(kinds.contains(&(TokenKind::Comment, "// 入口")));
        assert!(kinds.contains(&(TokenKind::String, "\"hi {x}\"")));
        assert!(kinds.contains(&(TokenKind::Number, "42")));
        assert!(kinds.contains(&(TokenKind::Number, "0xFF")));
        // SQL keywords are case-insensitive.
        let sql = tokenize(language("sql"), "select * from t where id = 1 -- 注");
        assert!(
            sql.iter()
                .any(|t| t.kind == TokenKind::Keyword && t.text == "select")
        );
        assert!(sql.iter().any(|t| t.kind == TokenKind::Comment));
        // Python triple-quoted string is one token.
        let py = tokenize(language("python"), "s = \"\"\"a\nb\"\"\"\nprint(s)");
        assert!(
            py.iter()
                .any(|t| t.kind == TokenKind::String && t.text.contains('\n'))
        );
    }

    #[test]
    fn diagnostics_catch_structure() {
        let rust = language("rust");
        assert!(diagnostics(rust, "fn main() { let x = (1 + 2); }").is_empty());
        // Brackets inside strings/comments do not count.
        assert!(diagnostics(rust, "let s = \"{\"; // }").is_empty());
        let unclosed = diagnostics(rust, "fn main() {\n    let x = 1;\n");
        assert_eq!(unclosed.len(), 1);
        assert_eq!(unclosed[0].problem, CodeProblem::UnclosedBracket('{'));
        assert_eq!(unclosed[0].line, 1);
        let unmatched = diagnostics(rust, "let x = 1);");
        assert_eq!(unmatched[0].problem, CodeProblem::UnmatchedBracket(')'));
        let mismatched = diagnostics(rust, "let x = (1];");
        assert!(matches!(
            mismatched[0].problem,
            CodeProblem::MismatchedBracket { .. }
        ));
        let quote = diagnostics(language("python"), "s = \"abc\nprint(s)");
        assert!(
            quote
                .iter()
                .any(|d| d.problem == CodeProblem::UnclosedString)
        );
        let comment = diagnostics(rust, "/* 没写完\nlet x = 1;");
        assert!(
            comment
                .iter()
                .any(|d| d.problem == CodeProblem::UnclosedComment)
        );
        // Graphviz without a header.
        let dot = diagnostics(language("graphviz"), "a -> b");
        assert!(dot.iter().any(|d| d.problem == CodeProblem::GraphvizShape));
        assert!(diagnostics(language("graphviz"), "digraph { a -> b }").is_empty());
        // Mind-map indent jump.
        let mm = diagnostics(language("mindmap"), "根\n      太深了");
        assert!(mm.iter().any(|d| d.problem == CodeProblem::MindmapIndent));
    }

    #[test]
    fn completions_rank_and_apply() {
        let rust = language("rust");
        // Defined earlier in the block, reused later: the
        // variable completes with its category and source line.
        let code = "fn main() { let counter = 0; coun";
        let (_start, prefix) = completion_prefix(code, code.len());
        assert_eq!(prefix, "coun");
        let items = completions(rust, code, &prefix, code.len(), 8);
        let counter = items.iter().find(|c| c.label == "counter").unwrap();
        assert_eq!(counter.kind, CompletionKind::Variable);
        assert_eq!(counter.source, CompletionSource::DefinedInBlock { line: 1 });
        // Keyword by first letters, in the selected language.
        let items = completions(rust, "", "pri", 3, 8);
        let snippet = items.iter().find(|c| c.label == "println!").unwrap();
        assert_eq!(snippet.kind, CompletionKind::Snippet);
        assert_eq!(snippet.source, CompletionSource::Snippet);
        let (next, caret) = apply_completion("pri", 0, 3, &snippet.insert);
        assert_eq!(next, "println!(\"\");");
        assert_eq!(&next[caret..caret + 1], "\"");
        let items = completions(language("sql"), "", "sel", 3, 8);
        let select = items.iter().find(|c| c.label == "SELECT").unwrap();
        assert_eq!(select.kind, CompletionKind::Keyword);
        assert_eq!(select.source, CompletionSource::LanguageKeyword);
        // Python keywords do not leak into Rust and vice versa.
        let items = completions(rust, "", "def", 3, 8);
        assert!(!items.iter().any(|c| c.label == "def"));
    }

    #[test]
    fn first_definition_gets_no_completion() {
        let rust = language("rust");
        // Typing the name in `let cou…` / `const COU…` /
        // `fn cou…`: inventing a name, no candidates.
        for code in [
            "let cou",
            "let mut cou",
            "const COU",
            "fn cou",
            "pub fn cou",
        ] {
            let (_, prefix) = completion_prefix(code, code.len());
            assert!(
                completions(rust, code, &prefix, code.len(), 8).is_empty(),
                "{code} should have no completion"
            );
        }
        let py = language("python");
        for code in ["def cou", "class Cou"] {
            let (_, prefix) = completion_prefix(code, code.len());
            assert!(completions(py, code, &prefix, code.len(), 8).is_empty());
        }
        // But the right-hand side completes from definitions.
        let code = "let counter = 0;\nlet total = coun";
        let (_, prefix) = completion_prefix(code, code.len());
        let items = completions(rust, code, &prefix, code.len(), 8);
        assert!(items.iter().any(|c| c.label == "counter"));
    }

    #[test]
    fn defined_symbols_are_classified() {
        let code = "const MAX_SIZE: usize = 10;\nstruct Counter {\n    value: i32,\n}\nimpl Counter {\n    fn increment(&mut self, step: i32) {\n        let total = self.value + step;\n        tot\n    }\n}\nfn helper() {}\n";
        let symbols = defined_symbols(language("rust"), code);
        let by_name = |name: &str| symbols.iter().find(|s| s.name == name);
        assert_eq!(by_name("MAX_SIZE").unwrap().kind, CompletionKind::Constant);
        assert_eq!(by_name("Counter").unwrap().kind, CompletionKind::Class);
        assert_eq!(by_name("value").unwrap().kind, CompletionKind::Field);
        assert_eq!(by_name("helper").unwrap().kind, CompletionKind::Function);
        assert_eq!(by_name("total").unwrap().kind, CompletionKind::Variable);
        assert_eq!(by_name("step").unwrap().kind, CompletionKind::Parameter);
        // Reuse after definition completes; a variable defined
        // below the caret does not.
        let cursor = code.find("tot\n").unwrap() + 3;
        let items = completions(language("rust"), code, "tot", cursor, 8);
        assert!(items.iter().any(|c| c.label == "total"));
        let early = "cou\nlet counter = 0;";
        let items = completions(language("rust"), early, "cou", 3, 8);
        assert!(!items.iter().any(|c| c.label == "counter"));
        // Functions are visible block-wide (forward reference).
        let fwd = "hel\nfn helper() {}";
        let items = completions(language("rust"), fwd, "hel", 3, 8);
        let helper = items.iter().find(|c| c.label == "helper").unwrap();
        assert_eq!(helper.kind, CompletionKind::Function);
        assert_eq!(helper.insert, "helper($0)");
        // Python: assignment, def, class, method, parameter.
        let py = "count = 0\nMAX_RETRY = 3\nclass Widget:\n    def render(self, width):\n        total = width\n        return tot\n";
        let symbols = defined_symbols(language("python"), py);
        let by_name = |name: &str| symbols.iter().find(|s| s.name == name);
        assert_eq!(by_name("count").unwrap().kind, CompletionKind::Variable);
        assert_eq!(by_name("MAX_RETRY").unwrap().kind, CompletionKind::Constant);
        assert_eq!(by_name("Widget").unwrap().kind, CompletionKind::Class);
        assert_eq!(by_name("width").unwrap().kind, CompletionKind::Parameter);
        assert_eq!(by_name("total").unwrap().kind, CompletionKind::Variable);
    }

    #[test]
    fn mindmap_and_graphviz_parse() {
        let mm = parse_mindmap("中心\n  分支一\n    子项\n  分支二");
        assert_eq!(mm.nodes.len(), 4);
        assert_eq!(mm.nodes[0].label, "中心");
        assert_eq!(mm.edges.len(), 3);
        assert!(mm.horizontal);
        let mermaid_mm = parse_mindmap("mindmap\n  root((主题))\n    分支");
        assert_eq!(mermaid_mm.nodes[0].label, "主题");
        let dot = parse_graphviz(
            "digraph G {\n rankdir=LR;\n a [label=\"开始\"];\n a -> b [label=\"下一步\"];\n b -> c;\n}",
        );
        assert!(dot.horizontal);
        assert_eq!(dot.nodes.len(), 3);
        assert_eq!(dot.nodes[0].label, "开始");
        assert_eq!(dot.edges.len(), 2);
        assert_eq!(dot.edges[0].label.as_deref(), Some("下一步"));
    }
}
