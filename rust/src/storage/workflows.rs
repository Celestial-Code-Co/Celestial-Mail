use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use uuid::Uuid;

use super::db::MailDatabase;
use super::models::{MessageRecord, TagRecord, TaskRecord};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowStep {
    pub id: String,
    pub step_type: String, // "condition_branch" | "apply_label" | "set_category" | "move_folder" | "extract_invoice" | "save_attachments" | "create_purchase_record" | "create_task" | "notify_user" | "delay" | "manual_approval"
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub config_json: String,
    #[serde(default)]
    pub delay_seconds: u64,
    #[serde(default)]
    pub requires_approval: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowRecord {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub trigger_type: String, // "new_message" | "rule_matched" | "manual" | "scheduled"
    #[serde(default)]
    pub trigger_config_json: String,
    #[serde(default)]
    pub steps: Vec<WorkflowStep>,
    #[serde(default = "default_retry_max")]
    pub retry_max: u32,
    pub created_at: i64,
    pub updated_at: i64,
}

fn default_true() -> bool {
    true
}

fn default_retry_max() -> u32 {
    2
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowExecutionRecord {
    pub id: String,
    pub workflow_id: String,
    pub workflow_name: String,
    pub message_id: String,
    pub status: String, // "completed" | "waiting_approval" | "delayed" | "failed"
    pub current_step: usize,
    pub logs: Vec<String>,
    pub retry_count: u32,
    pub pending_approval_step: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

pub fn builtin_workflow_templates() -> Vec<WorkflowRecord> {
    let now = Utc::now().timestamp_millis();
    vec![
        WorkflowRecord {
            id: "tpl_purchase_invoice".to_string(),
            name: "Purchase Invoice & Receipt Automation".to_string(),
            description: "New purchase email -> Detect order -> Apply Purchases label -> Extract invoice -> Save attachment -> Create purchase record -> Notify user".to_string(),
            enabled: true,
            trigger_type: "new_message".to_string(),
            trigger_config_json: "{\"keywords\":[\"order\",\"invoice\",\"receipt\"]}".to_string(),
            steps: vec![
                WorkflowStep {
                    id: "step_detect".to_string(),
                    step_type: "condition_branch".to_string(),
                    label: "Detect order / invoice".to_string(),
                    config_json: "{\"keywords\":[\"order\",\"invoice\",\"receipt\",\"payment\"]}".to_string(),
                    delay_seconds: 0,
                    requires_approval: false,
                },
                WorkflowStep {
                    id: "step_label".to_string(),
                    step_type: "apply_label".to_string(),
                    label: "Apply Purchases label".to_string(),
                    config_json: "{\"label\":\"Purchases\"}".to_string(),
                    delay_seconds: 0,
                    requires_approval: false,
                },
                WorkflowStep {
                    id: "step_extract".to_string(),
                    step_type: "extract_invoice".to_string(),
                    label: "Extract invoice details".to_string(),
                    config_json: "{}".to_string(),
                    delay_seconds: 0,
                    requires_approval: false,
                },
                WorkflowStep {
                    id: "step_save_att".to_string(),
                    step_type: "save_attachments".to_string(),
                    label: "Save attachment to Purchases folder".to_string(),
                    config_json: "{\"subfolder\":\"Purchases\"}".to_string(),
                    delay_seconds: 0,
                    requires_approval: false,
                },
                WorkflowStep {
                    id: "step_record".to_string(),
                    step_type: "create_purchase_record".to_string(),
                    label: "Create purchase record".to_string(),
                    config_json: "{}".to_string(),
                    delay_seconds: 0,
                    requires_approval: false,
                },
                WorkflowStep {
                    id: "step_notify".to_string(),
                    step_type: "notify_user".to_string(),
                    label: "Notify user".to_string(),
                    config_json: "{\"message\":\"New purchase invoice processed\"}".to_string(),
                    delay_seconds: 0,
                    requires_approval: false,
                },
            ],
            retry_max: 2,
            created_at: now,
            updated_at: now,
        },
        WorkflowRecord {
            id: "tpl_action_item_followup".to_string(),
            name: "Action Item Task Escalation".to_string(),
            description: "Convert urgent emails with action requests into prioritized Tasks with approval gate".to_string(),
            enabled: false,
            trigger_type: "new_message".to_string(),
            trigger_config_json: "{\"keywords\":[\"action required\",\"deadline\",\"please review\"]}".to_string(),
            steps: vec![
                WorkflowStep {
                    id: "step_cond".to_string(),
                    step_type: "condition_branch".to_string(),
                    label: "Match action-required language".to_string(),
                    config_json: "{\"keywords\":[\"action required\",\"deadline\",\"please review\",\"urgent\"]}".to_string(),
                    delay_seconds: 0,
                    requires_approval: false,
                },
                WorkflowStep {
                    id: "step_task".to_string(),
                    step_type: "create_task".to_string(),
                    label: "Create follow-up task".to_string(),
                    config_json: "{\"priority\":\"High\"}".to_string(),
                    delay_seconds: 0,
                    requires_approval: false,
                },
            ],
            retry_max: 2,
            created_at: now,
            updated_at: now,
        },
    ]
}

pub fn execute_workflow(
    db: &MailDatabase,
    workflow: &WorkflowRecord,
    msg: &MessageRecord,
    exports_dir: &Path,
) -> Result<WorkflowExecutionRecord, String> {
    execute_workflow_from_step(db, workflow, msg, exports_dir, 0, None)
}

pub fn execute_workflow_from_step(
    db: &MailDatabase,
    workflow: &WorkflowRecord,
    msg: &MessageRecord,
    exports_dir: &Path,
    start_step: usize,
    existing_exec_id: Option<&str>,
) -> Result<WorkflowExecutionRecord, String> {
    let now = Utc::now().timestamp_millis();
    let exec_id = existing_exec_id
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("wfe_{}", Uuid::new_v4().simple()));
    let mut logs = Vec::new();
    let mut extracted_invoice = String::new();

    for (idx, step) in workflow.steps.iter().enumerate().skip(start_step) {
        if step.requires_approval && existing_exec_id.is_none() {
            logs.push(format!(
                "Paused at step '{}' awaiting manual approval",
                step.label
            ));
            let rec = WorkflowExecutionRecord {
                id: exec_id,
                workflow_id: workflow.id.clone(),
                workflow_name: workflow.name.clone(),
                message_id: msg.id.clone(),
                status: "waiting_approval".to_string(),
                current_step: idx,
                logs,
                retry_count: 0,
                pending_approval_step: Some(step.id.clone()),
                created_at: now,
                updated_at: Utc::now().timestamp_millis(),
            };
            db.save_workflow_execution(&rec)
                .map_err(|e| e.to_string())?;
            return Ok(rec);
        }

        if step.delay_seconds > 0 {
            logs.push(format!(
                "Step '{}' scheduled with {}s delay",
                step.label, step.delay_seconds
            ));
        }

        match step.step_type.as_str() {
            "condition_branch" => {
                let cfg: serde_json::Value =
                    serde_json::from_str(&step.config_json).unwrap_or(serde_json::Value::Null);
                let keywords: Vec<String> = cfg["keywords"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_lowercase()))
                            .collect()
                    })
                    .unwrap_or_default();
                let hay = format!("{} {}", msg.subject, msg.body_text).to_lowercase();
                let matched = keywords.is_empty() || keywords.iter().any(|k| hay.contains(k));
                if !matched {
                    logs.push(format!(
                        "Branch '{}' evaluated false; workflow stopped cleanly.",
                        step.label
                    ));
                    let rec = WorkflowExecutionRecord {
                        id: exec_id,
                        workflow_id: workflow.id.clone(),
                        workflow_name: workflow.name.clone(),
                        message_id: msg.id.clone(),
                        status: "completed".to_string(),
                        current_step: idx,
                        logs,
                        retry_count: 0,
                        pending_approval_step: None,
                        created_at: now,
                        updated_at: Utc::now().timestamp_millis(),
                    };
                    db.save_workflow_execution(&rec)
                        .map_err(|e| e.to_string())?;
                    return Ok(rec);
                }
                logs.push(format!("Branch '{}' matched.", step.label));
            }
            "apply_label" => {
                let cfg: serde_json::Value =
                    serde_json::from_str(&step.config_json).unwrap_or(serde_json::Value::Null);
                let label_name = cfg["label"].as_str().unwrap_or("Purchases").trim();
                let tags = db.get_tags().map_err(|e| e.to_string())?;
                let tag_id = if let Some(existing) = tags
                    .iter()
                    .find(|t| t.name.eq_ignore_ascii_case(label_name))
                {
                    existing.id.clone()
                } else {
                    let new_tag = TagRecord {
                        id: format!("tag_{}", label_name.to_lowercase().replace(' ', "_")),
                        name: label_name.to_string(),
                        color: "#38BDF8".to_string(),
                        is_system: false,
                    };
                    db.save_tag(&new_tag).map_err(|e| e.to_string())?;
                    new_tag.id
                };
                if !msg.tag_ids.contains(&tag_id) {
                    let _ = db.toggle_message_tag(&msg.id, &tag_id);
                }
                let _ = db.set_message_category(&msg.id, &label_name.to_lowercase());
                logs.push(format!("Applied label '{}'.", label_name));
            }
            "set_category" => {
                let cfg: serde_json::Value =
                    serde_json::from_str(&step.config_json).unwrap_or(serde_json::Value::Null);
                let cat = cfg["category"].as_str().unwrap_or("purchases");
                db.set_message_category(&msg.id, cat)
                    .map_err(|e| e.to_string())?;
                logs.push(format!("Set category '{}'.", cat));
            }
            "extract_invoice" => {
                let amount = extract_currency_amount(&format!("{} {}", msg.subject, msg.body_text));
                let order_ref = extract_order_number(&format!("{} {}", msg.subject, msg.body_text));
                extracted_invoice = format!(
                    "Vendor: {} <{}> | Order: {} | Amount: {}",
                    msg.sender_name,
                    msg.sender_address,
                    order_ref.unwrap_or_else(|| "N/A".to_string()),
                    amount.unwrap_or_else(|| "N/A".to_string())
                );
                logs.push(format!("Extracted invoice: {}", extracted_invoice));
            }
            "save_attachments" => {
                let cfg: serde_json::Value =
                    serde_json::from_str(&step.config_json).unwrap_or(serde_json::Value::Null);
                let sub = cfg["subfolder"].as_str().unwrap_or("Workflows");
                let target_dir = exports_dir.join(sub);
                fs::create_dir_all(&target_dir).map_err(|e| e.to_string())?;
                let mut saved = 0usize;
                for att in &msg.attachments {
                    if let Some(ref lp) = att.local_path {
                        let p = Path::new(lp);
                        if p.is_file() {
                            let dest = target_dir.join(&att.filename);
                            if fs::copy(p, &dest).is_ok() {
                                saved += 1;
                            }
                        }
                    }
                }
                logs.push(format!(
                    "Saved {saved} attachment(s) to {}",
                    target_dir.display()
                ));
            }
            "create_purchase_record" => {
                let record_dir = exports_dir.join("PurchaseRecords");
                fs::create_dir_all(&record_dir).map_err(|e| e.to_string())?;
                let record_path = record_dir.join(format!("{}.json", msg.id));
                let rec_json = serde_json::json!({
                    "message_id": msg.id,
                    "vendor": msg.sender_name,
                    "vendor_email": msg.sender_address,
                    "subject": msg.subject,
                    "summary": extracted_invoice,
                    "timestamp": msg.timestamp,
                    "recorded_at": Utc::now().to_rfc3339(),
                });
                fs::write(
                    &record_path,
                    serde_json::to_string_pretty(&rec_json).unwrap_or_default(),
                )
                .map_err(|e| e.to_string())?;
                logs.push(format!(
                    "Created purchase record at {}",
                    record_path.display()
                ));
            }
            "create_task" => {
                let cfg: serde_json::Value =
                    serde_json::from_str(&step.config_json).unwrap_or(serde_json::Value::Null);
                let priority = cfg["priority"].as_str().unwrap_or("Medium").to_string();
                let task = TaskRecord {
                    id: format!("task_wf_{}", Uuid::new_v4().simple()),
                    list_name: "Email Follow-ups".to_string(),
                    title: format!("Follow up: {}", msg.subject),
                    notes: if extracted_invoice.is_empty() {
                        msg.snippet.clone()
                    } else {
                        extracted_invoice.clone()
                    },
                    due_date: Some(now + 86_400_000),
                    priority,
                    reminder: "None".to_string(),
                    is_completed: false,
                    subtasks_json: "[]".to_string(),
                    created_at: now,
                    updated_at: now,
                };
                db.save_task_with_message(&task, Some(&msg.id), Some(&msg.subject))
                    .map_err(|e| e.to_string())?;
                logs.push(format!("Created linked task '{}'.", task.title));
            }
            "notify_user" => {
                logs.push(format!("Notification queued for '{}'", msg.subject));
            }
            other => {
                logs.push(format!("Executed step '{}' ({})", step.label, other));
            }
        }
    }

    let rec = WorkflowExecutionRecord {
        id: exec_id,
        workflow_id: workflow.id.clone(),
        workflow_name: workflow.name.clone(),
        message_id: msg.id.clone(),
        status: "completed".to_string(),
        current_step: workflow.steps.len(),
        logs,
        retry_count: 0,
        pending_approval_step: None,
        created_at: now,
        updated_at: Utc::now().timestamp_millis(),
    };
    db.save_workflow_execution(&rec)
        .map_err(|e| e.to_string())?;
    Ok(rec)
}

fn extract_currency_amount(text: &str) -> Option<String> {
    for token in text.split_whitespace() {
        let clean = token.trim_matches(|c: char| c == ',' || c == '.' || c == ')' || c == '(');
        if (clean.starts_with('$') || clean.starts_with('€') || clean.starts_with('£'))
            && clean.chars().skip(1).any(|c| c.is_ascii_digit())
        {
            return Some(clean.to_string());
        }
    }
    None
}

fn extract_order_number(text: &str) -> Option<String> {
    let lower = text.to_lowercase();
    for marker in ["order #", "order:", "invoice #", "invoice:", "#"] {
        if let Some(pos) = lower.find(marker) {
            let rest = text[pos + marker.len()..].trim_start();
            let token: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect();
            if token.len() >= 3 && token.chars().any(|c| c.is_ascii_digit()) {
                return Some(token);
            }
        }
    }
    None
}
