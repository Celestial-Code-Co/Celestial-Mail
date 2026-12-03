import 'dart:convert';
import 'package:http/http.dart' as http;
import '../models/calendar_event.dart';
import '../models/email_account.dart';
import '../rust/native_mail_service.dart';

class CalendarSyncConflict {
  final String localEventId;
  final String remoteId;
  final String accountId;
  final CalendarEvent localEvent;
  final CalendarEvent serverEvent;
  final String serverEtag;

  const CalendarSyncConflict({
    required this.localEventId,
    required this.remoteId,
    required this.accountId,
    required this.localEvent,
    required this.serverEvent,
    required this.serverEtag,
  });
}

class CalendarSyncReport {
  final int pulled;
  final int pushed;
  final int deleted;
  final List<CalendarSyncConflict> conflicts;
  final List<String> errors;

  const CalendarSyncReport({
    this.pulled = 0,
    this.pushed = 0,
    this.deleted = 0,
    this.conflicts = const [],
    this.errors = const [],
  });
}

/// Two-way incremental calendar sync for:
/// - Google Calendar API (syncToken)
/// - Microsoft Graph Calendar API (delta query)
/// - iCloud CalDAV (PROPFIND / REPORT / PUT with If-Match / DELETE)
class CalendarSyncService {
  static final CalendarSyncService instance = CalendarSyncService._();
  CalendarSyncService._();

  static const String _metaSettingKey = 'cal_event_sync_meta';
  static const String _pendingDeletesKey = 'cal_pending_deletes';

  Future<Map<String, dynamic>> _loadSyncMeta(Map<String, String> settings) async {
    final raw = settings[_metaSettingKey];
    if (raw == null || raw.trim().isEmpty) return {};
    try {
      return Map<String, dynamic>.from(jsonDecode(raw) as Map);
    } catch (_) {
      return {};
    }
  }

  Future<void> _saveSyncMeta(Map<String, dynamic> meta) async {
    await NativeMailService.instance.setSetting(_metaSettingKey, jsonEncode(meta));
  }

  Future<List<Map<String, dynamic>>> _loadPendingDeletes(Map<String, String> settings) async {
    final raw = settings[_pendingDeletesKey];
    if (raw == null || raw.trim().isEmpty) return [];
    try {
      return (jsonDecode(raw) as List).cast<Map<String, dynamic>>();
    } catch (_) {
      return [];
    }
  }

  Future<void> _savePendingDeletes(List<Map<String, dynamic>> list) async {
    await NativeMailService.instance.setSetting(_pendingDeletesKey, jsonEncode(list));
  }

  String calendarIdForAccount(EmailAccount acc) => 'cal_sync_${acc.id}';

  Future<CalendarSyncReport> syncAccount(EmailAccount acc) async {
    final native = NativeMailService.instance;
    final settings = await native.getSettings();
    final meta = await _loadSyncMeta(settings);
    final pendingDeletes = await _loadPendingDeletes(settings);

    final calId = calendarIdForAccount(acc);
    await native.saveCalendar(
      id: calId,
      accountId: acc.id,
      name: '${acc.displayName} (${acc.providerLabel})',
      color: acc.providerType == ProviderType.gmail
          ? '#38BDF8'
          : (acc.providerType == ProviderType.icloud ? '#A855F7' : '#3B82F6'),
      isVisible: true,
    );

    final token = await native.getAccountAccessCredential(acc.id);

    if (acc.providerType == ProviderType.gmail && acc.authMode == AuthMode.oauth2) {
      return _syncGoogle(acc, calId, token, settings, meta, pendingDeletes);
    } else if ((acc.providerType == ProviderType.outlook ||
            acc.providerType == ProviderType.microsoft365) &&
        acc.authMode == AuthMode.oauth2) {
      return _syncMicrosoftGraph(acc, calId, token, settings, meta, pendingDeletes);
    } else if (acc.providerType == ProviderType.icloud) {
      return _syncICloudCalDav(acc, calId, token, settings, meta, pendingDeletes);
    }

    return const CalendarSyncReport();
  }

