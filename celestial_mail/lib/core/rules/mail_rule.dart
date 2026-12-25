import 'package:flutter/foundation.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../models/email_message.dart';
import '../repositories/mail_repository.dart';

enum RuleConditionField {
  senderAddress,
  senderDomain,
  recipientAddress,
  ccAddress,
  bccAddress,
  subjectContains,
  subjectNotContains,
  bodyContains,
  exactText,
  messageSize,
  receivedDate,
  hasAttachment,
  attachmentType,
  attachmentFilename,
  existingLabel,
  importance,
  spamStatus,
  mailingList,
  category,
  folder,
  receivingAccount,
  headerContains,
}

enum RuleConditionOperator {
  contains,
  equals,
  notEquals,
  notContains,
  startsWith,
  endsWith,
  regex,
  exact,
  gt,
  lt,
}

enum RuleActionType {
  moveToFolder,
  copyToFolder,
  applyTag,
  removeTag,
  setCategory,
  markRead,
  markUnread,
  star,
  unstar,
  markImportant,
  deleteMessage,
  archive,
  forwardTo,
  autoReply,
  stopProcessing,
}

class RuleCondition {
  final RuleConditionField field;
  final RuleConditionOperator operator;
  final String value;
  final bool caseSensitive;
  final bool negate;

  const RuleCondition({
    required this.field,
    this.operator = RuleConditionOperator.contains,
    this.value = '',
    this.caseSensitive = false,
    this.negate = false,
  });

  String get _rustField {
    switch (field) {
      case RuleConditionField.senderAddress:
        return 'sender_address';
      case RuleConditionField.senderDomain:
        return 'sender_domain';
      case RuleConditionField.recipientAddress:
        return 'recipient_address';
      case RuleConditionField.ccAddress:
        return 'cc_address';
      case RuleConditionField.bccAddress:
        return 'bcc_address';
      case RuleConditionField.subjectContains:
        return 'subject_contains';
      case RuleConditionField.subjectNotContains:
        return 'subject_not_contains';
      case RuleConditionField.bodyContains:
        return 'body_contains';
      case RuleConditionField.exactText:
        return 'exact_text';
      case RuleConditionField.messageSize:
        return 'message_size';
      case RuleConditionField.receivedDate:
        return 'received_date';
      case RuleConditionField.hasAttachment:
        return 'has_attachment';
      case RuleConditionField.attachmentType:
        return 'attachment_type';
      case RuleConditionField.attachmentFilename:
        return 'attachment_filename';
      case RuleConditionField.existingLabel:
        return 'existing_label';
      case RuleConditionField.importance:
        return 'importance';
      case RuleConditionField.spamStatus:
        return 'spam_status';
      case RuleConditionField.mailingList:
        return 'mailing_list';
      case RuleConditionField.category:
        return 'category';
      case RuleConditionField.folder:
        return 'folder';
      case RuleConditionField.receivingAccount:
        return 'receiving_account';
      case RuleConditionField.headerContains:
        return 'header_contains';
    }
  }

  String get _rustOp {
    switch (operator) {
      case RuleConditionOperator.contains:
        return 'contains';
      case RuleConditionOperator.equals:
        return 'equals';
      case RuleConditionOperator.notEquals:
        return 'not_equals';
      case RuleConditionOperator.notContains:
        return 'not_contains';
      case RuleConditionOperator.startsWith:
        return 'starts_with';
      case RuleConditionOperator.endsWith:
        return 'ends_with';
      case RuleConditionOperator.regex:
        return 'regex';
      case RuleConditionOperator.exact:
        return 'exact';
      case RuleConditionOperator.gt:
        return 'gt';
      case RuleConditionOperator.lt:
        return 'lt';
    }
  }

  Map<String, dynamic> toJson() => {
    'field': _rustField,
    'operator': _rustOp,
    'value': value,
    'case_sensitive': caseSensitive,
    'negate': negate,
  };

