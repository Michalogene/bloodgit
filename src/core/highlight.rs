//! Line-at-a-time syntax colouring. Deliberately approximate: no grammar files, no state
//! between lines, and cheap enough to run while painting.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Token {
    Keyword,
    String,
    Number,
    Comment,
    Type,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lang {
    line_comment: &'static [&'static str],
    keywords: &'static str,
    single_quotes: bool,
    types: bool,
}

const C_LIKE: &str = " abstract as async await auto bool boolean break case catch char class const constexpr constructor continue debugger default delete do double else enum explicit export extends extern false final finally float for foreach from function goto if implements import in inline instanceof int interface internal is let long namespace new noexcept null nullptr of operator out override package private protected public readonly record ref register return sealed short signed sizeof static struct super switch template this throw throws true try type typedef typename typeof undefined union unsigned using var virtual void volatile when where while with yield ";
const RUST: &str = " as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self static struct super trait true type unsafe use where while bool char f32 f64 i8 i16 i32 i64 isize str u8 u16 u32 u64 usize ";
const GO: &str = " break case chan const continue default defer else fallthrough for func go goto if import interface map package range return select struct switch type var nil true false bool byte error int int64 string uint rune float64 any ";
const PY: &str = " and as assert async await break class continue def del elif else except False finally for from global if import in is lambda match None nonlocal not or pass raise return self True try while with yield ";
const RUBY: &str = " alias and begin break case class def do else elsif end ensure false for if in module next nil not or raise redo rescue retry return self super then true undef unless until when while yield require ";
const SHELL: &str = " case do done elif else esac export fi for function if in local return set shift then until while echo exit param begin process end foreach switch try catch finally throw ";
const SQL: &str = " select from where insert into values update set delete create table index drop alter add primary key foreign references not null default and or in as on join left right inner outer group by order having limit offset union all distinct case when then else end begin commit rollback SELECT FROM WHERE INSERT INTO VALUES UPDATE SET DELETE CREATE TABLE INDEX DROP ALTER ADD PRIMARY KEY FOREIGN REFERENCES NOT NULL DEFAULT AND OR IN AS ON JOIN LEFT RIGHT INNER OUTER GROUP BY ORDER HAVING LIMIT OFFSET UNION ALL DISTINCT CASE WHEN THEN ELSE END BEGIN COMMIT ROLLBACK ";
const DATA: &str = " true false null yes no on off ";
const KOTLIN_SWIFT: &str = " as actor associatedtype break by case catch class companion continue data default defer deinit do else enum extension false final finally for fun func guard if import in init inout interface internal is lateinit let nil null object open operator override package private protocol public return sealed self some static struct super suspend switch this throw throws true try typealias val var when where while ";

/// Chooses rules from the file name. None means plain text.
pub fn lang_for(path: &str) -> Option<Lang> {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let ext = name.rsplit_once('.').map_or(name.as_str(), |(_, e)| e);
    let l = |line_comment, keywords, single_quotes, types| Some(Lang { line_comment, keywords, single_quotes, types });
    match ext {
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "cs" | "java" | "js" | "jsx" | "mjs" | "cjs" | "ts"
        | "tsx" | "mts" | "dart" | "php" | "scala" | "zig" | "blood" | "glsl" | "hlsl" | "proto" => {
            l(&["//"], C_LIKE, true, true)
        }
        "css" | "scss" | "less" => l(&["//"], "", true, false),
        // A lone ' is usually a lifetime in Rust, so it does not open a string.
        "rs" => l(&["//"], RUST, false, true),
        "go" => l(&["//"], GO, true, true),
        "kt" | "kts" | "swift" => l(&["//"], KOTLIN_SWIFT, false, true),
        "py" | "pyi" => l(&["#"], PY, true, true),
        "rb" | "gemfile" | "rakefile" => l(&["#"], RUBY, true, true),
        "sh" | "bash" | "zsh" | "ps1" | "psm1" | "dockerfile" | "makefile" | "mk" | "cmake" => {
            l(&["#"], SHELL, true, false)
        }
        "sql" => l(&["--"], SQL, true, false),
        "lua" => l(&["--"], " and break do else elseif end false for function if in local nil not or repeat return then true until while ", true, false),
        "json" | "jsonc" | "json5" => l(&["//"], DATA, false, false),
        "yml" | "yaml" | "toml" | "ini" | "cfg" | "conf" | "properties" | "gitignore" | "gitattributes" | "editorconfig"
        | "gitconfig" | "gitmodules" => l(&["#", ";"], DATA, true, false),
        _ => None,
    }
}