  /// Pushes a single local create/update to the remote server immediately if the calendar is synced.
  Future<void> pushLocalUpsert(EmailAccount acc, CalendarEvent event) async {
    final native = NativeMailService.instance;
    final settings = await native.getSettings();
    final meta = await _loadSyncMeta(settings);
    final token = await native.getAccountAccessCredential(acc.id);
    final entry = meta[event.id] as Map<String, dynamic>?;
    final remoteId = entry?['remoteId'] as String?;
    final etag = entry?['etag'] as String?;

    if (acc.providerType == ProviderType.gmail && acc.authMode == AuthMode.oauth2) {
      final body = jsonEncode({
        'summary': event.title,
        'description': event.description,
        'location': event.location,
        'start': event.isAllDay
            ? {'date': _isoDate(event.startTime)}
            : {'dateTime': event.startTime.toUtc().toIso8601String()},
        'end': event.isAllDay
            ? {'date': _isoDate(event.endTime)}
            : {'dateTime': event.endTime.toUtc().toIso8601String()},
      });
      final headers = {
        'Authorization': 'Bearer $token',
        'Content-Type': 'application/json',
        if (etag != null && remoteId != null) 'If-Match': etag,
      };
      final uri = remoteId == null
          ? Uri.parse('https://www.googleapis.com/calendar/v3/calendars/primary/events')
          : Uri.parse('https://www.googleapis.com/calendar/v3/calendars/primary/events/$remoteId');
      final res = remoteId == null
          ? await http.post(uri, headers: headers, body: body)
          : await http.put(uri, headers: headers, body: body);
      if (res.statusCode == 409 || res.statusCode == 412) {
        throw Exception('Calendar conflict on "${event.title}": server has a newer version.');
      }
      if (res.statusCode >= 200 && res.statusCode < 300) {
        final decoded = jsonDecode(res.body) as Map<String, dynamic>;
        meta[event.id] = {
          'remoteId': decoded['id'],
          'etag': decoded['etag'],
          'accountId': acc.id,
          'updatedAt': DateTime.now().millisecondsSinceEpoch,
        };
        await _saveSyncMeta(meta);
      } else {
        throw Exception('Google Calendar push failed (${res.statusCode}): ${res.body}');
      }
    } else if ((acc.providerType == ProviderType.outlook ||
            acc.providerType == ProviderType.microsoft365) &&
        acc.authMode == AuthMode.oauth2) {
      final body = jsonEncode({
        'subject': event.title,
        'body': {'contentType': 'text', 'content': event.description},
        'location': {'displayName': event.location},
        'isAllDay': event.isAllDay,
        'start': {'dateTime': event.startTime.toUtc().toIso8601String(), 'timeZone': 'UTC'},
        'end': {'dateTime': event.endTime.toUtc().toIso8601String(), 'timeZone': 'UTC'},
      });
      final headers = {
        'Authorization': 'Bearer $token',
        'Content-Type': 'application/json',
      };
      final uri = remoteId == null
          ? Uri.parse('https://graph.microsoft.com/v1.0/me/events')
          : Uri.parse('https://graph.microsoft.com/v1.0/me/events/$remoteId');
      final res = remoteId == null
          ? await http.post(uri, headers: headers, body: body)
          : await http.patch(uri, headers: headers, body: body);
      if (res.statusCode >= 200 && res.statusCode < 300) {
        final decoded = jsonDecode(res.body) as Map<String, dynamic>;
        meta[event.id] = {
          'remoteId': decoded['id'],
          'etag': decoded['@odata.etag'],
          'accountId': acc.id,
          'updatedAt': DateTime.now().millisecondsSinceEpoch,
        };
        await _saveSyncMeta(meta);
      } else {
        throw Exception('Microsoft Graph push failed (${res.statusCode}): ${res.body}');
      }
    } else if (acc.providerType == ProviderType.icloud) {
      final calUrl = settings['cal_icloud_url.${acc.id}'];
      if (calUrl == null || calUrl.isEmpty) {
        throw Exception('Run iCloud Calendar sync first to discover your CalDAV calendar URL.');
      }
      final uid = remoteId ?? event.id;
      final eventUrl = calUrl.endsWith('/') ? '$calUrl$uid.ics' : '$calUrl/$uid.ics';
      final basicAuth = 'Basic ${base64Encode(utf8.encode('${acc.emailAddress}:$token'))}';
      final ics = _buildIcsEvent(uid, event);
      final res = await http.put(
        Uri.parse(eventUrl),
        headers: {
          'Authorization': basicAuth,
          'Content-Type': 'text/calendar; charset=utf-8',
          if (etag != null && remoteId != null) 'If-Match': etag,
        },
        body: ics,
      );
      if (res.statusCode == 412) {
        throw Exception('iCloud CalDAV conflict on "${event.title}": server has a newer version.');
      }
      if (res.statusCode >= 200 && res.statusCode < 300) {
        meta[event.id] = {
          'remoteId': uid,
          'etag': res.headers['etag'],
          'accountId': acc.id,
          'updatedAt': DateTime.now().millisecondsSinceEpoch,
        };
        await _saveSyncMeta(meta);
      } else {
        throw Exception('iCloud CalDAV PUT failed (${res.statusCode})');
      }
    }
  }