  factory RuleCondition.fromJson(Map<String, dynamic> json) {
    final f = (json['field'] as String? ?? 'sender_address').toLowerCase();
    final op = (json['operator'] as String? ?? 'contains').toLowerCase();
    return RuleCondition(
      field: _parseField(f),
      operator: _parseOp(op),
      value: json['value'] as String? ?? '',
      caseSensitive: json['case_sensitive'] == true,
      negate: json['negate'] == true,
    );
  }

  static RuleConditionField _parseField(String s) {
    switch (s) {
      case 'sender':
      case 'sender_address':
        return RuleConditionField.senderAddress;
      case 'sender_domain':
        return RuleConditionField.senderDomain;
      case 'recipient':
      case 'recipient_address':
        return RuleConditionField.recipientAddress;
      case 'cc_address':
        return RuleConditionField.ccAddress;
      case 'bcc_address':
        return RuleConditionField.bccAddress;
      case 'subject':
      case 'subject_contains':
        return RuleConditionField.subjectContains;
      case 'subject_not_contains':
        return RuleConditionField.subjectNotContains;
      case 'body':
      case 'body_contains':
        return RuleConditionField.bodyContains;
      case 'exact_text':
        return RuleConditionField.exactText;
      case 'message_size':
        return RuleConditionField.messageSize;
      case 'received_date':
        return RuleConditionField.receivedDate;
      case 'has_attachment':
      case 'hasAttachment':
        return RuleConditionField.hasAttachment;
      case 'attachment_type':
        return RuleConditionField.attachmentType;
      case 'attachment_filename':
        return RuleConditionField.attachmentFilename;
      case 'existing_label':
      case 'has_tag':
        return RuleConditionField.existingLabel;
      case 'importance':
        return RuleConditionField.importance;
      case 'spam_status':
        return RuleConditionField.spamStatus;
      case 'mailing_list':
        return RuleConditionField.mailingList;
      case 'category':
        return RuleConditionField.category;
      case 'folder':
        return RuleConditionField.folder;
      case 'receiving_account':
      case 'account_identity':
        return RuleConditionField.receivingAccount;
      case 'header_contains':
        return RuleConditionField.headerContains;
      default:
        return RuleConditionField.senderAddress;
    }
  }

  static RuleConditionOperator _parseOp(String s) {
    switch (s) {
      case 'equals':
        return RuleConditionOperator.equals;
      case 'not_equals':
        return RuleConditionOperator.notEquals;
      case 'not_contains':
        return RuleConditionOperator.notContains;
      case 'starts_with':
        return RuleConditionOperator.startsWith;
      case 'ends_with':
        return RuleConditionOperator.endsWith;
      case 'regex':
        return RuleConditionOperator.regex;
      case 'exact':
        return RuleConditionOperator.exact;
      case 'gt':
        return RuleConditionOperator.gt;
      case 'lt':
        return RuleConditionOperator.lt;
      default:
        return RuleConditionOperator.contains;
    }
  }
}

class RuleAction {
  final RuleActionType type;
  final String value;

  const RuleAction({required this.type, this.value = ''});

  String get _rustType {
    switch (type) {
      case RuleActionType.moveToFolder:
        return 'move_to_folder';
      case RuleActionType.copyToFolder:
        return 'copy_to_folder';
      case RuleActionType.applyTag:
        return 'apply_tag';
      case RuleActionType.removeTag:
        return 'remove_tag';
      case RuleActionType.setCategory:
        return 'set_category';
      case RuleActionType.markRead:
        return 'mark_read';
      case RuleActionType.markUnread:
        return 'mark_unread';
      case RuleActionType.star:
        return 'star';
      case RuleActionType.unstar:
        return 'unstar';
      case RuleActionType.markImportant:
        return 'mark_important';
      case RuleActionType.deleteMessage:
        return 'delete';
      case RuleActionType.archive:
        return 'archive';
      case RuleActionType.forwardTo:
        return 'forward_to';
      case RuleActionType.autoReply:
        return 'auto_reply';
      case RuleActionType.stopProcessing:
        return 'stop_processing';
    }
  }

  Map<String, dynamic> toJson() => {'type': _rustType, 'value': value};

