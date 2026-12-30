import 'package:material_ui/material_ui.dart';

enum CalendarViewType { day, week, month, agenda }

class CalendarEvent {
  final String id;
  final String calendarId;
  final String title;
  final String? description;
  final String? location;
  final DateTime startTime;
  final DateTime endTime;
  final bool isAllDay;
  final Color color;
  final String? organizer;
  final List<String> attendees;
  final int reminderMinutesBefore;

  const CalendarEvent({
    required this.id,
    required this.calendarId,
    required this.title,
    this.description,
    this.location,
    required this.startTime,
    required this.endTime,
    this.isAllDay = false,
    this.color = const Color(0xFF2B634E),
    this.organizer,
    this.attendees = const [],
    this.reminderMinutesBefore = 15,
  });
}