  /// Records/pushes a local event deletion to the remote server.
  Future<void> pushLocalDelete(EmailAccount acc, String localEventId) async {
    final native = NativeMailService.instance;
    final settings = await native.getSettings();
    final meta = await _loadSyncMeta(settings);
    final entry = meta[localEventId] as Map<String, dynamic>?;
    final remoteId = entry?['remoteId'] as String?;
    if (remoteId == null) return;

    try {
      final token = await native.getAccountAccessCredential(acc.id);
      if (acc.providerType == ProviderType.gmail) {
        await http.delete(
          Uri.parse('https://www.googleapis.com/calendar/v3/calendars/primary/events/$remoteId'),
          headers: {'Authorization': 'Bearer $token'},
        );
      } else if (acc.providerType == ProviderType.outlook ||
          acc.providerType == ProviderType.microsoft365) {
        await http.delete(
          Uri.parse('https://graph.microsoft.com/v1.0/me/events/$remoteId'),
          headers: {'Authorization': 'Bearer $token'},
        );
      } else if (acc.providerType == ProviderType.icloud) {
        final calUrl = settings['cal_icloud_url.${acc.id}'];
        if (calUrl != null && calUrl.isNotEmpty) {
          final eventUrl = calUrl.endsWith('/') ? '$calUrl$remoteId.ics' : '$calUrl/$remoteId.ics';
          final basicAuth = 'Basic ${base64Encode(utf8.encode('${acc.emailAddress}:$token'))}';
          await http.delete(Uri.parse(eventUrl), headers: {'Authorization': basicAuth});
        }
      }
      meta.remove(localEventId);
      await _saveSyncMeta(meta);
    } catch (_) {
      final pending = await _loadPendingDeletes(settings);
      pending.add({'localId': localEventId, 'remoteId': remoteId, 'accountId': acc.id});
      await _savePendingDeletes(pending);
    }
  }

