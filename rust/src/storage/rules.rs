use chrono::Utc;
use rusqlite::Result;
use serde::{Deserialize, Serialize};

use super::db::MailDatabase;
use super::models::{MessageRecord, OutboxMessageRecord};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleCondition {
    pub field: String,
    #[serde(default = "default_operator")]
    pub operator: String,
    #[serde(default)]
    pub value: String,
}

fn default_operator() -> String {
    "contains".to_string()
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
    pub match_mode: String, // "all" (AND) | "any" (OR)
    #[serde(default)]
    pub conditions: Vec<RuleCondition>,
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

pub fn evaluate_rule(rule: &MailRuleRecord, msg: &MessageRecord) -> bool {
    if !rule.enabled || rule.conditions.is_empty() {
        return false;
    }
    let is_any = rule.match_mode.eq_ignore_ascii_case("any");
    if is_any {
        rule.conditions.iter().any(|c| evaluate_condition(c, msg))
    } else {
        rule.conditions.iter().all(|c| evaluate_condition(c, msg))
    }
}

fn evaluate_condition(cond: &RuleCondition, msg: &MessageRecord) -> bool {
    let field = cond.field.as_str();
    let op = cond.operator.as_str();
    let needle = cond.value.trim().to_lowercase();

    match field {
        "sender_address" | "sender" => {
            if needle.is_empty() {
                return false;
            }
            let addr = msg.sender_address.to_lowercase();
            let name = msg.sender_name.to_lowercase();
            match op {
                "equals" => addr == needle || name == needle,
                "not_contains" => !addr.contains(&needle) && !name.contains(&needle),
                _ => addr.contains(&needle) || name.contains(&needle),
            }
        }
        "sender_domain" => {
            if needle.is_empty() {
                return false;
            }
            let domain = msg
                .sender_address
                .split('@')
                .nth(1)
                .unwrap_or("")
                .to_lowercase();
            let clean_needle = needle.trim_start_matches('@');
            match op {
                "equals" => domain == clean_needle,
                "not_contains" => !domain.contains(clean_needle),
                _ => domain.contains(clean_needle),
            }
        }
        "recipient_address" => {
            if needle.is_empty() {
                return false;
            }
            let joined = msg.to_recipients.join(", ").to_lowercase();
            match op {
                "equals" => msg
                    .to_recipients
                    .iter()
                    .any(|r| r.trim().to_lowercase() == needle),
                "not_contains" => !joined.contains(&needle),
                _ => joined.contains(&needle),
            }
        }
        "cc_address" => {
            if needle.is_empty() {
                return false;
            }
            let joined = msg.cc_recipients.join(", ").to_lowercase();
            match op {
                "equals" => msg
                    .cc_recipients
                    .iter()
                    .any(|r| r.trim().to_lowercase() == needle),
                "not_contains" => !joined.contains(&needle),
                _ => joined.contains(&needle),
            }
        }
        "subject_contains" | "subject" => {
            if needle.is_empty() {
                return false;
            }
            let subj = msg.subject.to_lowercase();
            match op {
                "equals" => subj == needle,
                "not_contains" => !subj.contains(&needle),
                _ => subj.contains(&needle),
            }
        }
        "subject_not_contains" => {
            if needle.is_empty() {
                return false;
            }
            !msg.subject.to_lowercase().contains(&needle)
        }
        "body_contains" | "body" => {
            if needle.is_empty() {
                return false;
            }
            let text = msg.body_text.to_lowercase();
            let snip = msg.snippet.to_lowercase();
            let html = msg.body_html.as_deref().unwrap_or("").to_lowercase();
            let matched =
                text.contains(&needle) || snip.contains(&needle) || html.contains(&needle);
            if op == "not_contains" {
                !matched
            } else {
                matched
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
        "has_attachment" => {
            let expected = needle != "false" && needle != "0";
            msg.has_attachments == expected
        }
        "importance" => {
            let want_important = needle != "normal" && needle != "false";
            msg.is_important == want_important
        }
        "receiving_account" => {
            if needle.is_empty() {
                return false;
            }
            msg.account_id.to_lowercase() == needle
        }
        "header_contains" => {
            if needle.is_empty() {
                return false;
            }
            // Match against stored envelope fields (From/To/Cc/Subject)
            let envelope = format!(
                "{} {} {} {} {}",
                msg.sender_name,
                msg.sender_address,
                msg.to_recipients.join(" "),
                msg.cc_recipients.join(" "),
                msg.subject
            )
            .to_lowercase();
            envelope.contains(&needle)
        }
        _ => false,
    }
}

/// Applies all enabled rules to the specified messages in priority order.
/// When `skip_already_applied` is true (automatic sync), skips `(message_id, rule_id)`
/// pairs already recorded in `rule_executions` to prevent duplicate processing and loops.
pub fn apply_rules_to_messages(
    db: &MailDatabase,
    messages: &[MessageRecord],
    skip_already_applied: bool,
) -> Result<RuleApplyResult> {
    let rules = db.get_mail_rules()?;
    let mut result = RuleApplyResult {
        evaluated: messages.len(),
        matched: 0,
        actions_applied: 0,
        errors: Vec::new(),
        notes: Vec::new(),
    };
    if rules.is_empty() || messages.is_empty() {
        return Ok(result);
    }

    for msg in messages {
        let mut msg_matched_any = false;
        let mut deleted_or_moved = false;

        for rule in &rules {
            if !rule.enabled {
                continue;
            }
            if skip_already_applied && db.has_rule_executed(&msg.id, &rule.id)? {
                continue;
            }
            if !evaluate_rule(rule, msg) {
                continue;
            }

            msg_matched_any = true;
            let mut stop_for_msg = rule.stop_processing;

            for action in &rule.actions {
                match action.action_type.as_str() {
                    "move_to_folder" => {
                        if action.value.trim().is_empty() {
                            result.errors.push(format!(
                                "Rule '{}': move_to_folder has no target folder.",
                                rule.name
                            ));
                        } else if msg.folder_id != action.value {
                            match db.move_message(&msg.id, &action.value) {
                                Ok(_) => {
                                    result.actions_applied += 1;
                                    deleted_or_moved = true;
                                }
                                Err(e) => result.errors.push(format!(
                                    "Rule '{}': move failed for '{}': {}",
                                    rule.name, msg.subject, e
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
                        } else {
                            match db.copy_message(&msg.id, &action.value) {
                                Ok(_) => result.actions_applied += 1,
                                Err(e) => result.errors.push(format!(
                                    "Rule '{}': copy failed for '{}': {}",
                                    rule.name, msg.subject, e
                                )),
                            }
                        }
                    }
                    "apply_tag" => {
                        if !action.value.trim().is_empty() {
                            match db.toggle_message_tag(&msg.id, &action.value) {
                                Ok(_) => result.actions_applied += 1,
                                Err(e) => result
                                    .errors
                                    .push(format!("Rule '{}': tag failed: {}", rule.name, e)),
                            }
                        }
                    }
                    "mark_read" => {
                        if !msg.is_read {
                            if let Err(e) = db.set_read(&msg.id, true) {
                                result.errors.push(format!("Rule '{}': {}", rule.name, e));
                            } else {
                                result.actions_applied += 1;
                            }
                        }
                    }
                    "mark_unread" => {
                        if msg.is_read {
                            if let Err(e) = db.set_read(&msg.id, false) {
                                result.errors.push(format!("Rule '{}': {}", rule.name, e));
                            } else {
                                result.actions_applied += 1;
                            }
                        }
                    }
                    "star" => {
                        if !msg.is_starred {
                            if let Err(e) = db.set_starred(&msg.id, true) {
                                result.errors.push(format!("Rule '{}': {}", rule.name, e));
                            } else {
                                result.actions_applied += 1;
                            }
                        }
                    }
                    "unstar" => {
                        if msg.is_starred {
                            if let Err(e) = db.set_starred(&msg.id, false) {
                                result.errors.push(format!("Rule '{}': {}", rule.name, e));
                            } else {
                                result.actions_applied += 1;
                            }
                        }
                    }
                    "mark_important" => {
                        if !msg.is_important {
                            if let Err(e) = db.set_important(&msg.id, true) {
                                result.errors.push(format!("Rule '{}': {}", rule.name, e));
                            } else {
                                result.actions_applied += 1;
                            }
                        }
                    }
                    "archive" => {
                        match db.ensure_account_folder(
                            &msg.account_id,
                            "archive",
                            "Archive",
                            "Archive",
                        ) {
                            Ok(arch_id) => {
                                if msg.folder_id != arch_id {
                                    if let Err(e) = db.move_message(&msg.id, &arch_id) {
                                        result.errors.push(format!("Rule '{}': {}", rule.name, e));
                                    } else {
                                        result.actions_applied += 1;
                                        deleted_or_moved = true;
                                    }
                                }
                            }
                            Err(e) => result.errors.push(format!("Rule '{}': {}", rule.name, e)),
                        }
                    }
                    "delete" => {
                        match db.ensure_account_folder(&msg.account_id, "trash", "Trash", "Trash") {
                            Ok(trash_id) => {
                                if msg.folder_id != trash_id {
                                    if let Err(e) = db.move_message(&msg.id, &trash_id) {
                                        result.errors.push(format!("Rule '{}': {}", rule.name, e));
                                    } else {
                                        result.actions_applied += 1;
                                        deleted_or_moved = true;
                                    }
                                }
                            }
                            Err(e) => result.errors.push(format!("Rule '{}': {}", rule.name, e)),
                        }
                    }
                    "forward_to" => {
                        let target = action.value.trim();
                        if target.is_empty() || !target.contains('@') {
                            result.errors.push(format!(
                                "Rule '{}': invalid forward recipient '{}'.",
                                rule.name, target
                            ));
                        } else {
                            // Queue into outbox for CELESTIAL Mail to send when online;
                            // explain that client-side rules require CELESTIAL Mail to run.
                            let outbox_id =
                                format!("fwd_rule_{}_{}", msg.id, Utc::now().timestamp_millis());
                            let fwd_subject = if msg.subject.to_lowercase().starts_with("fwd:") {
                                msg.subject.clone()
                            } else {
                                format!("Fwd: {}", msg.subject)
                            };
                            let outbox_rec = OutboxMessageRecord {
                                id: outbox_id,
                                account_id: msg.account_id.clone(),
                                to_recipients: vec![target.to_string()],
                                cc_recipients: Vec::new(),
                                bcc_recipients: Vec::new(),
                                subject: fwd_subject,
                                body_text: format!(
                                    "\n---------- Forwarded by rule '{}' ----------\nFrom: {} <{}>\nSubject: {}\n\n{}",
                                    rule.name, msg.sender_name, msg.sender_address, msg.subject, msg.body_text
                                ),
                                body_html: msg.body_html.clone(),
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
                                result.notes.push(format!(
                                    "Rule '{}': queued forward to {} (runs locally while CELESTIAL Mail is open).",
                                    rule.name, target
                                ));
                            }
                        }
                    }
                    "stop_processing" => {
                        stop_for_msg = true;
                    }
                    other => {
                        result.errors.push(format!(
                            "Rule '{}': unsupported action '{}'.",
                            rule.name, other
                        ));
                    }
                }
            }

            let _ = db.record_rule_execution(&msg.id, &rule.id);

            if stop_for_msg || deleted_or_moved {
                break;
            }
        }

        if msg_matched_any {
            result.matched += 1;
        }
    }

    Ok(result)
}