/// Calls `emit(start, end, token)` for each coloured byte range of `line`.
pub fn tokens(lang: &Lang, line: &str, mut emit: impl FnMut(usize, usize, Token)) {
    let b = line.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let boundary = i == 0 || !word(b[i - 1]);
        let comment = lang.line_comment.iter().any(|m| {
            b[i..].starts_with(m.as_bytes())
                // "#fff", "a;b" and "http://" are not comments.
                && (i == 0 || b[i - 1].is_ascii_whitespace() || (m.len() == 2 && b[i - 1] != b':'))
        });
        if comment || (i == 0 && line.trim_start().starts_with("* ")) || b[i..].starts_with(b"/*") {
            let end =
                if b[i..].starts_with(b"/*") { line[i..].find("*/").map_or(b.len(), |n| i + n + 2) } else { b.len() };
            emit(i, end, Token::Comment);
            i = end;
        } else if c == b'"' || c == b'`' || (c == b'\'' && lang.single_quotes && boundary) {
            let mut j = i + 1;
            while j < b.len() && b[j] != c {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            let mut end = (j + 1).min(b.len());
            while !line.is_char_boundary(end) {
                end += 1;
            }
            emit(i, end, Token::String);
            i = end;
        } else if c.is_ascii_digit() && boundary {
            let mut j = i;
            while j < b.len() && (word(b[j]) || (b[j] == b'.' && b.get(j + 1).is_some_and(u8::is_ascii_digit))) {
                j += 1;
            }
            emit(i, j, Token::Number);
            i = j;
        } else if word(c) {
            let mut j = i;
            while j < b.len() && word(b[j]) {
                j += 1;
            }
            let w = &line[i..j];
            if is_keyword(lang.keywords, w) {
                emit(i, j, Token::Keyword);
            } else if lang.types && c.is_ascii_uppercase() && w.bytes().any(|c| c.is_ascii_lowercase()) {
                emit(i, j, Token::Type);
            }
            i = j;
        } else {
            i += 1;
        }
    }
}

fn is_keyword(list: &str, w: &str) -> bool {
    w.len() < 16
        && list.match_indices(w).any(|(i, _)| list.as_bytes()[i - 1] == b' ' && list.as_bytes()[i + w.len()] == b' ')
}

#[cfg(test)]
mod tests {
    use super::*;
    fn toks(path: &str, line: &str) -> Vec<(String, Token)> {
        let mut v = Vec::new();
        tokens(&lang_for(path).unwrap(), line, |a, b, t| v.push((line[a..b].to_string(), t)));
        v
    }
    #[test]
    fn rust_line() {
        let t = toks("a.rs", "let x: Vec<'a> = \"h\\\"i\"; // é done");
        assert_eq!(t[0], ("let".into(), Token::Keyword));
        assert_eq!(t[1], ("Vec".into(), Token::Type));
        assert_eq!(t[2], ("\"h\\\"i\"".into(), Token::String));
        assert_eq!(t[3], ("// é done".into(), Token::Comment));
    }
    #[test]
    fn awkward_input() {
        assert!(toks("a.js", "see http://x").iter().all(|t| t.1 != Token::Comment));
        for s in ["\"\\", "\"é\\é", "'", "/*", "1.", "é1", "`\\é"] {
            toks("a.js", s);
        }
        assert!(lang_for("notes.txt").is_none());
    }
}