  factory RuleAction.fromJson(Map<String, dynamic> json) {
    final t = (json['type'] as String? ?? 'move_to_folder').toLowerCase();
    return RuleAction(
      type: _parseType(t),
      value: json['value'] as String? ?? '',
    );
  }

  static RuleActionType _parseType(String s) {
    switch (s) {
      case 'move_to_folder':
      case 'moveToFolder':
        return RuleActionType.moveToFolder;
      case 'copy_to_folder':
        return RuleActionType.copyToFolder;
      case 'apply_tag':
        return RuleActionType.applyTag;
      case 'remove_tag':
        return RuleActionType.removeTag;
      case 'set_category':
        return RuleActionType.setCategory;
      case 'auto_reply':
        return RuleActionType.autoReply;
      case 'mark_read':
      case 'markRead':
        return RuleActionType.markRead;
      case 'mark_unread':
        return RuleActionType.markUnread;
      case 'star':
        return RuleActionType.star;
      case 'unstar':
        return RuleActionType.unstar;
      case 'mark_important':
        return RuleActionType.markImportant;
      case 'delete':
      case 'deleteMessage':
        return RuleActionType.deleteMessage;
      case 'archive':
        return RuleActionType.archive;
      case 'forward_to':
        return RuleActionType.forwardTo;
      case 'stop_processing':
        return RuleActionType.stopProcessing;
      default:
        return RuleActionType.moveToFolder;
    }
  }
}

/// Nested condition group (`all` = AND, `any` = OR, `none` = NOT).
class RuleConditionGroup {
  final String matchMode; // 'all' | 'any' | 'none'
  final List<RuleCondition> conditions;

  const RuleConditionGroup({
    this.matchMode = 'any',
    this.conditions = const [],
  });

  RuleConditionGroup copyWith({
    String? matchMode,
    List<RuleCondition>? conditions,
  }) {
    return RuleConditionGroup(
      matchMode: matchMode ?? this.matchMode,
      conditions: conditions ?? this.conditions,
    );
  }

  Map<String, dynamic> toJson() => {
    'match_mode': matchMode,
    'conditions': conditions.map((c) => c.toJson()).toList(),
  };

  factory RuleConditionGroup.fromJson(Map<String, dynamic> json) {
    final condList = json['conditions'] as List<dynamic>? ?? const [];
    return RuleConditionGroup(
      matchMode: (json['match_mode'] as String? ?? 'all').toLowerCase(),
      conditions: condList
          .map((e) => RuleCondition.fromJson(e as Map<String, dynamic>))
          .toList(),
    );
  }
}

class MailRule {
  final String id;
  final String name;
  final bool enabled;
  final int priority;
  final bool matchAll; // true = AND, false = OR
  final String matchMode; // 'all' (AND) | 'any' (OR) | 'none' (NOT)
  final List<RuleCondition> conditions;
  final List<RuleConditionGroup> conditionGroups;
  final List<RuleAction> actions;
  final bool stopProcessing;
  final int createdAt;
  final int updatedAt;

  const MailRule({
    required this.id,
    required this.name,
    this.enabled = true,
    this.priority = 0,
    this.matchAll = true,
    String? matchMode,
    required this.conditions,
    this.conditionGroups = const [],
    required this.actions,
    this.stopProcessing = false,
    this.createdAt = 0,
    this.updatedAt = 0,
  }) : matchMode = matchMode ?? (matchAll ? 'all' : 'any');

  // Convenience getters for single-condition/action summaries
  RuleConditionField get primaryField => conditions.isNotEmpty
      ? conditions.first.field
      : (conditionGroups.isNotEmpty && conditionGroups.first.conditions.isNotEmpty
            ? conditionGroups.first.conditions.first.field
            : RuleConditionField.senderAddress);
  String get primaryValue => conditions.isNotEmpty
      ? conditions.first.value
      : (conditionGroups.isNotEmpty && conditionGroups.first.conditions.isNotEmpty
            ? conditionGroups.first.conditions.first.value
            : '');
  RuleActionType get primaryAction =>
      actions.isNotEmpty ? actions.first.type : RuleActionType.moveToFolder;
  String? get primaryTarget => actions.isNotEmpty ? actions.first.value : null;