  Future<CalendarSyncReport> _syncGoogle(
    EmailAccount acc,
    String calId,
    String token,
    Map<String, String> settings,
    Map<String, dynamic> meta,
    List<Map<String, dynamic>> pendingDeletes,
  ) async {
    final native = NativeMailService.instance;
    final syncTokenKey = 'cal_sync_token.${acc.id}';
    String? syncToken = settings[syncTokenKey];
    int pulled = 0;
    int deleted = 0;
    final conflicts = <CalendarSyncConflict>[];
    final errors = <String>[];

    // Flush pending deletes
    final remainingDeletes = <Map<String, dynamic>>[];
    for (final d in pendingDeletes) {
      if (d['accountId'] != acc.id) {
        remainingDeletes.add(d);
        continue;
      }
      final res = await http.delete(
        Uri.parse('https://www.googleapis.com/calendar/v3/calendars/primary/events/${d['remoteId']}'),
        headers: {'Authorization': 'Bearer $token'},
      );
      if (res.statusCode >= 200 && res.statusCode < 300 || res.statusCode == 404 || res.statusCode == 410) {
        deleted++;
      } else {
        remainingDeletes.add(d);
      }
    }
    await _savePendingDeletes(remainingDeletes);

    // Incremental pull
    Uri uri = syncToken != null && syncToken.isNotEmpty
        ? Uri.parse('https://www.googleapis.com/calendar/v3/calendars/primary/events?syncToken=${Uri.encodeQueryComponent(syncToken)}&singleEvents=false')
        : Uri.parse('https://www.googleapis.com/calendar/v3/calendars/primary/events?singleEvents=false&maxResults=250');

    var res = await http.get(uri, headers: {'Authorization': 'Bearer $token'});
    if (res.statusCode == 410) {
      // Sync token expired — full resync
      syncToken = null;
      uri = Uri.parse('https://www.googleapis.com/calendar/v3/calendars/primary/events?singleEvents=false&maxResults=250');
      res = await http.get(uri, headers: {'Authorization': 'Bearer $token'});
    }

    if (res.statusCode < 200 || res.statusCode >= 300) {
      errors.add('Google Calendar sync failed (${res.statusCode}): ${res.body}');
      return CalendarSyncReport(deleted: deleted, errors: errors);
    }

    final data = jsonDecode(res.body) as Map<String, dynamic>;
    final items = data['items'] as List<dynamic>? ?? const [];
    for (final item in items) {
      final ev = item as Map<String, dynamic>;
      final remoteId = ev['id'] as String?;
      if (remoteId == null) continue;
      final localId = 'gcal_${acc.id}_$remoteId';
      if (ev['status'] == 'cancelled') {
        await native.deleteEvent(localId);
        meta.remove(localId);
        deleted++;
        continue;
      }

      final startMap = ev['start'] as Map<String, dynamic>? ?? const {};
      final endMap = ev['end'] as Map<String, dynamic>? ?? const {};
      final isAllDay = startMap.containsKey('date') && !startMap.containsKey('dateTime');
      final startDt = DateTime.tryParse((startMap['dateTime'] ?? startMap['date'] ?? '').toString()) ?? DateTime.now();
      final endDt = DateTime.tryParse((endMap['dateTime'] ?? endMap['date'] ?? '').toString()) ?? startDt.add(const Duration(hours: 1));

      final calEv = CalendarEvent(
        id: localId,
        calendarId: calId,
        title: (ev['summary'] ?? '(No title)').toString(),
        description: (ev['description'] ?? '').toString(),
        location: (ev['location'] ?? '').toString(),
        startTime: startDt.toLocal(),
        endTime: endDt.toLocal(),
        isAllDay: isAllDay,
      );
      await native.saveEvent(calEv);
      meta[localId] = {
        'remoteId': remoteId,
        'etag': ev['etag'],
        'accountId': acc.id,
        'updatedAt': DateTime.now().millisecondsSinceEpoch,
      };
      pulled++;
    }

    final nextSyncToken = data['nextSyncToken'] as String?;
    if (nextSyncToken != null && nextSyncToken.isNotEmpty) {
      await native.setSetting(syncTokenKey, nextSyncToken);
    }
    await _saveSyncMeta(meta);
    return CalendarSyncReport(pulled: pulled, deleted: deleted, conflicts: conflicts, errors: errors);
  }

  Future<CalendarSyncReport> _syncMicrosoftGraph(
    EmailAccount acc,
    String calId,
    String token,
    Map<String, String> settings,
    Map<String, dynamic> meta,
    List<Map<String, dynamic>> pendingDeletes,
  ) async {
    final native = NativeMailService.instance;
    final deltaKey = 'cal_delta_link.${acc.id}';
    final deltaLink = settings[deltaKey];
    int pulled = 0;
    int deleted = 0;
    final errors = <String>[];

    final uri = (deltaLink != null && deltaLink.isNotEmpty)
        ? Uri.parse(deltaLink)
        : Uri.parse('https://graph.microsoft.com/v1.0/me/events/delta');

    final res = await http.get(uri, headers: {'Authorization': 'Bearer $token'});
    if (res.statusCode < 200 || res.statusCode >= 300) {
      errors.add('Microsoft Graph calendar sync failed (${res.statusCode}): ${res.body}');
      return CalendarSyncReport(errors: errors);
    }

    final data = jsonDecode(res.body) as Map<String, dynamic>;
    final items = data['value'] as List<dynamic>? ?? const [];
    for (final item in items) {
      final ev = item as Map<String, dynamic>;
      final remoteId = ev['id'] as String?;
      if (remoteId == null) continue;
      final localId = 'msgraph_${acc.id}_$remoteId';
      if (ev.containsKey('@removed')) {
        await native.deleteEvent(localId);
        meta.remove(localId);
        deleted++;
        continue;
      }

      final startStr = (ev['start']?['dateTime'] ?? '').toString();
      final endStr = (ev['end']?['dateTime'] ?? '').toString();
      final startDt = DateTime.tryParse('${startStr}Z') ?? DateTime.tryParse(startStr) ?? DateTime.now();
      final endDt = DateTime.tryParse('${endStr}Z') ?? DateTime.tryParse(endStr) ?? startDt.add(const Duration(hours: 1));

      await native.saveEvent(CalendarEvent(
        id: localId,
        calendarId: calId,
        title: (ev['subject'] ?? '(No title)').toString(),
        description: (ev['bodyPreview'] ?? '').toString(),
        location: (ev['location']?['displayName'] ?? '').toString(),
        startTime: startDt.toLocal(),
        endTime: endDt.toLocal(),
        isAllDay: ev['isAllDay'] == true,
      ));
      meta[localId] = {
        'remoteId': remoteId,
        'etag': ev['@odata.etag'],
        'accountId': acc.id,
        'updatedAt': DateTime.now().millisecondsSinceEpoch,
      };
      pulled++;
    }

    final nextDelta = data['@odata.deltaLink'] as String?;
    if (nextDelta != null && nextDelta.isNotEmpty) {
      await native.setSetting(deltaKey, nextDelta);
    }
    await _saveSyncMeta(meta);
    return CalendarSyncReport(pulled: pulled, deleted: deleted, errors: errors);
  }

