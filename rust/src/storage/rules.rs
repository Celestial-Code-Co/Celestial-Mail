use chrono::{DateTime, NaiveDate, NaiveTime, TimeZone, Utc};
use rusqlite::Result;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

use super::db::MailDatabase;
use super::models::{AccountRecord, MessageExtendedMeta, MessageRecord, OutboxMessageRecord};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleCondition {
    pub field: String,
    #[serde(default = "default_operator")]
    pub operator: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub negate: bool,
}

fn default_operator() -> String {
    "contains".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleConditionGroup {
    #[serde(default = "default_match_mode")]
    pub match_mode: String, // "all" (AND) | "any" (OR) | "none" (NOT)
    #[serde(default)]
    pub conditions: Vec<RuleCondition>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleAction {
    #[serde(rename = "type")]
    pub action_type: String,
    #[serde(default)]
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MailRuleRecord {
    pub id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub priority: i32,
    #[serde(default = "default_match_mode")]
    pub match_mode: String, // "all" (AND) | "any" (OR) | "none" (NOT)
    #[serde(default)]
    pub conditions: Vec<RuleCondition>,
    #[serde(default)]
    pub condition_groups: Vec<RuleConditionGroup>,
    #[serde(default)]
    pub actions: Vec<RuleAction>,
    #[serde(default)]
    pub stop_processing: bool,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

fn default_true() -> bool {
    true
}

fn default_match_mode() -> String {
    "all".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleApplyResult {
    pub evaluated: usize,
    pub matched: usize,
    pub actions_applied: usize,
    pub errors: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConditionTrace {
    pub field: String,
    pub operator: String,
    pub value: String,
    pub matched: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RulePreviewMatch {
    pub message_id: String,
    pub subject: String,
    pub sender: String,
    pub timestamp: i64,
    pub matched: bool,
    pub traces: Vec<ConditionTrace>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleTestPreview {
    pub evaluated: usize,
    pub matched_count: usize,
    pub matches: Vec<RulePreviewMatch>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleConflict {
    pub rule_a_id: String,
    pub rule_a_name: String,
    pub rule_b_id: String,
    pub rule_b_name: String,
    pub conflict_type: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleExecutionLogRecord {
    pub id: i64,
    pub rule_id: String,
    pub rule_name: String,
    pub message_id: String,
    pub matched: bool,
    pub actions_taken: Vec<String>,
    pub explanation: String,
    pub executed_at: i64,
}

// Lightweight deterministic regex matcher supporting ^, $, ., *, +, ?, |, [...], \d, \w, \s
pub fn simple_regex_match(pattern: &str, text: &str, case_sensitive: bool) -> bool {
    let pat = if case_sensitive {
        pattern.to_string()
    } else {
        pattern.to_lowercase()
    };
    let hay = if case_sensitive {
        text.to_string()
    } else {
        text.to_lowercase()
    };
    for branch in split_top_level_alternation(&pat) {
        if match_branch(&branch, &hay) {
            return true;
        }
    }
    false
}

fn split_top_level_alternation(pat: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_class = false;
    let mut escaped = false;
    for ch in pat.chars() {
        if escaped {
            cur.push('\\');
            cur.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '[' && !in_class {
            in_class = true;
            cur.push(ch);
        } else if ch == ']' && in_class {
            in_class = false;
            cur.push(ch);
        } else if ch == '|' && !in_class {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(ch);
        }
    }
    out.push(cur);
    out
}

#[derive(Clone)]
enum Atom {
    Any,
    Literal(char),
    Digit,
    Word,
    Space,
    Class {
        negated: bool,
        chars: Vec<char>,
        ranges: Vec<(char, char)>,
    },
}

#[derive(Clone)]
enum Quantifier {
    One,
    ZeroOrOne,
    ZeroOrMore,
    OneOrMore,
}

fn parse_regex_atoms(pat: &str) -> (bool, bool, Vec<(Atom, Quantifier)>) {
    let mut chars: Vec<char> = pat.chars().collect();
    let anchored_start = chars.first() == Some(&'^');
    if anchored_start {
        chars.remove(0);
    }
    let anchored_end =
        chars.last() == Some(&'$') && !(chars.len() >= 2 && chars[chars.len() - 2] == '\\');
    if anchored_end {
        chars.pop();
    }

    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let atom = match chars[i] {
            '.' => {
                i += 1;
                Atom::Any
            }
            '\\' if i + 1 < chars.len() => {
                let next = chars[i + 1];
                i += 2;
                match next {
                    'd' => Atom::Digit,
                    'w' => Atom::Word,
                    's' => Atom::Space,
                    other => Atom::Literal(other),
                }
            }
            '[' => {
                i += 1;
                let negated = i < chars.len() && chars[i] == '^';
                if negated {
                    i += 1;
                }
                let mut cls_chars = Vec::new();
                let mut ranges = Vec::new();
                while i < chars.len() && chars[i] != ']' {
                    if i + 2 < chars.len() && chars[i + 1] == '-' && chars[i + 2] != ']' {
                        ranges.push((chars[i], chars[i + 2]));
                        i += 3;
                    } else {
                        cls_chars.push(chars[i]);
                        i += 1;
                    }
                }
                if i < chars.len() && chars[i] == ']' {
                    i += 1;
                }
                Atom::Class {
                    negated,
                    chars: cls_chars,
                    ranges,
                }
            }
            c => {
                i += 1;
                Atom::Literal(c)
            }
        };
        let quant = if i < chars.len() {
            match chars[i] {
                '*' => {
                    i += 1;
                    Quantifier::ZeroOrMore
                }
                '+' => {
                    i += 1;
                    Quantifier::OneOrMore
                }
                '?' => {
                    i += 1;
                    Quantifier::ZeroOrOne
                }
                _ => Quantifier::One,
            }
        } else {
            Quantifier::One
        };
        tokens.push((atom, quant));
    }
    (anchored_start, anchored_end, tokens)
}

fn atom_matches(atom: &Atom, c: char) -> bool {
    match atom {
        Atom::Any => c != '\n',
        Atom::Literal(expected) => c == *expected,
        Atom::Digit => c.is_ascii_digit(),
        Atom::Word => c.is_ascii_alphanumeric() || c == '_',
        Atom::Space => c.is_whitespace(),
        Atom::Class {
            negated,
            chars,
            ranges,
        } => {
            let hit = chars.contains(&c) || ranges.iter().any(|(a, b)| c >= *a && c <= *b);
            if *negated {
                !hit
            } else {
                hit
            }
        }
    }
}

fn match_branch(pat: &str, hay: &str) -> bool {
    let (anchored_start, anchored_end, tokens) = parse_regex_atoms(pat);
    let hay_chars: Vec<char> = hay.chars().collect();
    if anchored_start {
        return match_here(&tokens, &hay_chars, anchored_end);
    }
    for start in 0..=hay_chars.len() {
        if match_here(&tokens, &hay_chars[start..], anchored_end) {
            return true;
        }
    }
    false
}

fn match_here(tokens: &[(Atom, Quantifier)], text: &[char], anchored_end: bool) -> bool {
    if tokens.is_empty() {
        return !anchored_end || text.is_empty();
    }
    let (atom, quant) = &tokens[0];
    let rest = &tokens[1..];
    match quant {
        Quantifier::One => {
            !text.is_empty()
                && atom_matches(atom, text[0])
                && match_here(rest, &text[1..], anchored_end)
        }
        Quantifier::ZeroOrOne => {
            (!text.is_empty()
                && atom_matches(atom, text[0])
                && match_here(rest, &text[1..], anchored_end))
                || match_here(rest, text, anchored_end)
        }
        Quantifier::ZeroOrMore => {
            let mut max = 0;
            while max < text.len() && atom_matches(atom, text[max]) {
                max += 1;
            }
            for k in (0..=max).rev() {
                if match_here(rest, &text[k..], anchored_end) {
                    return true;
                }
            }
            false
        }
        Quantifier::OneOrMore => {
            let mut max = 0;
            while max < text.len() && atom_matches(atom, text[max]) {
                max += 1;
            }
            for k in (1..=max).rev() {
                if match_here(rest, &text[k..], anchored_end) {
                    return true;
                }
            }
            false
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RuleEvalContext {
    pub folder_name: Option<String>,
    pub folder_type: Option<String>,
    pub account_email: Option<String>,
    pub account_display_name: Option<String>,
}

pub fn validate_rule(rule: &MailRuleRecord) -> std::result::Result<(), String> {
    if rule.name.trim().is_empty() {
        return Err("Rule name cannot be empty.".to_string());
    }
    let total_conds = rule.conditions.len()
        + rule
            .condition_groups
            .iter()
            .map(|g| g.conditions.len())
            .sum::<usize>();
    if total_conds == 0 {
        return Err(format!(
            "Rule '{}' must have at least one condition.",
            rule.name.trim()
        ));
    }
    for cond in rule.conditions.iter().chain(
        rule.condition_groups
            .iter()
            .flat_map(|g| g.conditions.iter()),
    ) {
        let f = cond.field.as_str();
        let val = cond.value.trim();
        if f != "has_attachment" && f != "mailing_list" && val.is_empty() {
            return Err(format!(
                "Condition '{}' in rule '{}' requires a non-empty value.",
                cond.field,
                rule.name.trim()
            ));
        }
        if cond.operator == "regex" {
            let opens = val.chars().filter(|&c| c == '[').count();
            let closes = val.chars().filter(|&c| c == ']').count();
            if opens != closes {
                return Err(format!(
                    "Invalid character class '[...]' in regex pattern '{}'.",
                    val
                ));
            }
        }
        if f == "message_size" && val.parse::<u64>().is_err() {
            return Err(format!(
                "Message size threshold '{}' must be a positive number (KB).",
                val
            ));
        }
        if f == "received_date" && parse_date_filter_value(val, &cond.operator).is_none() {
            return Err(format!(
                "Received date '{}' must be a day count (e.g. 7), YYYY-MM-DD date, or timestamp.",
                val
            ));
        }
    }
    if rule.actions.is_empty() {
        return Err(format!(
            "Rule '{}' must have at least one action.",
            rule.name.trim()
        ));
    }
    for act in &rule.actions {
        let val = act.value.trim();
        match act.action_type.as_str() {
            "move_to_folder" | "copy_to_folder" if val.is_empty() => {
                return Err(format!(
                    "Action '{}' in rule '{}' requires a target folder.",
                    act.action_type,
                    rule.name.trim()
                ));
            }
            "apply_tag" | "remove_tag" if val.is_empty() => {
                return Err(format!(
                    "Action '{}' in rule '{}' requires a label.",
                    act.action_type,
                    rule.name.trim()
                ));
            }
            "set_category" if val.is_empty() => {
                return Err(format!(
                    "Action 'set_category' in rule '{}' requires a category name.",
                    rule.name.trim()
                ));
            }
            "forward_to" => {
                if !is_valid_email_address(val) {
                    return Err(format!(
                        "Forward recipient '{}' in rule '{}' is not a valid email address.",
                        val,
                        rule.name.trim()
                    ));
                }
            }
            "auto_reply" if val.is_empty() => {
                return Err(format!(
                    "Auto-reply message in rule '{}' cannot be empty.",
                    rule.name.trim()
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

fn is_valid_email_address(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() || s.contains(char::is_whitespace) {
        return false;
    }
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    !local.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.')
}

#[derive(Debug, Clone, Copy)]
enum DateFilterValue {
    RelativeDays(i64),
    TimestampRangeMs { start_ms: i64, end_ms: i64 },
}

fn parse_date_filter_value(raw: &str, op: &str) -> Option<DateFilterValue> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if op == "older_than_days" || op == "newer_than_days" {
        return s.parse::<i64>().ok().map(DateFilterValue::RelativeDays);
    }
    if let Ok(date) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        let start_dt = Utc.from_utc_datetime(&date.and_time(NaiveTime::MIN));
        let end_dt =
            Utc.from_utc_datetime(&date.and_time(NaiveTime::from_hms_milli_opt(23, 59, 59, 999)?));
        return Some(DateFilterValue::TimestampRangeMs {
            start_ms: start_dt.timestamp_millis(),
            end_ms: end_dt.timestamp_millis(),
        });
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        let ms = dt.timestamp_millis();
        return Some(DateFilterValue::TimestampRangeMs {
            start_ms: ms,
            end_ms: ms,
        });
    }
    if let Ok(n) = s.parse::<i64>() {
        if (op == "lt" || op == "gt") && n >= 0 && n <= 36_500 {
            return Some(DateFilterValue::RelativeDays(n));
        }
        let ms = if n.abs() < 10_000_000_000 {
            n.saturating_mul(1000)
        } else {
            n
        };
        return Some(DateFilterValue::TimestampRangeMs {
            start_ms: ms,
            end_ms: ms,
        });
    }
    None
}

pub fn evaluate_rule(rule: &MailRuleRecord, msg: &MessageRecord) -> bool {
    evaluate_rule_with_meta(rule, msg, None)
}

pub fn evaluate_rule_with_meta(
    rule: &MailRuleRecord,
    msg: &MessageRecord,
    meta: Option<&MessageExtendedMeta>,
) -> bool {
    evaluate_rule_with_context(rule, msg, meta, None)
}

pub fn evaluate_rule_with_context(
    rule: &MailRuleRecord,
    msg: &MessageRecord,
    meta: Option<&MessageExtendedMeta>,
    ctx: Option<&RuleEvalContext>,
) -> bool {
    if !rule.enabled {
        return false;
    }
    let non_empty_groups: Vec<&RuleConditionGroup> = rule
        .condition_groups
        .iter()
        .filter(|g| !g.conditions.is_empty())
        .collect();
    if rule.conditions.is_empty() && non_empty_groups.is_empty() {
        return false;
    }

    let primary_opt = if rule.conditions.is_empty() {
        None
    } else {
        Some(evaluate_group_mode(
            &rule.match_mode,
            &rule.conditions,
            msg,
            meta,
            ctx,
        ))
    };

    if non_empty_groups.is_empty() {
        return primary_opt.unwrap_or(false);
    }

    let is_any = rule.match_mode.eq_ignore_ascii_case("any");
    let is_none = rule.match_mode.eq_ignore_ascii_case("none");

    if is_any {
        primary_opt.unwrap_or(false)
            || non_empty_groups
                .iter()
                .any(|g| evaluate_group_mode(&g.match_mode, &g.conditions, msg, meta, ctx))
    } else if is_none {
        let primary_hit = primary_opt.unwrap_or(true);
        let any_group = non_empty_groups
            .iter()
            .any(|g| evaluate_group_mode(&g.match_mode, &g.conditions, msg, meta, ctx));
        primary_hit && !any_group
    } else {
        primary_opt.unwrap_or(true)
            && non_empty_groups
                .iter()
                .all(|g| evaluate_group_mode(&g.match_mode, &g.conditions, msg, meta, ctx))
    }
}

fn evaluate_group_mode(
    mode: &str,
    conditions: &[RuleCondition],
    msg: &MessageRecord,
    meta: Option<&MessageExtendedMeta>,
    ctx: Option<&RuleEvalContext>,
) -> bool {
    if conditions.is_empty() {
        return false;
    }
    if mode.eq_ignore_ascii_case("any") {
        conditions
            .iter()
            .any(|c| evaluate_condition_with_context(c, msg, meta, ctx))
    } else if mode.eq_ignore_ascii_case("none") {
        !conditions
            .iter()
            .any(|c| evaluate_condition_with_context(c, msg, meta, ctx))
    } else {
        conditions
            .iter()
            .all(|c| evaluate_condition_with_context(c, msg, meta, ctx))
    }
}

fn match_text(op: &str, haystack: &str, needle: &str, case_sensitive: bool) -> bool {
    if needle.is_empty() {
        return false;
    }
    if op == "regex" {
        return simple_regex_match(needle, haystack, case_sensitive);
    }
    let h = if case_sensitive {
        haystack.to_string()
    } else {
        haystack.to_lowercase()
    };
    let n = if case_sensitive {
        needle.to_string()
    } else {
        needle.to_lowercase()
    };
    match op {
        "equals" | "exact" => h.trim() == n.trim(),
        "not_equals" => h.trim() != n.trim(),
        "not_contains" => !h.contains(&n),
        "starts_with" => h.starts_with(&n),
        "ends_with" => h.ends_with(&n),
        _ => h.contains(&n),
    }
}

fn evaluate_condition_with_context(
    cond: &RuleCondition,
    msg: &MessageRecord,
    meta: Option<&MessageExtendedMeta>,
    ctx: Option<&RuleEvalContext>,
) -> bool {
    let raw = evaluate_condition_inner(cond, msg, meta, ctx);
    if cond.negate {
        !raw
    } else {
        raw
    }
}

fn evaluate_condition_inner(
    cond: &RuleCondition,
    msg: &MessageRecord,
    meta: Option<&MessageExtendedMeta>,
    ctx: Option<&RuleEvalContext>,
) -> bool {
    let field = cond.field.as_str();
    let op = cond.operator.as_str();
    let needle_raw = cond.value.trim();
    let needle = needle_raw.to_lowercase();
    let cs = cond.case_sensitive;

    match field {
        "sender_address" | "sender" => {
            if needle.is_empty() {
                return false;
            }
            if op == "not_contains" || op == "not_equals" {
                match_text(op, &msg.sender_address, needle_raw, cs)
                    && match_text(op, &msg.sender_name, needle_raw, cs)
            } else {
                match_text(op, &msg.sender_address, needle_raw, cs)
                    || match_text(op, &msg.sender_name, needle_raw, cs)
            }
        }
        "sender_domain" => {
            if needle.is_empty() {
                return false;
            }
            let domain = msg.sender_address.split('@').nth(1).unwrap_or("");
            let clean = needle_raw.trim_start_matches('@');
            match_text(op, domain, clean, cs)
        }
        "recipient_address" | "recipient" => {
            if needle.is_empty() {
                return false;
            }
            let joined = msg.to_recipients.join(", ");
            if op == "equals" {
                msg.to_recipients
                    .iter()
                    .any(|r| match_text("equals", r, needle_raw, cs))
            } else {
                match_text(op, &joined, needle_raw, cs)
            }
        }
        "cc_address" => {
            if needle.is_empty() {
                return false;
            }
            let joined = msg.cc_recipients.join(", ");
            if op == "equals" {
                msg.cc_recipients
                    .iter()
                    .any(|r| match_text("equals", r, needle_raw, cs))
            } else {
                match_text(op, &joined, needle_raw, cs)
            }
        }
        "bcc_address" => {
            if needle.is_empty() {
                return false;
            }
            let joined = msg.bcc_recipients.join(", ");
            if op == "equals" {
                msg.bcc_recipients
                    .iter()
                    .any(|r| match_text("equals", r, needle_raw, cs))
            } else {
                match_text(op, &joined, needle_raw, cs)
            }
        }
        "subject_contains" | "subject" => match_text(op, &msg.subject, needle_raw, cs),
        "subject_not_contains" => !match_text("contains", &msg.subject, needle_raw, cs),
        "body_contains" | "body" => {
            let html = msg.body_html.as_deref().unwrap_or("");
            if op == "not_contains" {
                match_text(op, &msg.body_text, needle_raw, cs)
                    && match_text(op, &msg.snippet, needle_raw, cs)
                    && match_text(op, html, needle_raw, cs)
            } else {
                match_text(op, &msg.body_text, needle_raw, cs)
                    || match_text(op, &msg.snippet, needle_raw, cs)
                    || match_text(op, html, needle_raw, cs)
            }
        }
        "exact_text" => {
            if needle_raw.is_empty() {
                return false;
            }
            let html = msg.body_html.as_deref().unwrap_or("");
            let combined = format!("{}\n{}\n{}", msg.subject, msg.body_text, html);
            if cs {
                combined.contains(needle_raw)
            } else {
                combined.to_lowercase().contains(&needle)
            }
        }
        "message_size" => {
            let kb = needle.parse::<u64>().unwrap_or(0);
            let threshold_bytes = kb.saturating_mul(1024);
            match op {
                "lt" | "less_than" => msg.size_bytes < threshold_bytes,
                _ => msg.size_bytes >= threshold_bytes,
            }
        }
        "received_date" => {
            let now_ms = Utc::now().timestamp_millis();
            match parse_date_filter_value(needle_raw, op) {
                Some(DateFilterValue::RelativeDays(days)) => {
                    let cutoff = now_ms - days * 86_400_000;
                    if op == "older_than_days" || op == "lt" || op == "before" {
                        msg.timestamp < cutoff
                    } else {
                        msg.timestamp >= cutoff
                    }
                }
                Some(DateFilterValue::TimestampRangeMs { start_ms, end_ms }) => match op {
                    "before" | "lt" => msg.timestamp <= end_ms,
                    "equals" | "exact" => msg.timestamp >= start_ms && msg.timestamp <= end_ms,
                    _ => msg.timestamp >= start_ms,
                },
                None => false,
            }
        }
        "has_attachment" => {
            let expected = needle != "false" && needle != "0";
            (msg.has_attachments || !msg.attachments.is_empty()) == expected
        }
        "attachment_type" => {
            if needle.is_empty() {
                return false;
            }
            let clean = needle.trim_start_matches('.');
            msg.attachments.iter().any(|att| {
                let ct = att.content_type.to_lowercase();
                let ext = att.filename.rsplit('.').next().unwrap_or("").to_lowercase();
                match clean {
                    "image" | "images" | "photo" => {
                        ct.starts_with("image/")
                            || matches!(
                                ext.as_str(),
                                "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg"
                            )
                    }
                    "document" | "doc" | "docs" => {
                        ct.contains("pdf")
                            || ct.contains("msword")
                            || ct.contains("wordprocessingml")
                            || ct.contains("opendocument.text")
                            || matches!(
                                ext.as_str(),
                                "pdf" | "doc" | "docx" | "odt" | "rtf" | "txt"
                            )
                    }
                    "spreadsheet" | "excel" | "xls" => {
                        ct.contains("excel")
                            || ct.contains("spreadsheetml")
                            || ct.contains("csv")
                            || matches!(ext.as_str(), "xls" | "xlsx" | "csv" | "ods")
                    }
                    "archive" | "zip" => {
                        ct.contains("zip")
                            || ct.contains("tar")
                            || ct.contains("compressed")
                            || matches!(ext.as_str(), "zip" | "tar" | "gz" | "7z" | "rar")
                    }
                    "audio" => {
                        ct.starts_with("audio/")
                            || matches!(ext.as_str(), "mp3" | "wav" | "flac" | "ogg" | "m4a")
                    }
                    "video" => {
                        ct.starts_with("video/")
                            || matches!(ext.as_str(), "mp4" | "mov" | "mkv" | "avi" | "webm")
                    }
                    "calendar" | "ics" => ct.contains("calendar") || ext == "ics",
                    _ => ct.contains(&needle) || ext == clean,
                }
            })
        }
        "attachment_filename" => {
            if needle.is_empty() {
                return false;
            }
            msg.attachments
                .iter()
                .any(|att| match_text(op, &att.filename, needle_raw, cs))
        }
        "existing_label" | "has_tag" => {
            if needle.is_empty() {
                return false;
            }
            let has = msg
                .tag_ids
                .iter()
                .any(|t| t.eq_ignore_ascii_case(needle_raw));
            if op == "not_contains" || op == "not_equals" {
                !has
            } else {
                has
            }
        }
        "importance" => {
            let want_important = needle != "normal" && needle != "false";
            msg.is_important == want_important
        }
        "spam_status" => {
            let status = meta.map(|m| m.spam_status.as_str()).unwrap_or("clean");
            match op {
                "not_equals" => !status.eq_ignore_ascii_case(&needle),
                _ => status.eq_ignore_ascii_case(&needle),
            }
        }
        "mailing_list" => {
            let list_id = meta.and_then(|m| m.list_id.as_deref()).unwrap_or("");
            let headers = meta.and_then(|m| m.raw_headers.as_deref()).unwrap_or("");
            let is_list = !list_id.is_empty()
                || headers.to_ascii_lowercase().contains("list-unsubscribe:")
                || headers.to_ascii_lowercase().contains("precedence: bulk")
                || msg.body_text.to_ascii_lowercase().contains("unsubscribe");
            if needle.is_empty() || needle == "true" || needle == "1" {
                is_list
            } else if needle == "false" || needle == "0" {
                !is_list
            } else {
                list_id.to_lowercase().contains(&needle)
            }
        }
        "category" => {
            let cat = meta.map(|m| m.category.as_str()).unwrap_or("primary");
            if op == "equals"
                || op == "not_equals"
                || op == "contains"
                || op == "not_contains"
                || op == "regex"
            {
                match_text(op, cat, needle_raw, cs)
            } else {
                cat.eq_ignore_ascii_case(&needle)
            }
        }
        "folder" => {
            if needle.is_empty() {
                return false;
            }
            let fname = ctx.and_then(|c| c.folder_name.as_deref()).unwrap_or("");
            let ftype = ctx.and_then(|c| c.folder_type.as_deref()).unwrap_or("");
            if op == "not_contains" || op == "not_equals" {
                match_text(op, &msg.folder_id, needle_raw, cs)
                    && (fname.is_empty() || match_text(op, fname, needle_raw, cs))
                    && (ftype.is_empty() || match_text(op, ftype, needle_raw, cs))
            } else {
                match_text(op, &msg.folder_id, needle_raw, cs)
                    || (!fname.is_empty() && match_text(op, fname, needle_raw, cs))
                    || (!ftype.is_empty() && match_text(op, ftype, needle_raw, cs))
            }
        }
        "receiving_account" | "account_identity" => {
            if needle.is_empty() {
                return false;
            }
            let acc_email = ctx.and_then(|c| c.account_email.as_deref()).unwrap_or("");
            let acc_name = ctx
                .and_then(|c| c.account_display_name.as_deref())
                .unwrap_or("");
            if op == "not_equals" || op == "not_contains" {
                match_text(op, &msg.account_id, needle_raw, cs)
                    && (acc_email.is_empty() || match_text(op, acc_email, needle_raw, cs))
                    && (acc_name.is_empty() || match_text(op, acc_name, needle_raw, cs))
            } else {
                match_text(op, &msg.account_id, needle_raw, cs)
                    || (!acc_email.is_empty() && match_text(op, acc_email, needle_raw, cs))
                    || (!acc_name.is_empty() && match_text(op, acc_name, needle_raw, cs))
            }
        }
        "header_contains" => {
            if needle.is_empty() {
                return false;
            }
            let raw_hdrs = meta.and_then(|m| m.raw_headers.as_deref()).unwrap_or("");
            let envelope = format!(
                "{} {} {} {} {} {}",
                msg.sender_name,
                msg.sender_address,
                msg.to_recipients.join(" "),
                msg.cc_recipients.join(" "),
                msg.subject,
                raw_hdrs
            );
            match_text(op, &envelope, needle_raw, cs)
        }
        _ => false,
    }
}

#[inline]
fn contains_ascii_ic(haystack: &str, needle_lower: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle_lower.as_bytes();
    if n.is_empty() {
        return true;
    }
    if n.len() > h.len() {
        return false;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

/// Deterministic category classifier (runs independently of AI, zero heap allocations).
pub fn categorize_message_deterministic(
    msg: &MessageRecord,
    meta: Option<&MessageExtendedMeta>,
) -> &'static str {
    let sender = msg.sender_address.as_str();
    let subj = msg.subject.as_str();
    let body = msg.body_text.as_str();

    if contains_ascii_ic(sender, "bank")
        || contains_ascii_ic(sender, "stripe")
        || contains_ascii_ic(sender, "paypal")
        || contains_ascii_ic(subj, "statement")
        || contains_ascii_ic(subj, "wire transfer")
        || contains_ascii_ic(subj, "tax")
        || contains_ascii_ic(subj, "account balance")
        || contains_ascii_ic(body, "account balance")
        || contains_ascii_ic(subj, "routing number")
        || contains_ascii_ic(body, "routing number")
    {
        return "finance";
    }
    if contains_ascii_ic(subj, "boarding pass")
        || contains_ascii_ic(subj, "itinerary")
        || contains_ascii_ic(subj, "flight")
        || contains_ascii_ic(subj, "hotel reservation")
        || contains_ascii_ic(subj, "check-in")
        || contains_ascii_ic(body, "check-in")
        || contains_ascii_ic(subj, "confirmation code")
        || contains_ascii_ic(body, "confirmation code")
    {
        return "travel";
    }
    if contains_ascii_ic(subj, "order #")
        || contains_ascii_ic(subj, "your order")
        || contains_ascii_ic(subj, "receipt")
        || contains_ascii_ic(subj, "invoice")
        || contains_ascii_ic(subj, "shipped")
        || contains_ascii_ic(subj, "tracking number")
        || contains_ascii_ic(subj, "order confirmation")
        || contains_ascii_ic(body, "order confirmation")
    {
        return "purchases";
    }
    if contains_ascii_ic(sender, "facebook")
        || contains_ascii_ic(sender, "twitter")
        || contains_ascii_ic(sender, "x.com")
        || contains_ascii_ic(sender, "linkedin")
        || contains_ascii_ic(sender, "instagram")
        || contains_ascii_ic(sender, "discord")
        || contains_ascii_ic(sender, "github.com")
    {
        return "social";
    }
    if contains_ascii_ic(body, "unsubscribe")
        || contains_ascii_ic(subj, "% off")
        || contains_ascii_ic(subj, "sale")
        || contains_ascii_ic(subj, "newsletter")
        || contains_ascii_ic(subj, "promo")
    {
        return "promotions";
    }
    let is_list = meta.and_then(|m| m.list_id.as_ref()).is_some()
        || contains_ascii_ic(sender, "noreply")
        || contains_ascii_ic(sender, "no-reply")
        || contains_ascii_ic(sender, "notifications@");
    if is_list {
        return "updates";
    }
    "primary"
}

fn is_account_smtp_ready(acc: Option<&AccountRecord>) -> bool {
    acc.map(|a| a.is_active && !a.smtp_host.trim().is_empty() && a.smtp_port > 0)
        .unwrap_or(false)
}

fn build_eval_context_map(
    db: &MailDatabase,
) -> (
    HashMap<String, AccountRecord>,
    HashMap<String, (String, String)>,
) {
    let accounts: HashMap<String, AccountRecord> = db
        .get_accounts()
        .unwrap_or_default()
        .into_iter()
        .map(|a| (a.id.clone(), a))
        .collect();
    (accounts, HashMap::new())
}

fn resolve_msg_eval_ctx(
    db: &MailDatabase,
    msg: &MessageRecord,
    accounts: &HashMap<String, AccountRecord>,
    folder_cache: &mut HashMap<String, (String, String)>,
) -> RuleEvalContext {
    if !folder_cache.contains_key(&msg.folder_id) {
        if let Ok(Some(info)) = db.get_folder_info(&msg.folder_id) {
            folder_cache.insert(msg.folder_id.clone(), info);
        }
    }
    let folder_info = folder_cache.get(&msg.folder_id);
    let acc = accounts.get(&msg.account_id);
    RuleEvalContext {
        folder_name: folder_info.map(|f| f.0.clone()),
        folder_type: folder_info.map(|f| f.1.clone()),
        account_email: acc.map(|a| a.email.clone()),
        account_display_name: acc.map(|a| a.display_name.clone()),
    }
}

pub fn test_rule_preview(
    db: &MailDatabase,
    rule: &MailRuleRecord,
    messages: &[MessageRecord],
) -> RuleTestPreview {
    let mut matches = Vec::new();
    let mut matched_count = 0usize;
    let mut temp_rule = rule.clone();
    temp_rule.enabled = true;
    let (accounts, mut folder_cache) = build_eval_context_map(db);

    for msg in messages {
        let meta = db.get_message_extended_meta(&msg.id).ok().flatten();
        let ctx = resolve_msg_eval_ctx(db, msg, &accounts, &mut folder_cache);
        let all_conds: Vec<&RuleCondition> = temp_rule
            .conditions
            .iter()
            .chain(
                temp_rule
                    .condition_groups
                    .iter()
                    .flat_map(|g| g.conditions.iter()),
            )
            .collect();
        let mut traces = Vec::with_capacity(all_conds.len());
        for cond in all_conds {
            let hit = evaluate_condition_with_context(cond, msg, meta.as_ref(), Some(&ctx));
            traces.push(ConditionTrace {
                field: cond.field.clone(),
                operator: cond.operator.clone(),
                value: cond.value.clone(),
                matched: hit,
                reason: if hit {
                    format!(
                        "Matched {} ({}) '{}'",
                        cond.field, cond.operator, cond.value
                    )
                } else {
                    format!(
                        "Did not match {} ({}) '{}'",
                        cond.field, cond.operator, cond.value
                    )
                },
            });
        }
        let matched = evaluate_rule_with_context(&temp_rule, msg, meta.as_ref(), Some(&ctx));
        if matched {
            matched_count += 1;
        }
        matches.push(RulePreviewMatch {
            message_id: msg.id.clone(),
            subject: msg.subject.clone(),
            sender: format!("{} <{}>", msg.sender_name, msg.sender_address),
            timestamp: msg.timestamp,
            matched,
            traces,
        });
    }

    RuleTestPreview {
        evaluated: messages.len(),
        matched_count,
        matches,
    }
}

pub fn detect_rule_conflicts(rules: &[MailRuleRecord]) -> Vec<RuleConflict> {
    let mut conflicts = Vec::new();
    let active: Vec<&MailRuleRecord> = rules.iter().filter(|r| r.enabled).collect();
    for i in 0..active.len() {
        for j in (i + 1)..active.len() {
            let a = active[i];
            let b = active[j];
            let same_conditions = serde_json::to_string(&a.conditions).ok()
                == serde_json::to_string(&b.conditions).ok()
                && !a.conditions.is_empty();
            if same_conditions {
                let a_moves = a.actions.iter().find(|x| {
                    x.action_type == "move_to_folder"
                        || x.action_type == "delete"
                        || x.action_type == "archive"
                });
                let b_moves = b.actions.iter().find(|x| {
                    x.action_type == "move_to_folder"
                        || x.action_type == "delete"
                        || x.action_type == "archive"
                });
                if a.stop_processing {
                    conflicts.push(RuleConflict {
                        rule_a_id: a.id.clone(),
                        rule_a_name: a.name.clone(),
                        rule_b_id: b.id.clone(),
                        rule_b_name: b.name.clone(),
                        conflict_type: "shadowed_rule".to_string(),
                        description: format!(
                            "Rule '{}' has identical conditions and stops processing before '{}' can run.",
                            a.name, b.name
                        ),
                    });
                } else if let (Some(am), Some(bm)) = (a_moves, b_moves) {
                    if am.action_type != bm.action_type || am.value != bm.value {
                        conflicts.push(RuleConflict {
                            rule_a_id: a.id.clone(),
                            rule_a_name: a.name.clone(),
                            rule_b_id: b.id.clone(),
                            rule_b_name: b.name.clone(),
                            conflict_type: "contradictory_destination".to_string(),
                            description: format!(
                                "Rules '{}' and '{}' target conflicting destination actions ({} vs {}).",
                                a.name, b.name, am.action_type, bm.action_type
                            ),
                        });
                    }
                }
            }
        }
    }
    conflicts
}

/// Applies all enabled rules to the specified messages in priority order.
pub fn apply_rules_to_messages(
    db: &MailDatabase,
    messages: &[MessageRecord],
    skip_already_applied: bool,
) -> Result<RuleApplyResult> {
    let mut rules = db.get_mail_rules()?;
    rules.sort_by(|a, b| {
        a.priority
            .cmp(&b.priority)
            .then_with(|| a.created_at.cmp(&b.created_at))
            .then_with(|| a.id.cmp(&b.id))
    });
    let mut result = RuleApplyResult {
        evaluated: messages.len(),
        matched: 0,
        actions_applied: 0,
        errors: Vec::new(),
        notes: Vec::new(),
    };
    if messages.is_empty() {
        return Ok(result);
    }

    if rules.is_empty() {
        for msg in messages {
            let meta = db.get_message_extended_meta(&msg.id).ok().flatten();
            let overridden = meta
                .as_ref()
                .map(|m| m.category_overridden)
                .unwrap_or(false);
            if !overridden
                && meta
                    .as_ref()
                    .map(|m| m.category.as_str())
                    .unwrap_or("primary")
                    == "primary"
            {
                let auto_cat = categorize_message_deterministic(msg, meta.as_ref());
                if auto_cat != "primary" {
                    let _ = db.set_message_category_with_override(&msg.id, auto_cat, false);
                }
            }
        }
        if skip_already_applied {
            run_workflows_for_messages(db, messages);
        }
        return Ok(result);
    }

    let (accounts, mut folder_cache) = build_eval_context_map(db);
    let mut auto_replied_senders: HashSet<String> = HashSet::new();

    for msg in messages {
        let mut msg_matched_any = false;
        let mut deleted_or_moved = false;
        let mut cur_msg = msg.clone();
        let mut cur_meta = db.get_message_extended_meta(&msg.id).ok().flatten();

        for rule in &rules {
            if !rule.enabled {
                continue;
            }
            if skip_already_applied && db.has_rule_executed(&msg.id, &rule.id)? {
                continue;
            }
            let ctx = resolve_msg_eval_ctx(db, &cur_msg, &accounts, &mut folder_cache);
            if !evaluate_rule_with_context(rule, &cur_msg, cur_meta.as_ref(), Some(&ctx)) {
                continue;
            }

            msg_matched_any = true;
            let mut stop_for_msg = rule.stop_processing;
            let mut actions_taken = Vec::new();

            for action in &rule.actions {
                match action.action_type.as_str() {
                    "move_to_folder" => {
                        if action.value.trim().is_empty() {
                            result.errors.push(format!(
                                "Rule '{}': move_to_folder has no target folder.",
                                rule.name
                            ));
                        } else if cur_msg.folder_id != action.value {
                            match db.move_message(&cur_msg.id, &action.value) {
                                Ok(_) => {
                                    cur_msg.folder_id = action.value.clone();
                                    result.actions_applied += 1;
                                    deleted_or_moved = true;
                                    actions_taken.push(format!("move_to_folder:{}", action.value));
                                }
                                Err(e) => result.errors.push(format!(
                                    "Rule '{}': move failed for '{}': {}",
                                    rule.name, cur_msg.subject, e
                                )),
                            }
                        }
                    }
                    "copy_to_folder" => {
                        if action.value.trim().is_empty() {
                            result.errors.push(format!(
                                "Rule '{}': copy_to_folder has no target folder.",
                                rule.name
                            ));
                        } else if db
                            .has_rule_action_executed(&cur_msg.id, &rule.id, "copy_to_folder:")
                            .unwrap_or(false)
                        {
                            result.notes.push(format!(
                                "Rule '{}': skipped duplicate copy to folder for '{}'.",
                                rule.name, cur_msg.subject
                            ));
                        } else {
                            match db.copy_message(&cur_msg.id, &action.value) {
                                Ok(_) => {
                                    result.actions_applied += 1;
                                    actions_taken.push(format!("copy_to_folder:{}", action.value));
                                }
                                Err(e) => result.errors.push(format!(
                                    "Rule '{}': copy failed for '{}': {}",
                                    rule.name, cur_msg.subject, e
                                )),
                            }
                        }
                    }
                    "apply_tag" => {
                        let raw_tag = action.value.trim();
                        if !raw_tag.is_empty() {
                            let resolved = db
                                .resolve_tag_id(raw_tag)
                                .ok()
                                .flatten()
                                .unwrap_or_else(|| raw_tag.to_string());
                            if !cur_msg.tag_ids.iter().any(|t| t == &resolved) {
                                match db.add_message_tag(&cur_msg.id, &resolved) {
                                    Ok(added) => {
                                        cur_msg.tag_ids.push(resolved.clone());
                                        if added {
                                            result.actions_applied += 1;
                                            actions_taken.push(format!("apply_tag:{resolved}"));
                                        }
                                    }
                                    Err(e) => result
                                        .errors
                                        .push(format!("Rule '{}': tag failed: {}", rule.name, e)),
                                }
                            }
                        }
                    }
                    "remove_tag" => {
                        let raw_tag = action.value.trim();
                        if !raw_tag.is_empty() {
                            let resolved = db
                                .resolve_tag_id(raw_tag)
                                .ok()
                                .flatten()
                                .unwrap_or_else(|| raw_tag.to_string());
                            match db.remove_message_tag(&cur_msg.id, &resolved) {
                                Ok(removed) => {
                                    cur_msg.tag_ids.retain(|t| t != &resolved);
                                    if removed {
                                        result.actions_applied += 1;
                                        actions_taken.push(format!("remove_tag:{resolved}"));
                                    }
                                }
                                Err(e) => result.errors.push(format!(
                                    "Rule '{}': remove tag failed: {}",
                                    rule.name, e
                                )),
                            }
                        }
                    }
                    "set_category" => {
                        let cat = if action.value.trim().is_empty() {
                            categorize_message_deterministic(&cur_msg, cur_meta.as_ref())
                                .to_string()
                        } else {
                            action.value.trim().to_lowercase()
                        };
                        let user_overridden = cur_meta
                            .as_ref()
                            .map(|m| m.category_overridden)
                            .unwrap_or(false);
                        if user_overridden {
                            result.notes.push(format!(
                                "Rule '{}': preserved user category override on '{}'.",
                                rule.name, cur_msg.subject
                            ));
                        } else if cur_meta.as_ref().map(|m| m.category.as_str())
                            != Some(cat.as_str())
                        {
                            if let Err(e) =
                                db.set_message_category_with_override(&cur_msg.id, &cat, false)
                            {
                                result.errors.push(format!("Rule '{}': {}", rule.name, e));
                            } else {
                                if let Some(ref mut m) = cur_meta {
                                    m.category = cat.clone();
                                }
                                result.actions_applied += 1;
                                actions_taken.push(format!("set_category:{cat}"));
                            }
                        }
                    }
                    "mark_read" => {
                        if !cur_msg.is_read {
                            if let Err(e) = db.set_read(&cur_msg.id, true) {
                                result.errors.push(format!("Rule '{}': {}", rule.name, e));
                            } else {
                                cur_msg.is_read = true;
                                result.actions_applied += 1;
                                actions_taken.push("mark_read".to_string());
                            }
                        }
                    }
                    "mark_unread" => {
                        if cur_msg.is_read {
                            if let Err(e) = db.set_read(&cur_msg.id, false) {
                                result.errors.push(format!("Rule '{}': {}", rule.name, e));
                            } else {
                                cur_msg.is_read = false;
                                result.actions_applied += 1;
                                actions_taken.push("mark_unread".to_string());
                            }
                        }
                    }
                    "star" => {
                        if !cur_msg.is_starred {
                            if let Err(e) = db.set_starred(&cur_msg.id, true) {
                                result.errors.push(format!("Rule '{}': {}", rule.name, e));
                            } else {
                                cur_msg.is_starred = true;
                                result.actions_applied += 1;
                                actions_taken.push("star".to_string());
                            }
                        }
                    }
                    "unstar" => {
                        if cur_msg.is_starred {
                            if let Err(e) = db.set_starred(&cur_msg.id, false) {
                                result.errors.push(format!("Rule '{}': {}", rule.name, e));
                            } else {
                                cur_msg.is_starred = false;
                                result.actions_applied += 1;
                                actions_taken.push("unstar".to_string());
                            }
                        }
                    }
                    "mark_important" => {
                        if !cur_msg.is_important {
                            if let Err(e) = db.set_important(&cur_msg.id, true) {
                                result.errors.push(format!("Rule '{}': {}", rule.name, e));
                            } else {
                                cur_msg.is_important = true;
                                result.actions_applied += 1;
                                actions_taken.push("mark_important".to_string());
                            }
                        }
                    }
                    "archive" => {
                        match db.ensure_account_folder(
                            &cur_msg.account_id,
                            "archive",
                            "Archive",
                            "Archive",
                        ) {
                            Ok(arch_id) => {
                                if cur_msg.folder_id != arch_id {
                                    if let Err(e) = db.move_message(&cur_msg.id, &arch_id) {
                                        result.errors.push(format!("Rule '{}': {}", rule.name, e));
                                    } else {
                                        cur_msg.folder_id = arch_id;
                                        result.actions_applied += 1;
                                        deleted_or_moved = true;
                                        actions_taken.push("archive".to_string());
                                    }
                                }
                            }
                            Err(e) => result.errors.push(format!("Rule '{}': {}", rule.name, e)),
                        }
                    }
                    "delete" => {
                        match db.ensure_account_folder(
                            &cur_msg.account_id,
                            "trash",
                            "Trash",
                            "Trash",
                        ) {
                            Ok(trash_id) => {
                                if cur_msg.folder_id != trash_id {
                                    if let Err(e) = db.move_message(&cur_msg.id, &trash_id) {
                                        result.errors.push(format!("Rule '{}': {}", rule.name, e));
                                    } else {
                                        cur_msg.folder_id = trash_id;
                                        result.actions_applied += 1;
                                        deleted_or_moved = true;
                                        actions_taken.push("delete".to_string());
                                    }
                                }
                            }
                            Err(e) => result.errors.push(format!("Rule '{}': {}", rule.name, e)),
                        }
                    }
                    "auto_reply" => {
                        let sender = cur_msg.sender_address.trim().to_ascii_lowercase();
                        let acc_opt = accounts.get(&cur_msg.account_id);
                        let raw_hdrs = cur_meta
                            .as_ref()
                            .and_then(|m| m.raw_headers.as_deref())
                            .unwrap_or("")
                            .to_ascii_lowercase();
                        let already_replied = db
                            .has_rule_action_executed(&cur_msg.id, &rule.id, "auto_reply")
                            .unwrap_or(false);
                        let is_automated = sender.is_empty()
                            || sender.contains("noreply")
                            || sender.contains("no-reply")
                            || sender.contains("mailer-daemon")
                            || sender.contains("postmaster")
                            || cur_meta.as_ref().and_then(|m| m.list_id.as_ref()).is_some()
                            || raw_hdrs.contains("auto-submitted:")
                            || auto_replied_senders.contains(&sender);
                        if already_replied {
                            result.notes.push(format!(
                                "Rule '{}': skipped duplicate auto-reply for '{}'.",
                                rule.name, cur_msg.subject
                            ));
                        } else if !is_account_smtp_ready(acc_opt) {
                            result.notes.push(format!(
                                "Rule '{}': skipped auto-reply for '{}' because outgoing SMTP is not configured or disabled for account '{}'.",
                                rule.name, cur_msg.subject, cur_msg.account_id
                            ));
                        } else if is_automated {
                            result.notes.push(format!(
                                "Rule '{}': skipped auto-reply to '{}' (loop-prevention safeguard).",
                                rule.name, cur_msg.sender_address
                            ));
                        } else if !action.value.trim().is_empty() {
                            auto_replied_senders.insert(sender);
                            let outbox_id = format!(
                                "autoreply_{}_{}",
                                cur_msg.id,
                                Utc::now().timestamp_millis()
                            );
                            let reply_subj = if cur_msg.subject.to_lowercase().starts_with("re:") {
                                cur_msg.subject.clone()
                            } else {
                                format!("Re: {}", cur_msg.subject)
                            };
                            let outbox_rec = OutboxMessageRecord {
                                id: outbox_id,
                                account_id: cur_msg.account_id.clone(),
                                to_recipients: vec![cur_msg.sender_address.clone()],
                                cc_recipients: Vec::new(),
                                bcc_recipients: Vec::new(),
                                subject: reply_subj,
                                body_text: action.value.clone(),
                                body_html: None,
                                attachments_json: "[]".to_string(),
                                status: "pending".to_string(),
                                error_message: None,
                                created_at: Utc::now().timestamp(),
                                scheduled_at: None,
                            };
                            if let Err(e) = db.enqueue_outbox(&outbox_rec) {
                                result.errors.push(format!(
                                    "Rule '{}': auto-reply enqueue failed: {}",
                                    rule.name, e
                                ));
                            } else {
                                result.actions_applied += 1;
                                actions_taken.push("auto_reply".to_string());
                            }
                        }
                    }
                    "forward_to" => {
                        let target = action.value.trim();
                        let acc_opt = accounts.get(&cur_msg.account_id);
                        let raw_hdrs = cur_meta
                            .as_ref()
                            .and_then(|m| m.raw_headers.as_deref())
                            .unwrap_or("")
                            .to_ascii_lowercase();
                        let already_forwarded = db
                            .has_rule_action_executed(&cur_msg.id, &rule.id, "forward_to:")
                            .unwrap_or(false);
                        let is_forward_loop = target.eq_ignore_ascii_case(&cur_msg.sender_address)
                            || acc_opt
                                .map(|a| target.eq_ignore_ascii_case(&a.email))
                                .unwrap_or(false)
                            || cur_msg
                                .subject
                                .to_ascii_lowercase()
                                .contains("[auto-forwarded]")
                            || raw_hdrs.contains("x-celestial-autoforward:");

                        let smtp_ready = is_account_smtp_ready(acc_opt);

                        if !is_valid_email_address(target) {
                            result.errors.push(format!(
                                "Rule '{}': invalid forward recipient '{}'.",
                                rule.name, target
                            ));
                        } else if already_forwarded {
                            result.notes.push(format!(
                                "Rule '{}': skipped duplicate forward for '{}'.",
                                rule.name, cur_msg.subject
                            ));
                        } else if !smtp_ready {
                            result.notes.push(format!(
                                "Rule '{}': skipped forwarding '{}' because outgoing SMTP is not configured or disabled for account '{}'.",
                                rule.name, cur_msg.subject, cur_msg.account_id
                            ));
                        } else if is_forward_loop {
                            result.notes.push(format!(
                                "Rule '{}': skipped forwarding to '{}' (loop-prevention safeguard).",
                                rule.name, target
                            ));
                        } else {
                            let outbox_id = format!(
                                "fwd_rule_{}_{}",
                                cur_msg.id,
                                Utc::now().timestamp_millis()
                            );
                            let fwd_subject = if cur_msg.subject.to_lowercase().starts_with("fwd:")
                            {
                                format!("{} [Auto-Forwarded]", cur_msg.subject)
                            } else {
                                format!("Fwd: {} [Auto-Forwarded]", cur_msg.subject)
                            };
                            let outbox_rec = OutboxMessageRecord {
                                id: outbox_id,
                                account_id: cur_msg.account_id.clone(),
                                to_recipients: vec![target.to_string()],
                                cc_recipients: Vec::new(),
                                bcc_recipients: Vec::new(),
                                subject: fwd_subject,
                                body_text: format!(
                                    "\n---------- Forwarded by rule '{}' ----------\nFrom: {} <{}>\nSubject: {}\n\n{}",
                                    rule.name, cur_msg.sender_name, cur_msg.sender_address, cur_msg.subject, cur_msg.body_text
                                ),
                                body_html: cur_msg.body_html.clone(),
                                attachments_json: "[]".to_string(),
                                status: "pending".to_string(),
                                error_message: None,
                                created_at: Utc::now().timestamp(),
                                scheduled_at: None,
                            };
                            if let Err(e) = db.enqueue_outbox(&outbox_rec) {
                                result.errors.push(format!(
                                    "Rule '{}': failed to queue forward to {}: {}",
                                    rule.name, target, e
                                ));
                            } else {
                                result.actions_applied += 1;
                                actions_taken.push(format!("forward_to:{target}"));
                                result.notes.push(format!(
                                    "Rule '{}': queued forward to {} (runs locally while CELESTIAL Mail is open).",
                                    rule.name, target
                                ));
                            }
                        }
                    }
                    "stop_processing" => {
                        stop_for_msg = true;
                        actions_taken.push("stop_processing".to_string());
                    }
                    other => {
                        result.errors.push(format!(
                            "Rule '{}': unsupported action '{}'.",
                            rule.name, other
                        ));
                    }
                }
            }

            let _ = db.record_rule_execution(&cur_msg.id, &rule.id);
            if !actions_taken.is_empty() || stop_for_msg {
                let _ = db.log_rule_execution(
                    &rule.id,
                    &rule.name,
                    &cur_msg.id,
                    true,
                    &actions_taken,
                    &format!(
                        "Matched rule '{}' on message '{}'",
                        rule.name, cur_msg.subject
                    ),
                );
            }

            if stop_for_msg || deleted_or_moved {
                break;
            }
        }

        // Deterministic fallback categorization only when no rule set a category AND user did not manually override
        let user_overridden = cur_meta
            .as_ref()
            .map(|m| m.category_overridden)
            .unwrap_or(false);
        if !user_overridden
            && cur_meta
                .as_ref()
                .map(|m| m.category.as_str())
                .unwrap_or("primary")
                == "primary"
        {
            let auto_cat = categorize_message_deterministic(&cur_msg, cur_meta.as_ref());
            if auto_cat != "primary" {
                let _ = db.set_message_category_with_override(&cur_msg.id, auto_cat, false);
            }
        }

        if msg_matched_any {
            result.matched += 1;
        }
    }

    if skip_already_applied {
        run_workflows_for_messages(db, messages);
    }

    Ok(result)
}

pub fn run_workflows_for_messages(db: &MailDatabase, messages: &[MessageRecord]) {
    let Ok(workflows) = db.get_workflows() else {
        return;
    };
    if workflows.is_empty() || messages.is_empty() {
        return;
    }
    let exports_dir = db.storage_dir().join("WorkflowExports");
    for msg in messages {
        for wf in &workflows {
            if !wf.enabled {
                continue;
            }
            if wf.trigger_type == "new_message" || wf.trigger_type == "rule_matched" {
                let _ = super::workflows::execute_workflow(db, wf, msg, &exports_dir);
            }
        }
    }
}
