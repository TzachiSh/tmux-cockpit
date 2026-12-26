//! A reading call's stdout (#1881): `claude -p --output-format stream-json --verbose`
//! prints one json event a line, and [`Events`] reads them as the bytes arrive. The
//! answer and its error come from the `result` event alone: output with none is a
//! failed call, never an answer, so a stand-in claude that prints plain text fails.
use super::request::{Fail, first_line, limit_in};
use serde_json::Value;

/// The input keys a tool call is shown by, in this order: `Read /r/a.rs`, `Grep fn main /r`.
const ARGS: [&str; 7] = ["file_path", "pattern", "path", "glob", "query", "url", "skill"];

/// One tool call the model made, from an assistant event's `tool_use`.
#[derive(Debug)]
struct ToolCall {
    /// What its `tool_result` names it by, compared as claude wrote it.
    id: Value,
    name: Value,
    input: Value,
}

impl ToolCall {
    /// The tool's name, `?` when it has none.
    fn name(&self) -> &str {
        self.name.as_str().unwrap_or("?")
    }

    /// The string values of its [`ARGS`], in that order.
    fn args(&self) -> impl Iterator<Item = &str> {
        ARGS.iter().filter_map(|k| self.input[k].as_str())
    }

    /// The name, then each argument.
    fn words(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.name()).chain(self.args())
    }

    /// Its [`ToolCall::words`] as one line: `Read /r/a.rs`, `Grep fn main /r`.
    fn line(&self) -> String {
        self.words().collect::<Vec<_>>().join(" ")
    }
}

/// What a call spent, from its result event: all `None` for an event without them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spent {
    pub cost_usd: Option<f64>,
    /// Input tokens, cache writes and reads included.
    pub in_tokens: Option<u64>,
    pub out_tokens: Option<u64>,
}

/// A result event's cost and tokens: the one rule for them, a stream call's
/// ([`Events::spent`]) and a json call's alike.
pub fn spent(result: &Value) -> Spent {
    let u = &result["usage"];
    let ins = ["input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens"];
    Spent {
        cost_usd: result["total_cost_usd"].as_f64(),
        in_tokens: u["input_tokens"].as_u64().map(|_| ins.iter().filter_map(|k| u[k].as_u64()).sum()),
        out_tokens: u["output_tokens"].as_u64(),
    }
}

/// A stream call's events as read so far: its tool calls, the ones refused, the ones that
/// ended, and its last result event. Every other event is skipped, and so is a line that is not json.
#[derive(Debug, Default)]
pub struct Events {
    /// The bytes after the last newline: a line is decoded only once it is whole, as an
    /// event or a UTF-8 character can be split across reads.
    line: Vec<u8>,
    calls: Vec<ToolCall>,
    /// The ids of the calls whose `tool_result` is an error: refused.
    refused: Vec<Value>,
    /// The ids of the calls whose `tool_result` is no error: they ran and ended.
    ended: Vec<Value>,
    result: Option<Value>,
}

impl Events {
    /// The next bytes of stdout: each line they end is decoded and read.
    pub fn feed(&mut self, bytes: &[u8]) {
        let mut from = self.line.len();
        self.line.extend_from_slice(bytes);
        while let Some(k) = self.line[from..].iter().position(|b| *b == b'\n') {
            let rest = self.line.split_off(from + k + 1);
            let whole = std::mem::replace(&mut self.line, rest);
            self.decode(&whole[..from + k]);
            from = 0;
        }
    }

    /// Stdout is closed: a last line with no newline is read too.
    pub fn end(&mut self) {
        let rest = std::mem::take(&mut self.line);
        self.decode(&rest);
    }

    fn decode(&mut self, line: &[u8]) {
        if let Ok(e) = serde_json::from_slice::<Value>(line) {
            self.event(e);
        }
    }

    fn event(&mut self, e: Value) {
        if e["type"] == "result" {
            self.result = Some(e);
            return;
        }
        let content = e["message"]["content"].as_array().into_iter().flatten();
        if e["type"] == "assistant" {
            let uses = content.filter(|u| u["type"] == "tool_use");
            self.calls.extend(uses.map(|u| ToolCall {
                id: u["id"].clone(),
                name: u["name"].clone(),
                input: u["input"].clone(),
            }));
        } else if e["type"] == "user" {
            for r in content.filter(|r| r["type"] == "tool_result") {
                let ids = if r["is_error"] == true {
                    &mut self.refused
                } else {
                    &mut self.ended
                };
                ids.push(r["tool_use_id"].clone());
            }
        }
    }

    /// The answer: the result's text, or its error in claude's words. A budget stop,
    /// `"Reached maximum budget ($0.5)"` (probed), is [`Fail::Budget`], its cap read from
    /// claude's words or else `budget_usd`. With no result event the call failed: `err`'s
    /// first line says why, else "no answer". The exit status is not read: the result
    /// decides, as claude's API error exits 0 or 1 with `is_error` set either way.
    pub fn answer(&self, err: &str, budget_usd: Option<f64>) -> Result<String, Fail> {
        let no_answer = || "no answer".to_string();
        let Some(r) = &self.result else {
            return Err(Fail::Failed(first_line(err).unwrap_or_else(no_answer)));
        };
        if r["subtype"] == "error_max_budget_usd" {
            let said = r["errors"][0].as_str().and_then(limit_in);
            if let Some(limit_usd) = said.or(budget_usd) {
                return Err(Fail::Budget { limit_usd });
            }
        }
        let text = r["result"].as_str().filter(|t| !t.trim().is_empty());
        match text {
            Some(t) if r["is_error"] != true => Ok(t.to_string()),
            _ if r["is_error"] != true => Err(Fail::Failed(no_answer())),
            _ => {
                let first = r["errors"][0].as_str().or(text).or(r["subtype"].as_str());
                Err(Fail::Failed(first.and_then(first_line).unwrap_or_else(no_answer)))
            }
        }
    }

    /// The newest tool call with no result yet, its name and then each argument, the words
    /// [`Events::tool_calls`] joins: the call that runs now. `None` before the first call and
    /// once each call has its result, when the model thinks or writes the answer. A refused
    /// call has its result, so it is not shown.
    pub fn running(&self) -> Option<Vec<String>> {
        let waits = |c: &&ToolCall| !self.refused.contains(&c.id) && !self.ended.contains(&c.id);
        let call = self.calls.iter().rev().find(waits)?;
        Some(call.words().map(str::to_string).collect())
    }

    /// The calls not refused, in order.
    fn used(&self) -> impl Iterator<Item = &ToolCall> {
        self.calls.iter().filter(|c| !self.refused.contains(&c.id))
    }

    /// Each tool call not refused as one line, its name then its arguments
    /// (`Read /r/a.rs`, `Grep fn main /r`), in order and each once.
    // Called by the panel eval example (docs/contributing/panel-evals.md), which CI compiles.
    pub fn tool_calls(&self) -> Vec<String> {
        let mut lines: Vec<String> = vec![];
        for line in self.used().map(ToolCall::line) {
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
        lines
    }

    /// The files the call read, in order and each once; a Read refused is not one.
    pub fn files_read(&self) -> Vec<String> {
        let mut paths: Vec<String> = vec![];
        for c in self.used().filter(|c| c.name == "Read") {
            if let Some(p) = c.input["file_path"].as_str()
                && !paths.iter().any(|x| x == p)
            {
                paths.push(p.to_string());
            }
        }
        paths
    }

    /// What the call spent, from its result event ([`spent`]); all `None` with none.
    pub fn spent(&self) -> Spent {
        self.result.as_ref().map(spent).unwrap_or_default()
    }
}