  Future<CalendarSyncReport> _syncICloudCalDav(
    EmailAccount acc,
    String calId,
    String appPassword,
    Map<String, String> settings,
    Map<String, dynamic> meta,
    List<Map<String, dynamic>> pendingDeletes,
  ) async {
    final native = NativeMailService.instance;
    final basicAuth = 'Basic ${base64Encode(utf8.encode('${acc.emailAddress}:$appPassword'))}';
    final errors = <String>[];
    int pulled = 0;

    // 1. Discover principal & calendar-home-set if not cached
    String? calUrl = settings['cal_icloud_url.${acc.id}'];
    if (calUrl == null || calUrl.isEmpty) {
      final propReq = http.Request('PROPFIND', Uri.parse('https://caldav.icloud.com/'))
        ..headers.addAll({
          'Authorization': basicAuth,
          'Depth': '0',
          'Content-Type': 'application/xml',
        })
        ..body = '''<?xml version="1.0" encoding="utf-8" ?>
<d:propfind xmlns:d="DAV:"><d:prop><d:current-user-principal/></d:prop></d:propfind>''';
      final propRes = await http.Response.fromStream(await propReq.send());
      if (propRes.statusCode >= 200 && propRes.statusCode < 300) {
        final hrefMatch = RegExp(r'<[^>]*href[^>]*>([^<]+)</[^>]*href>', caseSensitive: false)
            .firstMatch(propRes.body);
        if (hrefMatch != null) {
          final principalPath = hrefMatch.group(1)!;
          final homeReq = http.Request('PROPFIND', Uri.parse('https://caldav.icloud.com$principalPath'))
            ..headers.addAll({
              'Authorization': basicAuth,
              'Depth': '0',
              'Content-Type': 'application/xml',
            })
            ..body = '''<?xml version="1.0" encoding="utf-8" ?>
<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><c:calendar-home-set/></d:prop></d:propfind>''';
          final homeRes = await http.Response.fromStream(await homeReq.send());
          final homeMatch = RegExp(r'<[^>]*calendar-home-set[^>]*>[\s\S]*?<[^>]*href[^>]*>([^<]+)</[^>]*href>', caseSensitive: false)
              .firstMatch(homeRes.body);
          if (homeMatch != null) {
            final homeUrl = homeMatch.group(1)!;
            calUrl = homeUrl.startsWith('http') ? homeUrl : 'https://caldav.icloud.com$homeUrl';
            await native.setSetting('cal_icloud_url.${acc.id}', calUrl);
          }
        }
      }
    }

    if (calUrl == null || calUrl.isEmpty) {
      errors.add('Could not discover iCloud CalDAV calendar home. Verify your Apple app-specific password.');
      return CalendarSyncReport(errors: errors);
    }

    // 2. REPORT calendar-query for VEVENTs
    final reportReq = http.Request('REPORT', Uri.parse(calUrl))
      ..headers.addAll({
        'Authorization': basicAuth,
        'Depth': '1',
        'Content-Type': 'application/xml',
      })
      ..body = '''<?xml version="1.0" encoding="utf-8" ?>
<c:calendar-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
  <d:prop><d:getetag/><c:calendar-data/></d:prop>
  <c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT"/></c:comp-filter></c:filter>
</c:calendar-query>''';
    final reportRes = await http.Response.fromStream(await reportReq.send());
    if (reportRes.statusCode < 200 || reportRes.statusCode >= 300) {
      errors.add('iCloud CalDAV REPORT failed (${reportRes.statusCode})');
      return CalendarSyncReport(errors: errors);
    }

    final blocks = RegExp(r'<[^>]*calendar-data[^>]*>([\s\S]*?)</[^>]*calendar-data>', caseSensitive: false)
        .allMatches(reportRes.body);
    for (final m in blocks) {
      final ics = m.group(1) ?? '';
      final uid = _icsProp(ics, 'UID');
      if (uid == null || uid.isEmpty) continue;
      final summary = _icsProp(ics, 'SUMMARY') ?? '(No title)';
      final desc = _icsProp(ics, 'DESCRIPTION') ?? '';
      final loc = _icsProp(ics, 'LOCATION') ?? '';
      final startDt = _parseIcsDate(_icsProp(ics, 'DTSTART')) ?? DateTime.now();
      final endDt = _parseIcsDate(_icsProp(ics, 'DTEND')) ?? startDt.add(const Duration(hours: 1));
      final localId = 'icloud_${acc.id}_$uid';

      await native.saveEvent(CalendarEvent(
        id: localId,
        calendarId: calId,
        title: summary,
        description: desc,
        location: loc,
        startTime: startDt,
        endTime: endDt,
        isAllDay: false,
      ));
      meta[localId] = {
        'remoteId': uid,
        'accountId': acc.id,
        'updatedAt': DateTime.now().millisecondsSinceEpoch,
      };
      pulled++;
    }
    await _saveSyncMeta(meta);
    return CalendarSyncReport(pulled: pulled, errors: errors);
  }

