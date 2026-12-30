import 'dart:convert';
import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import '../../features/mail/mail_provider.dart';

enum ShortcutActionId {
  newMail,
  reply,
  replyAll,
  forward,
  deleteMessage,
  archiveMessage,
  search,
  sendReceive,
  nextMessage,
  previousMessage,
  toggleRead,
  toggleStar,
}

class ShortcutDefinition {
  final ShortcutActionId id;
  final String label;
  final String description;
  final SingleActivator defaultActivator;

  const ShortcutDefinition({
    required this.id,
    required this.label,
    required this.description,
    required this.defaultActivator,
  });
}

const List<ShortcutDefinition> kDefaultShortcuts = [
  ShortcutDefinition(
    id: ShortcutActionId.newMail,
    label: 'New message',
    description: 'Open Compose to write a new email',
    defaultActivator: SingleActivator(LogicalKeyboardKey.keyN, control: true),
  ),
  ShortcutDefinition(
    id: ShortcutActionId.reply,
    label: 'Reply',
    description: 'Reply to the selected message',
    defaultActivator: SingleActivator(LogicalKeyboardKey.keyR, control: true),
  ),
  ShortcutDefinition(
    id: ShortcutActionId.replyAll,
    label: 'Reply all',
    description: 'Reply to all recipients on the selected message',
    defaultActivator: SingleActivator(LogicalKeyboardKey.keyR, control: true, shift: true),
  ),
  ShortcutDefinition(
    id: ShortcutActionId.forward,
    label: 'Forward',
    description: 'Forward the selected message',
    defaultActivator: SingleActivator(LogicalKeyboardKey.keyF, control: true),
  ),
  ShortcutDefinition(
    id: ShortcutActionId.deleteMessage,
    label: 'Delete message',
    description: 'Move selected message to Trash / Delete',
    defaultActivator: SingleActivator(LogicalKeyboardKey.delete),
  ),
  ShortcutDefinition(
    id: ShortcutActionId.archiveMessage,
    label: 'Archive message',
    description: 'Archive the selected message',
    defaultActivator: SingleActivator(LogicalKeyboardKey.keyA, control: true, shift: true),
  ),
  ShortcutDefinition(
    id: ShortcutActionId.search,
    label: 'Focus search',
    description: 'Focus global mail search bar',
    defaultActivator: SingleActivator(LogicalKeyboardKey.keyK, control: true),
  ),
  ShortcutDefinition(
    id: ShortcutActionId.sendReceive,
    label: 'Send / Receive',
    description: 'Check mail and run Send & Receive sync',
    defaultActivator: SingleActivator(LogicalKeyboardKey.f9),
  ),
  ShortcutDefinition(
    id: ShortcutActionId.nextMessage,
    label: 'Next message',
    description: 'Select the next message in the list',
    defaultActivator: SingleActivator(LogicalKeyboardKey.arrowDown),
  ),
  ShortcutDefinition(
    id: ShortcutActionId.previousMessage,
    label: 'Previous message',
    description: 'Select the previous message in the list',
    defaultActivator: SingleActivator(LogicalKeyboardKey.arrowUp),
  ),
  ShortcutDefinition(
    id: ShortcutActionId.toggleRead,
    label: 'Toggle read / unread',
    description: 'Mark the selected message read or unread',
    defaultActivator: SingleActivator(LogicalKeyboardKey.keyQ, control: true),
  ),
  ShortcutDefinition(
    id: ShortcutActionId.toggleStar,
    label: 'Star / Flag message',
    description: 'Toggle star/flag on the selected message',
    defaultActivator: SingleActivator(LogicalKeyboardKey.keyG, control: true, shift: true),
  ),
];

class ShortcutCodec {
  static String serialize(SingleActivator act) {
    return jsonEncode({
      'keyId': act.trigger.keyId,
      'ctrl': act.control,
      'shift': act.shift,
      'alt': act.alt,
      'meta': act.meta,
    });
  }

  static SingleActivator? deserialize(String raw) {
    try {
      final map = jsonDecode(raw) as Map<String, dynamic>;
      final keyId = map['keyId'] as int?;
      if (keyId == null) return null;
      return SingleActivator(
        LogicalKeyboardKey(keyId),
        control: map['ctrl'] == true,
        shift: map['shift'] == true,
        alt: map['alt'] == true,
        meta: map['meta'] == true,
      );
    } catch (_) {
      return null;
    }
  }

  static String format(SingleActivator act) {
    final parts = <String>[
      if (act.control) 'Ctrl',
      if (act.alt) 'Alt',
      if (act.shift) 'Shift',
      if (act.meta) 'Meta',
      _keyLabel(act.trigger),
    ];
    return parts.join(' + ');
  }

  static String signature(SingleActivator act) {
    return '${act.control}|${act.alt}|${act.shift}|${act.meta}|${act.trigger.keyId}';
  }