  MailRule copyWith({
    String? id,
    String? name,
    bool? enabled,
    int? priority,
    bool? matchAll,
    String? matchMode,
    List<RuleCondition>? conditions,
    List<RuleConditionGroup>? conditionGroups,
    List<RuleAction>? actions,
    bool? stopProcessing,
  }) {
    final effectiveMode =
        matchMode ??
        (matchAll != null ? (matchAll ? 'all' : 'any') : this.matchMode);
    final effectiveAll = matchAll ?? (effectiveMode != 'any');
    return MailRule(
      id: id ?? this.id,
      name: name ?? this.name,
      enabled: enabled ?? this.enabled,
      priority: priority ?? this.priority,
      matchAll: effectiveAll,
      matchMode: effectiveMode,
      conditions: conditions ?? this.conditions,
      conditionGroups: conditionGroups ?? this.conditionGroups,
      actions: actions ?? this.actions,
      stopProcessing: stopProcessing ?? this.stopProcessing,
      createdAt: createdAt,
      updatedAt: updatedAt,
    );
  }

  Map<String, dynamic> toJson() => {
    'id': id,
    'name': name,
    'enabled': enabled,
    'priority': priority,
    'match_mode': matchMode,
    'conditions': conditions.map((c) => c.toJson()).toList(),
    'condition_groups': conditionGroups.map((g) => g.toJson()).toList(),
    'actions': actions.map((a) => a.toJson()).toList(),
    'stop_processing': stopProcessing,
    'created_at': createdAt,
    'updated_at': updatedAt,
  };

  factory MailRule.fromJson(Map<String, dynamic> json) {
    final condList = json['conditions'] as List<dynamic>?;
    final groupList = json['condition_groups'] as List<dynamic>?;
    final actList = json['actions'] as List<dynamic>?;
    final rawMode = (json['match_mode'] as String? ?? 'all').toLowerCase();
    return MailRule(
      id: json['id'] as String,
      name: json['name'] as String? ?? 'Rule',
      enabled: json['enabled'] != false,
      priority: json['priority'] as int? ?? 0,
      matchAll: rawMode != 'any',
      matchMode: rawMode,
      conditions: condList != null
          ? condList
                .map((e) => RuleCondition.fromJson(e as Map<String, dynamic>))
                .toList()
          : [
              RuleCondition(
                field: RuleCondition._parseField(
                  json['field'] as String? ?? 'sender_address',
                ),
                value: json['containsText'] as String? ?? '',
              ),
            ],
      conditionGroups: groupList != null
          ? groupList
                .map(
                  (e) => RuleConditionGroup.fromJson(e as Map<String, dynamic>),
                )
                .toList()
          : const [],
      actions: actList != null
          ? actList
                .map((e) => RuleAction.fromJson(e as Map<String, dynamic>))
                .toList()
          : [
              RuleAction(
                type: RuleAction._parseType(
                  json['action'] as String? ?? 'move_to_folder',
                ),
                value: json['targetFolderId'] as String? ?? '',
              ),
            ],
      stopProcessing: json['stop_processing'] == true,
      createdAt: json['created_at'] as int? ?? 0,
      updatedAt: json['updated_at'] as int? ?? 0,
    );
  }
}

class RuleApplySummary {
  final int evaluated;
  final int matched;
  final int actionsApplied;
  final List<String> errors;
  final List<String> notes;

  const RuleApplySummary({
    required this.evaluated,
    required this.matched,
    required this.actionsApplied,
    this.errors = const [],
    this.notes = const [],
  });
}

final rulesProvider = NotifierProvider<RulesNotifier, List<MailRule>>(
  RulesNotifier.new,
);

class RulesNotifier extends Notifier<List<MailRule>> {
  @override
  List<MailRule> build() {
    Future.microtask(() => load());
    return const [];
  }

