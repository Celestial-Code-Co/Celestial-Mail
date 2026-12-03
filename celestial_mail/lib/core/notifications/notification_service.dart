import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:local_notifier/local_notifier.dart';

import '../models/email_message.dart';

class NotificationPreferences {
  final bool enabled;
  final bool soundEnabled;
  final bool showPreview;
  final bool dndEnabled;
  final String dndStart; // HH:mm
  final String dndEnd; // HH:mm
  final Set<String> disabledAccountIds;
  final Set<String> disabledFolderIds;

  const NotificationPreferences({
    this.enabled = true,
    this.soundEnabled = true,
    this.showPreview = true,
    this.dndEnabled = false,
    this.dndStart = '22:00',
    this.dndEnd = '07:00',
    this.disabledAccountIds = const {},
    this.disabledFolderIds = const {},
  });

  factory NotificationPreferences.fromSettingsMap(
    Map<String, String> settings,
  ) {
    Set<String> parseSet(String? raw) {
      if (raw == null || raw.trim().isEmpty) return const {};
      try {
        final decoded = jsonDecode(raw) as List<dynamic>;
        return decoded.map((e) => e.toString()).toSet();
      } catch (_) {
        return const {};
      }
    }

    return NotificationPreferences(
      enabled: settings['notify_new_mail'] != 'false',
      soundEnabled: settings['notify_sound'] != 'false',
      showPreview: settings['notify_show_preview'] != 'false',
      dndEnabled: settings['notify_dnd_enabled'] == 'true',
      dndStart: settings['notify_dnd_start'] ?? '22:00',
      dndEnd: settings['notify_dnd_end'] ?? '07:00',
      disabledAccountIds: parseSet(settings['notify_disabled_accounts']),
      disabledFolderIds: parseSet(settings['notify_disabled_folders']),
    );
  }

  static int? _parseMinutes(String hhmm) {
    final parts = hhmm.trim().split(':');
    if (parts.length != 2) return null;
    final h = int.tryParse(parts[0]);
    final m = int.tryParse(parts[1]);
    if (h == null || m == null || h < 0 || h > 23 || m < 0 || m > 59)
      return null;
    return h * 60 + m;
  }

  bool isWithinDnd(DateTime now) {
    if (!dndEnabled) return false;
    final startMin = _parseMinutes(dndStart);
    final endMin = _parseMinutes(dndEnd);
    if (startMin == null || endMin == null) return false;
    final curMin = now.hour * 60 + now.minute;
    if (startMin == endMin) return true;
    if (startMin < endMin) {
      return curMin >= startMin && curMin < endMin;
    }
    // Overnight window (e.g. 22:00 -> 07:00)
    return curMin >= startMin || curMin < endMin;
  }

  bool shouldNotifyFor(EmailMessage msg, DateTime now) {
    if (!enabled) return false;
    if (msg.isRead) return false;
    if (disabledAccountIds.contains(msg.accountId)) return false;
    if (disabledFolderIds.contains(msg.folderId)) return false;
    if (isWithinDnd(now)) return false;
    return true;
  }
}

class NotificationService {
  static final NotificationService instance = NotificationService._();
  NotificationService._();

  bool _initialized = false;
  Future<void>? _initialization;
  void Function(String messageId)? onNotificationClick;

  Future<void> initialize() {
    WidgetsFlutterBinding.ensureInitialized();
    if (_initialized) return Future<void>.value();
    return _initialization ??= _initialize();
  }

  Future<void> _initialize() async {
    try {
      await localNotifier.setup(
        appName: 'CELESTIAL Mail',
        shortcutPolicy: ShortcutPolicy.requireCreate,
      );
      _initialized = true;
    } catch (_) {
      _initialization = null;
      rethrow;
    }
  }

  Future<void> showNewMailNotification(
    EmailMessage msg,
    NotificationPreferences prefs,
  ) async {
    if (!prefs.shouldNotifyFor(msg, DateTime.now())) return;
    try {
      await initialize();
    } catch (error) {
      debugPrint('[NotificationService] setup failed: $error');
      return;
    }

    final sender = msg.senderName.trim().isNotEmpty
        ? msg.senderName.trim()
        : (msg.senderAddress.trim().isNotEmpty
              ? msg.senderAddress.trim()
              : 'New Mail');
    final subject = msg.subject.trim().isNotEmpty
        ? msg.subject.trim()
        : '(No subject)';
    final preview = prefs.showPreview
        ? (msg.snippet.trim().isNotEmpty
              ? msg.snippet.trim()
              : msg.bodyText.trim())
        : 'New message received';

    try {
      final notification = LocalNotification(
        identifier: msg.id,
        title: sender,
        subtitle: subject,
        body: preview.length > 160 ? '${preview.substring(0, 160)}…' : preview,
        silent: !prefs.soundEnabled,
      );
      notification.onClick = () {
        onNotificationClick?.call(msg.id);
      };
      await notification.show();
    } catch (e) {
      debugPrint('[NotificationService] show failed: $e');
    }
  }
}