  static String _keyLabel(LogicalKeyboardKey key) {
    if (key == LogicalKeyboardKey.delete) return 'Delete';
    if (key == LogicalKeyboardKey.arrowDown) return 'Down';
    if (key == LogicalKeyboardKey.arrowUp) return 'Up';
    if (key == LogicalKeyboardKey.arrowLeft) return 'Left';
    if (key == LogicalKeyboardKey.arrowRight) return 'Right';
    if (key == LogicalKeyboardKey.enter) return 'Enter';
    if (key == LogicalKeyboardKey.escape) return 'Esc';
    if (key == LogicalKeyboardKey.space) return 'Space';
    if (key == LogicalKeyboardKey.tab) return 'Tab';
    final label = key.keyLabel;
    if (label.isEmpty) return 'Key(${key.keyId})';
    return label.length == 1 ? label.toUpperCase() : label;
  }
}

class ShortcutState {
  final Map<ShortcutActionId, SingleActivator> bindings;
  final bool isLoaded;

  const ShortcutState({
    required this.bindings,
    this.isLoaded = false,
  });

  Map<ShortcutActionId, List<ShortcutActionId>> findConflicts() {
    final bySig = <String, List<ShortcutActionId>>{};
    for (final entry in bindings.entries) {
      final sig = ShortcutCodec.signature(entry.value);
      bySig.putIfAbsent(sig, () => []).add(entry.key);
    }
    final conflicts = <ShortcutActionId, List<ShortcutActionId>>{};
    for (final group in bySig.values) {
      if (group.length > 1) {
        for (final id in group) {
          conflicts[id] = group.where((other) => other != id).toList();
        }
      }
    }
    return conflicts;
  }
}

final shortcutProvider = NotifierProvider<ShortcutNotifier, ShortcutState>(ShortcutNotifier.new);

class ShortcutNotifier extends Notifier<ShortcutState> {
  static const String _settingKey = 'keyboard_shortcuts';

  @override
  ShortcutState build() {
    final defaults = {for (final d in kDefaultShortcuts) d.id: d.defaultActivator};
    Future.microtask(() => load());
    return ShortcutState(bindings: defaults);
  }

  Future<void> load() async {
    try {
      final settings = await ref.read(mailRepositoryProvider).getSettings();
      final raw = settings[_settingKey];
      final map = {for (final d in kDefaultShortcuts) d.id: d.defaultActivator};
      if (raw != null && raw.trim().isNotEmpty) {
        final decoded = jsonDecode(raw) as Map<String, dynamic>;
        for (final entry in decoded.entries) {
          final id = ShortcutActionId.values.where((v) => v.name == entry.key).firstOrNull;
          if (id != null && entry.value is String) {
            final act = ShortcutCodec.deserialize(entry.value as String);
            if (act != null) map[id] = act;
          }
        }
      }
      state = ShortcutState(bindings: map, isLoaded: true);
    } catch (_) {
      state = ShortcutState(bindings: state.bindings, isLoaded: true);
    }
  }

  Future<void> rebind(ShortcutActionId id, SingleActivator activator) async {
    final updated = Map<ShortcutActionId, SingleActivator>.from(state.bindings);
    updated[id] = activator;
    state = ShortcutState(bindings: updated, isLoaded: true);
    await _persist(updated);
  }

  Future<void> resetOne(ShortcutActionId id) async {
    final def = kDefaultShortcuts.firstWhere((d) => d.id == id);
    await rebind(id, def.defaultActivator);
  }

  Future<void> resetAll() async {
    final defaults = {for (final d in kDefaultShortcuts) d.id: d.defaultActivator};
    state = ShortcutState(bindings: defaults, isLoaded: true);
    await ref.read(mailRepositoryProvider).setSetting(_settingKey, '{}');
  }

  Future<void> _persist(Map<ShortcutActionId, SingleActivator> bindings) async {
    final encoded = jsonEncode({
      for (final e in bindings.entries) e.key.name: ShortcutCodec.serialize(e.value),
    });
    await ref.read(mailRepositoryProvider).setSetting(_settingKey, encoded);
  }
}

// ---------------------------------------------------------------------------
// Flutter Intents for Main Window Actions
// ---------------------------------------------------------------------------

class NewMailIntent extends Intent {
  const NewMailIntent();
}

class ReplyIntent extends Intent {
  const ReplyIntent();
}

class ReplyAllIntent extends Intent {
  const ReplyAllIntent();
}

class ForwardIntent extends Intent {
  const ForwardIntent();
}

class DeleteMessageIntent extends Intent {
  const DeleteMessageIntent();
}

class ArchiveMessageIntent extends Intent {
  const ArchiveMessageIntent();
}

class FocusSearchIntent extends Intent {
  const FocusSearchIntent();
}

class SendReceiveIntent extends Intent {
  const SendReceiveIntent();
}

class NextMessageIntent extends Intent {
  const NextMessageIntent();
}

class PreviousMessageIntent extends Intent {
  const PreviousMessageIntent();
}

class ToggleReadIntent extends Intent {
  const ToggleReadIntent();
}

class ToggleStarIntent extends Intent {
  const ToggleStarIntent();
}
