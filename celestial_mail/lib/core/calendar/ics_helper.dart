import '../models/calendar_event.dart';
import '../models/email_message.dart';

class ParsedIcsEvent {
  final String title;
  final String description;
  final String location;
  final DateTime startTime;
  final DateTime endTime;
  final bool isAllDay;
  final String? organizer;
  final String? method;

  const ParsedIcsEvent({
    required this.title,
    required this.description,
    required this.location,
    required this.startTime,
    required this.endTime,
    this.isAllDay = false,
    this.organizer,
    this.method,
  });
}

class IcsHelper {
  static List<ParsedIcsEvent> parseIcs(String icsContent) {
    final unfolded = icsContent.replaceAll(RegExp(r'\r?\n[ \t]'), '');
    final lines = unfolded.split(RegExp(r'\r?\n'));
    final events = <ParsedIcsEvent>[];

    bool inEvent = false;
    String? method;
    String title = 'Calendar Event';
    String description = '';
    String location = '';
    DateTime? dtStart;
    DateTime? dtEnd;
    bool allDay = false;
    String? organizer;

    for (final rawLine in lines) {
      final line = rawLine.trim();
      if (line.startsWith('METHOD:')) {
        method = line.substring(7).trim();
      } else if (line == 'BEGIN:VEVENT') {
        inEvent = true;
        title = 'Calendar Event';
        description = '';
        location = '';
        dtStart = null;
        dtEnd = null;
        allDay = false;
        organizer = null;
      } else if (line == 'END:VEVENT' && inEvent) {
        inEvent = false;
        final start = dtStart ?? DateTime.now();
        final end = dtEnd ?? start.add(const Duration(hours: 1));
        events.add(
          ParsedIcsEvent(
            title: title,
            description: description,
            location: location,
            startTime: start,
            endTime: end,
            isAllDay: allDay,
            organizer: organizer,
            method: method,
          ),
        );
      } else if (inEvent) {
        final colonIdx = line.indexOf(':');
        if (colonIdx <= 0) continue;
        final keyPart = line.substring(0, colonIdx).toUpperCase();
        final keyName = keyPart.split(';').first;
        final value = line.substring(colonIdx + 1).trim();

        switch (keyName) {
          case 'SUMMARY':
            title = _unescape(value);
          case 'DESCRIPTION':
            description = _unescape(value);
          case 'LOCATION':
            location = _unescape(value);
          case 'ORGANIZER':
            organizer = value.replaceFirst(RegExp(r'^mailto:', caseSensitive: false), '');
          case 'DTSTART':
            final parsed = _parseIcsDate(value, keyPart);
            dtStart = parsed.$1;
            allDay = parsed.$2;
          case 'DTEND':
            dtEnd = _parseIcsDate(value, keyPart).$1;
        }
      }
    }
    return events;
  }

  static String exportEventToIcs(CalendarEvent ev) {
    String fmt(DateTime dt) {
      final u = dt.toUtc();
      String p2(int n) => n.toString().padLeft(2, '0');
      return '${u.year}${p2(u.month)}${p2(u.day)}T${p2(u.hour)}${p2(u.minute)}${p2(u.second)}Z';
    }

    String fmtDate(DateTime dt) {
      String p2(int n) => n.toString().padLeft(2, '0');
      return '${dt.year}${p2(dt.month)}${p2(dt.day)}';
    }

    final description = ev.description?.trim() ?? '';
    final location = ev.location?.trim() ?? '';
    final organizer = ev.organizer?.trim() ?? '';

    return [
      'BEGIN:VCALENDAR',
      'VERSION:2.0',
      'PRODID:-//Celestial Mail//Calendar//EN',
      'BEGIN:VEVENT',
      'UID:${ev.id}@celestialmail.local',
      'DTSTAMP:${fmt(DateTime.now())}',
      if (ev.isAllDay) ...[
        'DTSTART;VALUE=DATE:${fmtDate(ev.startTime)}',
        'DTEND;VALUE=DATE:${fmtDate(ev.endTime)}',
      ] else ...[
        'DTSTART:${fmt(ev.startTime)}',
        'DTEND:${fmt(ev.endTime)}',
      ],
      'SUMMARY:${_escape(ev.title)}',
      if (description.isNotEmpty) 'DESCRIPTION:${_escape(description)}',
      if (location.isNotEmpty) 'LOCATION:${_escape(location)}',
      if (organizer.isNotEmpty) 'ORGANIZER:mailto:$organizer',
      for (final attendee in ev.attendees)
        if (attendee.trim().isNotEmpty) 'ATTENDEE:mailto:${attendee.trim()}',
      if (ev.reminderMinutesBefore > 0) ...[
        'BEGIN:VALARM',
        'ACTION:DISPLAY',
        'DESCRIPTION:Reminder',
        'TRIGGER:-PT${ev.reminderMinutesBefore}M',
        'END:VALARM',
      ],
      'END:VEVENT',
      'END:VCALENDAR',
    ].join('\r\n');
  }

  static ParsedIcsEvent extractMeetingFromEmail(EmailMessage msg) {
    final now = DateTime.now();
    final defaultStart = DateTime(now.year, now.month, now.day + 1, 10, 0);
    String location = '';
    final linkMatch = RegExp(
      r'https?://[^\s<>"]*(meet\.google|zoom\.us|teams\.microsoft)[^\s<>"]*',
      caseSensitive: false,
    ).firstMatch('${msg.bodyText} ${msg.bodyHtml ?? ''}');
    if (linkMatch != null) {
      location = linkMatch.group(0) ?? '';
    }

    return ParsedIcsEvent(
      title: msg.subject.isEmpty ? 'Meeting with ${msg.senderName}' : msg.subject,
      description: 'From: ${msg.senderName} <${msg.senderAddress}>\n\n${msg.snippet}',
      location: location,
      startTime: defaultStart,
      endTime: defaultStart.add(const Duration(hours: 1)),
      organizer: msg.senderAddress,
    );
  }

  static (DateTime, bool) _parseIcsDate(String raw, String keyPart) {
    final clean = raw.replaceAll('-', '').replaceAll(':', '').trim();
    if (clean.length == 8 && int.tryParse(clean) != null) {
      final y = int.parse(clean.substring(0, 4));
      final m = int.parse(clean.substring(4, 6));
      final d = int.parse(clean.substring(6, 8));
      return (DateTime(y, m, d), true);
    }
    if (clean.length >= 15 && clean.contains('T')) {
      final y = int.tryParse(clean.substring(0, 4)) ?? 2026;
      final m = int.tryParse(clean.substring(4, 6)) ?? 1;
      final d = int.tryParse(clean.substring(6, 8)) ?? 1;
      final hh = int.tryParse(clean.substring(9, 11)) ?? 0;
      final mm = int.tryParse(clean.substring(11, 13)) ?? 0;
      final ss = int.tryParse(clean.substring(13, 15)) ?? 0;
      final isUtc = clean.endsWith('Z');
      final dt = isUtc
          ? DateTime.utc(y, m, d, hh, mm, ss).toLocal()
          : DateTime(y, m, d, hh, mm, ss);
      return (dt, keyPart.contains('VALUE=DATE'));
    }
    return (DateTime.now(), false);
  }

  static String _escape(String s) => s
      .replaceAll('\\', '\\\\')
      .replaceAll('\n', '\\n')
      .replaceAll(',', '\\,')
      .replaceAll(';', '\\;');

  static String _unescape(String s) => s
      .replaceAll('\\n', '\n')
      .replaceAll('\\,', ',')
      .replaceAll('\\;', ';')
      .replaceAll('\\\\', '\\');
}