  Future<void> load() async {
    try {
      final raw = await ref.read(mailRepositoryProvider).getMailRules();
      state = raw.map(MailRule.fromJson).toList();
    } catch (error) {
      debugPrint('[RulesNotifier] Failed to load mail rules: $error');
    }
  }

  Future<void> saveRule(MailRule rule) async {
    final idx = state.indexWhere((r) => r.id == rule.id);
    final updated = List<MailRule>.from(state);
    final toSave = idx >= 0
        ? rule
        : (rule.priority > 0 ? rule : rule.copyWith(priority: updated.length));
    // Validate & persist on Rust backend before updating local state so invalid rules report clear errors
    await ref.read(mailRepositoryProvider).saveMailRule(toSave.toJson());
    if (idx >= 0) {
      updated[idx] = toSave;
    } else {
      updated.add(toSave);
    }
    updated.sort((a, b) => a.priority.compareTo(b.priority));
    state = updated;
  }

  Future<MailRule> duplicateRule(MailRule source) async {
    final now = DateTime.now().millisecondsSinceEpoch;
    final idx = state.indexWhere((r) => r.id == source.id);
    final insertAt = idx >= 0 ? idx + 1 : state.length;
    final cloned = MailRule(
      id: 'rule_$now',
      name: '${source.name} (Copy)',
      enabled: source.enabled,
      priority: insertAt,
      matchAll: source.matchAll,
      matchMode: source.matchMode,
      conditions: List<RuleCondition>.from(source.conditions),
      conditionGroups: source.conditionGroups
          .map(
            (g) => g.copyWith(
              conditions: List<RuleCondition>.from(g.conditions),
            ),
          )
          .toList(),
      actions: List<RuleAction>.from(source.actions),
      stopProcessing: source.stopProcessing,
      createdAt: now,
      updatedAt: now,
    );
    await ref.read(mailRepositoryProvider).saveMailRule(cloned.toJson());
    final updated = List<MailRule>.from(state)..insert(insertAt, cloned);
    final reindexed = [
      for (int i = 0; i < updated.length; i++) updated[i].copyWith(priority: i),
    ];
    state = reindexed;
    await ref
        .read(mailRepositoryProvider)
        .reorderMailRules(reindexed.map((r) => r.id).toList());
    return cloned;
  }

  Future<void> deleteRule(String id) async {
    state = state.where((r) => r.id != id).toList();
    await ref.read(mailRepositoryProvider).deleteMailRule(id);
  }

  Future<void> moveRule(int oldIndex, int newIndex) async {
    if (oldIndex < 0 ||
        oldIndex >= state.length ||
        newIndex < 0 ||
        newIndex >= state.length ||
        oldIndex == newIndex) {
      return;
    }
    final updated = List<MailRule>.from(state);
    final item = updated.removeAt(oldIndex);
    updated.insert(newIndex, item);
    final reindexed = [
      for (int i = 0; i < updated.length; i++) updated[i].copyWith(priority: i),
    ];
    state = reindexed;
    await ref
        .read(mailRepositoryProvider)
        .reorderMailRules(reindexed.map((r) => r.id).toList());
  }

  Future<RuleApplySummary> applyRules({
    required String scope,
    String? folderId,
    String? accountId,
    List<String> messageIds = const [],
  }) async {
    final raw = await ref
        .read(mailRepositoryProvider)
        .applyMailRules(
          scope: scope,
          folderId: folderId,
          accountId: accountId,
          messageIds: messageIds,
        );
    return RuleApplySummary(
      evaluated: raw['evaluated'] as int? ?? 0,
      matched: raw['matched'] as int? ?? 0,
      actionsApplied: raw['actions_applied'] as int? ?? 0,
      errors: (raw['errors'] as List<dynamic>? ?? []).cast<String>(),
      notes: (raw['notes'] as List<dynamic>? ?? []).cast<String>(),
    );
  }

  Future<int> applyToMessages(
    List<EmailMessage> messages,
    dynamic mailNotifier,
  ) async {
    if (messages.isEmpty) return 0;
    final res = await applyRules(
      scope: 'selected',
      messageIds: messages.map((m) => m.id).toList(),
    );
    return res.matched;
  }
}
