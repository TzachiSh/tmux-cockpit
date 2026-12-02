//! A reading call's stdout, claude's stream-json events (#1881), read by `Events`:
//! pure functions only. A line is read once it is whole, the answer comes from the
//! result event alone, and the reads leave out a refused call.
use cockpit_tui::panel::request::Fail;
use cockpit_tui::panel::stream::{Events, Spent, spent};

/// `lines` as claude prints them, each ended by a newline, then stdout's end.
fn read(lines: &[&str]) -> Events {
    let mut e = Events::default();
    for l in lines {
        e.feed(format!("{l}\n").as_bytes());
    }
    e.end();
    e
}

/// One assistant turn with these tool calls, `(id, name, path)`.
fn uses(calls: &[(&str, &str, &str)]) -> String {
    let c: Vec<String> = calls
        .iter()
        .map(|(id, name, p)| format!(r#"{{"type":"tool_use","id":"{id}","name":"{name}","input":{{"file_path":"{p}","pattern":"x"}}}}"#))
        .collect();
    format!(r#"{{"type":"assistant","message":{{"content":[{}]}}}}"#, c.join(","))
}

/// The tool results for these ids, `(id, is_error)`.
fn results(rs: &[(&str, bool)]) -> String {
    let c: Vec<String> = rs
        .iter()
        .map(|(id, e)| format!(r#"{{"type":"tool_result","tool_use_id":"{id}","is_error":{e},"content":"…"}}"#))
        .collect();
    format!(r#"{{"type":"user","message":{{"content":[{}]}}}}"#, c.join(","))
}

/// One assistant turn with one tool call of this name and json input.
fn call(id: &str, name: &str, input: &str) -> String {
    let u = format!(r#"{{"type":"tool_use","id":"{id}","name":"{name}","input":{input}}}"#);
    format!(r#"{{"type":"assistant","message":{{"content":[{u}]}}}}"#)
}

const RESULT: &str = r#"{"type":"result","subtype":"success","result":"<prompt>p</prompt>"}"#;

// ---------------------------------------------------------------- files read (#416)

#[test]
fn files_read_lists_each_read_once_in_order() {
    let e = read(&[
        &uses(&[("a", "Read", "/r/b.rs"), ("b", "Grep", "/r")]),
        &results(&[("a", false), ("b", false)]),
        &uses(&[("c", "Read", "/r/a.rs"), ("d", "Read", "/r/b.rs"), ("e", "Glob", "/r")]),
        &results(&[("c", false), ("d", false), ("e", false)]),
        RESULT,
    ]);
    assert_eq!(e.files_read(), ["/r/b.rs", "/r/a.rs"]);
}

#[test]
fn files_read_leaves_out_a_refused_read() {
    let e = read(&[
        &uses(&[("a", "Read", "/r/.env"), ("b", "Read", "/r/main.rs")]),
        &results(&[("a", true), ("b", false)]),
        RESULT,
    ]);
    assert_eq!(e.files_read(), ["/r/main.rs"]);
}

#[test]
fn files_read_of_a_call_that_read_nothing_is_empty() {
    assert!(read(&[RESULT]).files_read().is_empty());
    assert!(read(&[]).files_read().is_empty());
}

#[test]
fn files_read_skips_malformed_entries() {
    let e = read(&[
        r#"{"type":"assistant","message":{"content":"text"}}"#,
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":"Read","input":{"file_path":7}}]}}"#,
        r#"{"type":"assistant"}"#,
        "3",
    ]);
    assert!(e.files_read().is_empty());
}

/// One reader, the stream form's: claude's json array (`--output-format json
/// --verbose`), plain text and broken lines read nothing and answer nothing.
#[test]
fn output_that_is_not_stream_events_reads_nothing_and_answers_nothing() {
    let array = format!("[{},{RESULT}]", uses(&[("a", "Read", "/r/a.rs")]));
    for out in ["", "<prompt>p</prompt>", "{", "[1, \"x\"", "null", array.as_str()] {
        let e = read(&[out]);
        assert!(e.files_read().is_empty() && e.tool_calls().is_empty(), "{out:?}");
        assert_eq!(e.answer("", None), Err(Fail::Failed("no answer".into())), "{out:?}");
    }
}

// ---------------------------------------------------------------- tool calls (#628)

#[test]
fn tool_calls_name_each_read_and_search_with_its_arguments() {
    let e = read(&[
        &call("a", "Read", r#"{"file_path":"/r/a.rs"}"#),
        &call("b", "Grep", r#"{"pattern":"fn main","path":"/r","output_mode":"content"}"#),
        &call("c", "Glob", r#"{"pattern":"**/*.toml"}"#),
        RESULT,
    ]);
    assert_eq!(e.tool_calls(), ["Read /r/a.rs", "Grep fn main /r", "Glob **/*.toml"]);
}

#[test]
fn tool_calls_leave_out_a_refused_call_and_a_repeat() {
    let e = read(&[
        &uses(&[("a", "Read", "/r/.env"), ("b", "Read", "/r/main.rs")]),
        &results(&[("a", true), ("b", false)]),
        &uses(&[("c", "Read", "/r/main.rs")]),
        RESULT,
    ]);
    assert_eq!(e.tool_calls(), ["Read /r/main.rs x"]);
}

#[test]
fn tool_calls_of_a_call_that_ran_none_is_empty() {
    assert!(read(&[RESULT]).tool_calls().is_empty());
}

#[test]
fn tool_calls_keep_a_call_with_no_string_argument_by_its_name() {
    let e = read(&[&call("a", "Glob", r#"{"pattern":7}"#)]);
    assert_eq!(e.tool_calls(), ["Glob"]);
}

// ---------------------------------------------------------------- lines (#1881)

/// A result event carrying text outside ASCII, its one line with its newline.
const WIDE: &str = "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"é → ✓\"}\n";

/// An event split by a read, a UTF-8 character included, is read once it is whole:
/// cut at every byte, the two halves give the one answer.
#[test]
fn a_line_split_inside_a_utf8_character_is_read_whole() {
    let b = WIDE.as_bytes();
    assert!(!WIDE.is_char_boundary(WIDE.find('é').unwrap() + 1), "a cut inside a character");
    for k in 1..b.len() {
        let mut e = Events::default();
        e.feed(&b[..k]);
        e.feed(&b[k..]);
        assert_eq!(e.answer("", None), Ok("é → ✓".into()), "cut at {k}");
    }
}

/// Two events fed a byte at a time are two events.
#[test]
fn a_line_fed_a_byte_at_a_time_is_one_event() {
    let out = format!("{}\n{WIDE}", call("a", "Read", r#"{"file_path":"/r/a.rs"}"#));
    let mut e = Events::default();
    for b in out.as_bytes() {
        e.feed(std::slice::from_ref(b));
    }
    assert_eq!(
        (e.files_read(), e.answer("", None)),
        (vec!["/r/a.rs".to_string()], Ok("é → ✓".into()))
    );
}

/// claude ends each line with a newline; a last one without is read when stdout closes.
#[test]
fn the_last_line_without_a_newline_is_read_at_the_end() {
    let mut e = Events::default();
    e.feed(WIDE.trim_end().as_bytes());
    assert_eq!(e.answer("", None), Err(Fail::Failed("no answer".into())), "not yet whole");
    e.end();
    assert_eq!(e.answer("", None), Ok("é → ✓".into()));
}

/// Events the panel does not use are skipped wherever they come, after the result too
/// (measured with Claude Code 2.1.333: `system/ui_invalidate` first, `rate_limit_event`,
/// `system/thinking_tokens`), and so are a blank line, a line that is not json and an
/// assistant turn's text.
#[test]
fn an_event_the_panel_does_not_use_is_skipped() {
    let e = read(&[
        r#"{"type":"system","subtype":"ui_invalidate"}"#,
        r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed"}}"#,
        "",
        "not json",
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"<prompt>no</prompt>"}]}}"#,
        RESULT,
        r#"{"type":"system","subtype":"thinking_tokens","tokens":12}"#,
    ]);
    assert_eq!(e.answer("", None), Ok("<prompt>p</prompt>".into()));
    assert!(e.tool_calls().is_empty());
}

// ---------------------------------------------------------------- the answer

/// With no result event the call failed, whatever it printed: stderr's first line says
/// why, else "no answer". Stdout is never the answer.
#[test]
fn a_stream_with_no_result_event_has_no_answer() {
    let e = read(&[&call("a", "Read", r#"{"file_path":"/r/a.rs"}"#), "the answer"]);
    assert_eq!(e.answer("", None), Err(Fail::Failed("no answer".into())));
    assert_eq!(e.answer("\nError: boom\nmore\n", None), Err(Fail::Failed("Error: boom".into())));
}

/// The last result event decides.
#[test]
fn the_last_result_event_is_the_answer() {
    let first = r#"{"type":"result","subtype":"success","is_error":false,"result":"first"}"#;
    assert_eq!(read(&[first, RESULT]).answer("", None), Ok("<prompt>p</prompt>".into()));
}

// ---------------------------------------------------------------- what it spent

/// One rule for a result's cost and tokens: input tokens count the cache's writes and
/// reads, and a result without them spent nothing known.
#[test]
fn spent_counts_the_cache_tokens_as_input() {
    let r = r#"{"type":"result","result":"x","total_cost_usd":0.0123,
        "usage":{"input_tokens":2,"cache_creation_input_tokens":100,"cache_read_input_tokens":30,"output_tokens":7}}"#;
    let want = Spent {
        cost_usd: Some(0.0123),
        in_tokens: Some(132),
        out_tokens: Some(7),
    };
    assert_eq!(read(&[&r.replace('\n', "")]).spent(), want);
    assert_eq!(spent(&serde_json::from_str(r).unwrap()), want);
    assert_eq!(read(&[RESULT]).spent(), Spent::default());
    assert_eq!(read(&[]).spent(), Spent::default());
}