  static String _isoDate(DateTime dt) =>
      '${dt.year.toString().padLeft(4, '0')}-${dt.month.toString().padLeft(2, '0')}-${dt.day.toString().padLeft(2, '0')}';

  static String _icsDateUtc(DateTime dt) {
    final u = dt.toUtc();
    return '${u.year.toString().padLeft(4, '0')}${u.month.toString().padLeft(2, '0')}${u.day.toString().padLeft(2, '0')}T'
        '${u.hour.toString().padLeft(2, '0')}${u.minute.toString().padLeft(2, '0')}${u.second.toString().padLeft(2, '0')}Z';
  }

  static String _buildIcsEvent(String uid, CalendarEvent ev) {
    return 'BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//CELESTIAL Mail//EN\r\nBEGIN:VEVENT\r\n'
        'UID:$uid\r\n'
        'DTSTAMP:${_icsDateUtc(DateTime.now())}\r\n'
        'DTSTART:${_icsDateUtc(ev.startTime)}\r\n'
        'DTEND:${_icsDateUtc(ev.endTime)}\r\n'
        'SUMMARY:${ev.title}\r\n'
        'DESCRIPTION:${ev.description}\r\n'
        'LOCATION:${ev.location}\r\n'
        'END:VEVENT\r\nEND:VCALENDAR\r\n';
  }

  static String? _icsProp(String ics, String prop) {
    final m = RegExp('^$prop(?:;[^:]*)?:(.*)\$', multiLine: true, caseSensitive: false).firstMatch(ics);
    return m?.group(1)?.trim();
  }

  static DateTime? _parseIcsDate(String? raw) {
    if (raw == null || raw.isEmpty) return null;
    final clean = raw.replaceAll('-', '').replaceAll(':', '');
    if (clean.length >= 8) {
      final y = int.tryParse(clean.substring(0, 4));
      final m = int.tryParse(clean.substring(4, 6));
      final d = int.tryParse(clean.substring(6, 8));
      if (y != null && m != null && d != null) {
        if (clean.length >= 15 && clean[8] == 'T') {
          final hh = int.tryParse(clean.substring(9, 11)) ?? 0;
          final mm = int.tryParse(clean.substring(11, 13)) ?? 0;
          final ss = int.tryParse(clean.substring(13, 15)) ?? 0;
          return clean.endsWith('Z')
              ? DateTime.utc(y, m, d, hh, mm, ss).toLocal()
              : DateTime(y, m, d, hh, mm, ss);
        }
        return DateTime(y, m, d);
      }
    }
    return null;
  }
}
