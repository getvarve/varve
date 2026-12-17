use serde::Deserialize;

use super::*;

/// What CodeMirror's lang-sql makes of a corpus, written by
/// `tests/fixtures/sql_syntax.mjs`.
const FIXTURE: &str = include_str!("../../tests/fixtures/sql_syntax.json");

#[derive(Deserialize)]
struct Fixture {
    spans: Vec<Script>,
    complete: Vec<Start>,
}

#[derive(Deserialize)]
struct Script {
    text: String,
    spans: Vec<(u32, u32, String)>,
}

#[derive(Deserialize)]
struct Start {
    text: String,
    pos: usize,
    explicit: bool,
    from: Option<usize>,
}

fn fixture() -> Vec<(Dialect, Fixture)> {
    let mut all: HashMap<String, Fixture> =
        serde_json::from_str(FIXTURE).unwrap_or_else(|e| panic!("fixture parses: {e}"));
    [
        ("postgres", Dialect::Postgres),
        ("mysql", Dialect::Mysql),
        ("mariadb", Dialect::Mariadb),
    ]
    .into_iter()
    .map(|(name, dialect)| {
        (
            dialect,
            all.remove(name)
                .unwrap_or_else(|| panic!("dialect in fixture")),
        )
    })
    .collect()
}

fn style_name(style: Style) -> &'static str {
    match style {
        Style::Keyword => "keyword",
        Style::String => "string",
        Style::Number => "number",
        Style::Comment => "comment",
    }
}

#[test]
fn colours_every_script_as_codemirror_does() {
    for (dialect, fixture) in fixture() {
        assert!(!fixture.spans.is_empty());
        for script in fixture.spans {
            let ours: Vec<(u32, u32, String)> = highlight(&script.text, dialect)
                .into_iter()
                .map(|span| (span.start, span.length, style_name(span.style).to_string()))
                .collect();
            assert_eq!(ours, script.spans, "{dialect:?}: {:?}", script.text);
        }
    }
}

#[test]
fn starts_completion_where_codemirror_does() {
    for (dialect, fixture) in fixture() {
        assert!(!fixture.complete.is_empty());
        for case in fixture.complete {
            let units: Vec<u16> = case.text.encode_utf16().collect();
            let ours = completion_start(&units, dialect, case.pos, case.explicit);
            assert_eq!(
                ours, case.from,
                "{dialect:?}: {:?} at {} (explicit {})",
                case.text, case.pos, case.explicit
            );
        }
    }
}

#[test]
fn lists_the_words_of_lang_sql() {
    // Counts of lang-sql 6.10.0, `true`, `false`, `null` and `unknown` included.
    assert_eq!(words(Dialect::Postgres).len(), 831);
    assert_eq!(words(Dialect::Mysql).len(), 559);
    assert_eq!(words(Dialect::Mariadb).len(), 566);
    assert!(words(Dialect::Postgres).contains(&"JSONB".to_string()));
    assert!(!words(Dialect::Postgres).contains(&"TINYINT".to_string()));
    assert!(words(Dialect::Mariadb).contains(&"PERSISTENT".to_string()));
    assert!(!words(Dialect::Mysql).contains(&"PERSISTENT".to_string()));
}

#[test]
fn offers_prefix_matches_first_in_upper_case() {
    let completion = complete("SELECT * fr", Dialect::Postgres, 11, false)
        .unwrap_or_else(|| panic!("a completion"));
    assert_eq!((completion.from, completion.to), (9, 11));
    let prefixed: Vec<&str> = completion
        .words
        .iter()
        .map(String::as_str)
        .take_while(|word| word.starts_with("FR"))
        .collect();
    assert_eq!(prefixed, ["FRAME_ROW", "FREE", "FREEZE", "FROM"]);
    assert!(
        completion.words[prefixed.len()..]
            .iter()
            .all(|word| !word.starts_with("FR"))
    );
    assert!(
        completion
            .words
            .iter()
            .all(|word| word.chars().all(|c| !c.is_ascii_lowercase()))
    );
}

#[test]
fn ranks_initials_then_inner_stretches_then_scattered_letters() {
    assert_eq!(rank("cur", "current_date"), Some(0));
    assert_eq!(rank("cd", "current_date"), Some(1));
    assert_eq!(rank("rent", "current_date"), Some(2));
    assert_eq!(rank("crdt", "current_date"), Some(3));
    assert_eq!(rank("xyz", "current_date"), None);
    let completion = complete("SELECT cd", Dialect::Postgres, 9, false)
        .unwrap_or_else(|| panic!("a completion"));
    let first_initials = completion
        .words
        .iter()
        .position(|word| word == "CURRENT_DATE");
    let first_inner = completion.words.iter().position(|word| word == "ABSENT");
    assert!(first_initials.is_some());
    // `cd` is not inside ABSENT; scattered matches come last.
    assert!(first_inner.is_none() || first_initials < first_inner);
}

#[test]
fn offers_nothing_when_no_word_matches() {
    assert_eq!(complete("zzzzqqq", Dialect::Postgres, 7, false), None);
}

#[test]
fn offers_every_word_when_asked_with_nothing_typed() {
    let completion =
        complete("SELECT ", Dialect::Mysql, 7, true).unwrap_or_else(|| panic!("a completion"));
    assert_eq!((completion.from, completion.to), (7, 7));
    assert_eq!(completion.words.len(), words(Dialect::Mysql).len());
    assert_eq!(complete("SELECT ", Dialect::Mysql, 7, false), None);
}

#[test]
fn counts_offsets_in_utf16_units() {
    // `é` is one unit, the emoji two: the keyword after them starts at 13.
    let spans = highlight("-- é 😀\nSELECT", Dialect::Postgres);
    assert_eq!(
        spans,
        vec![
            Span {
                start: 0,
                length: 7,
                style: Style::Comment
            },
            Span {
                start: 8,
                length: 6,
                style: Style::Keyword
            },
        ]
    );
    let completion =
        complete("'😀' SEL", Dialect::Postgres, 8, false).unwrap_or_else(|| panic!("a completion"));
    assert_eq!((completion.from, completion.to), (5, 8));
}

#[test]
fn a_cursor_past_the_end_is_the_end() {
    let completion =
        complete("SEL", Dialect::Postgres, 99, false).unwrap_or_else(|| panic!("a completion"));
    assert_eq!((completion.from, completion.to), (0, 3));
}

#[test]
fn redis_has_no_sql_dialect() {
    assert_eq!(Dialect::for_engine(Engine::Redis), None);
    assert_eq!(Dialect::for_engine(Engine::Mariadb), Some(Dialect::Mariadb));
}
