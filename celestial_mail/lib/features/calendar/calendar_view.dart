import 'dart:io';

import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:intl/intl.dart';

import '../../core/calendar/ics_helper.dart';
import '../../core/models/calendar_event.dart';
import '../../core/rust/native_mail_service.dart';
import '../../core/theme/celestial_colors.dart';
import 'calendar_provider.dart';

const List<String> _monthNames = [
  'January',
  'February',
  'March',
  'April',
  'May',
  'June',
  'July',
  'August',
  'September',
  'October',
  'November',
  'December',
];

/// Dynamic Calendar View matching Pages 20 & 45 of the CELESTIAL Mail 96-page design PDF:
/// - Month / Week / Day / Agenda view switcher (Day, Week, Month, Agenda pills)
/// - '< Today >' interactive navigation and 'New event' dialog
/// - Left side: Dynamic SQLite calendars with toggleable checkboxes
/// - Right side: Dynamic Month grid or Agenda timeline cards loaded from SQLite
class CalendarView extends ConsumerStatefulWidget {
  const CalendarView({super.key});

  @override
  ConsumerState<CalendarView> createState() => _CalendarViewState();
}

class _CalendarViewState extends ConsumerState<CalendarView> {
  void _openCreateEventDialog(
    BuildContext context, {
    DateTime? initialDate,
    CalendarEvent? existingEvent,
  }) {
    showDialog(
      context: context,
      barrierColor: Colors.black.withValues(alpha: 0.65),
      builder: (ctx) => _CreateEventDialog(
        initialDate: initialDate,
        existingEvent: existingEvent,
      ),
    );
  }

  String _formatLocalTimezoneLabel() {
    final now = DateTime.now();
    final offset = now.timeZoneOffset;
    final sign = offset.isNegative ? '-' : '+';
    final absMinutes = offset.inMinutes.abs();
    final hours = (absMinutes ~/ 60).toString().padLeft(2, '0');
    final mins = (absMinutes % 60).toString().padLeft(2, '0');
    return 'UTC$sign$hours:$mins · ${now.timeZoneName}';
  }

  String _formatHeaderTitle(CalendarState calState) {
    switch (calState.viewType) {
      case CalendarViewType.day:
        return DateFormat('EEEE, MMM d, y').format(calState.selectedDate);
      case CalendarViewType.week:
        final weekday = calState.selectedDate.weekday;
        final weekStart = calState.selectedDate.subtract(
          Duration(days: weekday - 1),
        );
        final weekEnd = weekStart.add(const Duration(days: 6));
        return '${DateFormat('MMM d').format(weekStart)} – ${DateFormat('MMM d, y').format(weekEnd)}';
      case CalendarViewType.month:
      case CalendarViewType.agenda:
        return '${_monthNames[calState.currentMonth.month - 1]} ${calState.currentMonth.year}';
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final calState = ref.watch(calendarProvider);
    final calNotifier = ref.read(calendarProvider.notifier);

    final monthTitle = _formatHeaderTitle(calState);

    return Container(
      color: palette.content,
      padding: const EdgeInsets.fromLTRB(32, 24, 32, 24),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          // 1. Top Controls Header: Month Year, Switcher pills, Timezone, Navigation, 'New event'
          Wrap(
            spacing: 14,
            runSpacing: 10,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              Text(
                monthTitle,
                style: TextStyle(
                  fontSize: 24,
                  fontWeight: FontWeight.w700,
                  color: palette.text,
                  letterSpacing: -0.3,
                ),
              ),

              // Day, Week, Month, Agenda Toggle Pills
              Container(
                padding: const EdgeInsets.all(3),
                decoration: BoxDecoration(
                  color: palette.content,
                  borderRadius: BorderRadius.circular(10),
                  border: Border.all(color: palette.border, width: 0.8),
                ),
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    _ViewTypePill(
                      label: 'Day',
                      isSelected: calState.viewType == CalendarViewType.day,
                      onTap: () =>
                          calNotifier.setViewType(CalendarViewType.day),
                      palette: palette,
                    ),
                    _ViewTypePill(
                      label: 'Week',
                      isSelected: calState.viewType == CalendarViewType.week,
                      onTap: () =>
                          calNotifier.setViewType(CalendarViewType.week),
                      palette: palette,
                    ),
                    _ViewTypePill(
                      label: 'Month',
                      isSelected: calState.viewType == CalendarViewType.month,
                      onTap: () =>
                          calNotifier.setViewType(CalendarViewType.month),
                      palette: palette,
                    ),
                    _ViewTypePill(
                      label: 'Agenda',
                      isSelected: calState.viewType == CalendarViewType.agenda,
                      onTap: () =>
                          calNotifier.setViewType(CalendarViewType.agenda),
                      palette: palette,
                    ),
                  ],
                ),
              ),

              Text(
                _formatLocalTimezoneLabel(),
                style: TextStyle(color: palette.muted, fontSize: 11.5),
              ),

              OutlinedButton.icon(
                onPressed: () async {
                  final path = await NativeMailService.instance.pickLocalFile();
                  if (path == null || !await File(path).exists()) return;
                  final raw = await File(path).readAsString();
                  final parsed = IcsHelper.parseIcs(raw);
                  for (final ev in parsed) {
                    await NativeMailService.instance.saveEvent(
                      CalendarEvent(
                        id: 'evt_${DateTime.now().microsecondsSinceEpoch}',
                        calendarId: 'cal_default_work',
                        title: ev.title,
                        description: ev.description,
                        location: ev.location,
                        startTime: ev.startTime,
                        endTime: ev.endTime,
                        isAllDay: ev.isAllDay,
                        color: const Color(0xFF38BDF8),
                      ),
                    );
                  }
                  await calNotifier.initialize();
                  if (context.mounted) {
                    ScaffoldMessenger.of(context).showSnackBar(
                      SnackBar(
                        content: Text('Imported ${parsed.length} event(s) from ICS.'),
                      ),
                    );
                  }
                },
                icon: Icon(Icons.file_upload_outlined, size: 15, color: palette.accent),
                label: Text('Import .ics', style: TextStyle(fontSize: 12, color: palette.text)),
              ),
              OutlinedButton.icon(
                onPressed: () async {
                  if (calState.events.isEmpty) return;
                  final ics = calState.events
                      .map(IcsHelper.exportEventToIcs)
                      .join('\r\n');
                  await Clipboard.setData(ClipboardData(text: ics));
                  if (context.mounted) {
                    ScaffoldMessenger.of(context).showSnackBar(
                      SnackBar(
                        content: Text(
                          'Copied ${calState.events.length} event(s) in .ics format.',
                        ),
                      ),
                    );
                  }
                },
                icon: Icon(Icons.download_outlined, size: 15, color: palette.accent),
                label: Text('Export .ics', style: TextStyle(fontSize: 12, color: palette.text)),
              ),
              OutlinedButton.icon(
                onPressed: calState.isSyncing
                    ? null
                    : () => calNotifier.syncAllCalendars(),
                icon: calState.isSyncing
                    ? const SizedBox(
                        width: 13,
                        height: 13,
                        child: CircularProgressIndicator(strokeWidth: 2),
                      )
                    : Icon(Icons.sync_rounded, size: 15, color: palette.accent),
                label: Text(
                  calState.isSyncing ? 'Syncing…' : 'Sync Calendars',
                  style: TextStyle(fontSize: 12, color: palette.text),
                ),
                style: OutlinedButton.styleFrom(
                  side: BorderSide(color: palette.border),
                  padding: const EdgeInsets.symmetric(
                    horizontal: 10,
                    vertical: 6,
                  ),
                ),
              ),
              if (calState.syncStatus != null) ...[
                ConstrainedBox(
                  constraints: const BoxConstraints(maxWidth: 240),
                  child: Text(
                    calState.syncStatus!,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(color: palette.muted, fontSize: 11.5),
                  ),
                ),
              ],

              // < Today > Navigation
              Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  _NavArrowBtn(
                    icon: Icons.chevron_left_rounded,
                    onTap: () => calNotifier.prevMonth(),
                    palette: palette,
                  ),
                  const SizedBox(width: 4),
                  MouseRegion(
                    cursor: SystemMouseCursors.click,
                    child: GestureDetector(
                      onTap: () => calNotifier.goToToday(),
                      child: Container(
                        padding: const EdgeInsets.symmetric(
                          horizontal: 14,
                          vertical: 7,
                        ),
                        decoration: BoxDecoration(
                          color: palette.soft,
                          borderRadius: BorderRadius.circular(8),
                        ),
                        child: Text(
                          'Today',
                          style: TextStyle(
                            color: palette.text,
                            fontSize: 12.5,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                      ),
                    ),
                  ),
                  const SizedBox(width: 4),
                  _NavArrowBtn(
                    icon: Icons.chevron_right_rounded,
                    onTap: () => calNotifier.nextMonth(),
                    palette: palette,
                  ),
                ],
              ),

              // 'New event' accent button
              MouseRegion(
                cursor: SystemMouseCursors.click,
                child: GestureDetector(
                  onTap: () => _openCreateEventDialog(context),
                  child: Container(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 18,
                      vertical: 8,
                    ),
                    decoration: BoxDecoration(
                      color: palette.accent,
                      borderRadius: BorderRadius.circular(16),
                    ),
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Icon(
                          Icons.add_rounded,
                          size: 16,
                          color: palette.actionText,
                        ),
                        const SizedBox(width: 6),
                        Text(
                          'New event',
                          style: TextStyle(
                            color: palette.actionText,
                            fontSize: 12.5,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ),
            ],
          ),

          if (calState.error != null) ...[
            const SizedBox(height: 12),
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
              decoration: BoxDecoration(
                color: Colors.redAccent.withValues(alpha: 0.1),
                borderRadius: BorderRadius.circular(8),
                border: Border.all(
                  color: Colors.redAccent.withValues(alpha: 0.35),
                ),
              ),
              child: Row(
                children: [
                  const Icon(
                    Icons.error_outline_rounded,
                    size: 16,
                    color: Colors.redAccent,
                  ),
                  const SizedBox(width: 8),
                  Expanded(
                    child: Text(
                      calState.error!,
                      style: const TextStyle(
                        color: Colors.redAccent,
                        fontSize: 12,
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ],

          const SizedBox(height: 20),

          // 2. Main Content: Left Calendars selector + Right Grid/Agenda
          Expanded(
            child: Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                // Left sub-panel (Width: 200px)
                SizedBox(
                  width: 200,
                  child: SingleChildScrollView(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          'MY CALENDARS',
                          style: TextStyle(
                            color: palette.muted,
                            fontSize: 10.5,
                            fontWeight: FontWeight.w700,
                            letterSpacing: 1.1,
                          ),
                        ),
                        const SizedBox(height: 10),

                        ...calState.calendars.map((cal) {
                          return _CalendarCheckbox(
                            label: cal.name,
                            isChecked: cal.isVisible,
                            color: cal.color,
                            onToggle: () => calNotifier.toggleCalendar(cal.id),
                            palette: palette,
                          );
                        }),

                        const SizedBox(height: 24),

                        Text(
                          'Calendar sync depends on your provider. IMAP and POP3 do not sync calendars. Local calendar events are securely persisted in SQLite.',
                          style: TextStyle(
                            color: palette.muted,
                            fontSize: 11,
                            height: 1.4,
                          ),
                        ),
                      ],
                    ),
                  ),
                ),

                const SizedBox(width: 24),

                // Right Panel: Month Grid, Day, Week or Agenda View
                Expanded(
                  child: switch (calState.viewType) {
                    CalendarViewType.agenda => _AgendaView(
                      palette: palette,
                      events: calState.events,
                      calendars: calState.calendars,
                      onEventTap: (e) =>
                          _openCreateEventDialog(context, existingEvent: e),
                    ),
                    CalendarViewType.day => _DayTimelineView(
                      palette: palette,
                      selectedDate: calState.selectedDate,
                      events: calState.events,
                      calendars: calState.calendars,
                      onAddEvent: (date) =>
                          _openCreateEventDialog(context, initialDate: date),
                      onEventTap: (e) =>
                          _openCreateEventDialog(context, existingEvent: e),
                    ),
                    CalendarViewType.week => _WeekTimelineView(
                      palette: palette,
                      selectedDate: calState.selectedDate,
                      events: calState.events,
                      calendars: calState.calendars,
                      onDayTap: (date) =>
                          _openCreateEventDialog(context, initialDate: date),
                      onEventTap: (e) =>
                          _openCreateEventDialog(context, existingEvent: e),
                    ),
                    CalendarViewType.month => _MonthGridView(
                      palette: palette,
                      currentMonth: calState.currentMonth,
                      events: calState.events,
                      calendars: calState.calendars,
                      onDayTap: (date) =>
                          _openCreateEventDialog(context, initialDate: date),
                      onEventTap: (e) =>
                          _openCreateEventDialog(context, existingEvent: e),
                    ),
                  },
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }
}

class _ViewTypePill extends StatelessWidget {
  final String label;
  final bool isSelected;
  final VoidCallback onTap;
  final CelestialThemePalette palette;

  const _ViewTypePill({
    required this.label,
    required this.isSelected,
    required this.onTap,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return MouseRegion(
      cursor: SystemMouseCursors.click,
      child: GestureDetector(
        onTap: onTap,
        child: Container(
          padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 6),
          decoration: BoxDecoration(
            color: isSelected ? palette.accent : Colors.transparent,
            borderRadius: BorderRadius.circular(8),
          ),
          child: Text(
            label,
            style: TextStyle(
              color: isSelected ? palette.actionText : palette.muted,
              fontSize: 12.5,
              fontWeight: isSelected ? FontWeight.w600 : FontWeight.w400,
            ),
          ),
        ),
      ),
    );
  }
}

class _NavArrowBtn extends StatelessWidget {
  final IconData icon;
  final VoidCallback onTap;
  final CelestialThemePalette palette;

  const _NavArrowBtn({
    required this.icon,
    required this.onTap,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return MouseRegion(
      cursor: SystemMouseCursors.click,
      child: GestureDetector(
        onTap: onTap,
        child: Container(
          width: 32,
          height: 32,
          decoration: BoxDecoration(
            color: palette.soft,
            borderRadius: BorderRadius.circular(8),
          ),
          alignment: Alignment.center,
          child: Icon(icon, size: 18, color: palette.text),
        ),
      ),
    );
  }
}

class _CalendarCheckbox extends StatelessWidget {
  final String label;
  final bool isChecked;
  final Color color;
  final VoidCallback onToggle;
  final CelestialThemePalette palette;

  const _CalendarCheckbox({
    required this.label,
    required this.isChecked,
    required this.color,
    required this.onToggle,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return MouseRegion(
      cursor: SystemMouseCursors.click,
      child: GestureDetector(
        onTap: onToggle,
        child: Padding(
          padding: const EdgeInsets.symmetric(vertical: 4),
          child: Row(
            children: [
              Container(
                width: 16,
                height: 16,
                decoration: BoxDecoration(
                  color: isChecked ? color : Colors.transparent,
                  borderRadius: BorderRadius.circular(4),
                  border: Border.all(color: color, width: 1.5),
                ),
                alignment: Alignment.center,
                child: isChecked
                    ? const Icon(Icons.check, size: 12, color: Colors.white)
                    : null,
              ),
              const SizedBox(width: 10),
              Text(
                label,
                style: TextStyle(
                  color: palette.text,
                  fontSize: 13,
                  fontWeight: FontWeight.w500,
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class _MonthGridView extends StatelessWidget {
  final CelestialThemePalette palette;
  final DateTime currentMonth;
  final List<CalendarEvent> events;
  final List<CalendarInfo> calendars;
  final ValueChanged<DateTime> onDayTap;
  final ValueChanged<CalendarEvent> onEventTap;

  const _MonthGridView({
    required this.palette,
    required this.currentMonth,
    required this.events,
    required this.calendars,
    required this.onDayTap,
    required this.onEventTap,
  });

  @override
  Widget build(BuildContext context) {
    final daysOfWeek = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];

    final firstDayOfMonth = DateTime(currentMonth.year, currentMonth.month, 1);
    final daysInMonth = DateUtils.getDaysInMonth(
      currentMonth.year,
      currentMonth.month,
    );

    // Monday is 1, Sunday is 7 in Dart DateTime.weekday
    final startWeekday = firstDayOfMonth.weekday; // 1 = Monday ... 7 = Sunday
    final leadingDays = startWeekday - 1;
    final weekCount = ((leadingDays + daysInMonth) + 6) ~/ 7;

    final now = DateTime.now();

    // Map visible calendars
    final visibleCalIds = calendars
        .where((c) => c.isVisible)
        .map((c) => c.id)
        .toSet();
    final visibleEvents = events
        .where((e) => visibleCalIds.contains(e.calendarId))
        .toList();

    return Container(
      decoration: BoxDecoration(
        color: palette.content,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: palette.border, width: 1.0),
      ),
      child: Column(
        children: [
          // Days Header
          Container(
            height: 38,
            decoration: BoxDecoration(
              border: Border(
                bottom: BorderSide(color: palette.border, width: 1.0),
              ),
            ),
            child: Row(
              children: daysOfWeek.map((d) {
                return Expanded(
                  child: Center(
                    child: Text(
                      d,
                      style: TextStyle(
                        color: palette.muted,
                        fontSize: 12,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                  ),
                );
              }).toList(),
            ),
          ),

          // Dynamic 5 or 6 Weeks Grid
          Expanded(
            child: Column(
              children: List.generate(weekCount, (weekIdx) {
                return Expanded(
                  child: Container(
                    decoration: BoxDecoration(
                      border: Border(
                        bottom: BorderSide(
                          color: palette.border,
                          width: weekIdx == weekCount - 1 ? 0 : 0.8,
                        ),
                      ),
                    ),
                    child: Row(
                      children: List.generate(7, (dayIdx) {
                        final cellIdx = weekIdx * 7 + dayIdx;
                        final dayNumber = cellIdx - leadingDays + 1;
                        final isCurrentMonth =
                            dayNumber >= 1 && dayNumber <= daysInMonth;

                        final cellDate = isCurrentMonth
                            ? DateTime(
                                currentMonth.year,
                                currentMonth.month,
                                dayNumber,
                              )
                            : (dayNumber < 1
                                  ? firstDayOfMonth.subtract(
                                      Duration(days: 1 - dayNumber),
                                    )
                                  : DateTime(
                                      currentMonth.year,
                                      currentMonth.month,
                                      daysInMonth,
                                    ).add(
                                      Duration(days: dayNumber - daysInMonth),
                                    ));

                        final isToday =
                            cellDate.year == now.year &&
                            cellDate.month == now.month &&
                            cellDate.day == now.day;

                        final dayEvents = visibleEvents
                            .where(
                              (e) =>
                                  e.startTime.year == cellDate.year &&
                                  e.startTime.month == cellDate.month &&
                                  e.startTime.day == cellDate.day,
                            )
                            .toList();

                        return Expanded(
                          child: InkWell(
                            onTap: () => onDayTap(cellDate),
                            child: Container(
                              decoration: BoxDecoration(
                                color: isToday
                                    ? (palette.selectedCard)
                                    : Colors.transparent,
                                border: Border(
                                  right: BorderSide(
                                    color: palette.border,
                                    width: dayIdx == 6 ? 0 : 0.8,
                                  ),
                                ),
                              ),
                              padding: const EdgeInsets.all(6),
                              child: Column(
                                crossAxisAlignment: CrossAxisAlignment.start,
                                children: [
                                  Text(
                                    '${cellDate.day}',
                                    style: TextStyle(
                                      color: isToday
                                          ? (palette.isDark
                                                ? Colors.white
                                                : palette.accent)
                                          : (isCurrentMonth
                                                ? palette.text
                                                : palette.muted.withValues(
                                                    alpha: 0.4,
                                                  )),
                                      fontSize: 12,
                                      fontWeight: isToday
                                          ? FontWeight.w700
                                          : FontWeight.w400,
                                    ),
                                  ),
                                  const SizedBox(height: 4),
                                  Expanded(
                                    child: ListView.builder(
                                      itemCount: dayEvents.length,
                                      padding: EdgeInsets.zero,
                                      itemBuilder: (context, idx) {
                                        final e = dayEvents[idx];
                                        final timeStr = e.isAllDay
                                            ? 'All day'
                                            : DateFormat('HH:mm')
                                                  .format(e.startTime);
                                        return GestureDetector(
                                          behavior: HitTestBehavior.opaque,
                                          onTap: () => onEventTap(e),
                                          child: Container(
                                            margin: const EdgeInsets.only(
                                              bottom: 2,
                                            ),
                                            padding: const EdgeInsets.symmetric(
                                              horizontal: 5,
                                              vertical: 2,
                                            ),
                                            decoration: BoxDecoration(
                                              color: e.color.withValues(
                                                alpha: 0.2,
                                              ),
                                              borderRadius:
                                                  BorderRadius.circular(4),
                                              border: Border.all(
                                                color: e.color.withValues(
                                                  alpha: 0.5,
                                                ),
                                                width: 0.5,
                                              ),
                                            ),
                                            child: Text(
                                              '$timeStr ${e.title}',
                                              style: TextStyle(
                                                color: palette.text,
                                                fontSize: 10.5,
                                                fontWeight: FontWeight.w500,
                                              ),
                                              maxLines: 1,
                                              overflow: TextOverflow.ellipsis,
                                            ),
                                          ),
                                        );
                                      },
                                    ),
                                  ),
                                ],
                              ),
                            ),
                          ),
                        );
                      }),
                    ),
                  ),
                );
              }),
            ),
          ),
        ],
      ),
    );
  }
}

class _DayTimelineView extends ConsumerWidget {
  final CelestialThemePalette palette;
  final DateTime selectedDate;
  final List<CalendarEvent> events;
  final List<CalendarInfo> calendars;
  final ValueChanged<DateTime> onAddEvent;
  final ValueChanged<CalendarEvent> onEventTap;

  const _DayTimelineView({
    required this.palette,
    required this.selectedDate,
    required this.events,
    required this.calendars,
    required this.onAddEvent,
    required this.onEventTap,
  });

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final visibleCalIds = calendars
        .where((c) => c.isVisible)
        .map((c) => c.id)
        .toSet();
    final dayEvents = events.where((e) {
      return visibleCalIds.contains(e.calendarId) &&
          e.startTime.year == selectedDate.year &&
          e.startTime.month == selectedDate.month &&
          e.startTime.day == selectedDate.day;
    }).toList()..sort((a, b) => a.startTime.compareTo(b.startTime));

    return Container(
      padding: const EdgeInsets.all(20),
      decoration: BoxDecoration(
        color: palette.content,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: palette.border, width: 1.0),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Text(
                DateFormat('EEEE, MMMM d, y').format(selectedDate),
                style: TextStyle(
                  color: palette.text,
                  fontSize: 18,
                  fontWeight: FontWeight.w700,
                ),
              ),
              const Spacer(),
              TextButton.icon(
                onPressed: () => onAddEvent(selectedDate),
                icon: Icon(Icons.add_rounded, size: 16, color: palette.accent),
                label: Text(
                  'Add to this day',
                  style: TextStyle(color: palette.accent, fontSize: 12.5),
                ),
              ),
            ],
          ),
          const Divider(height: 24),
          Expanded(
            child: dayEvents.isEmpty
                ? Center(
                    child: Text(
                      'No events scheduled for ${DateFormat('MMM d').format(selectedDate)}',
                      style: TextStyle(color: palette.muted, fontSize: 13.5),
                    ),
                  )
                : ListView.separated(
                    itemCount: dayEvents.length,
                    separatorBuilder: (_, _) => const SizedBox(height: 8),
                    itemBuilder: (context, idx) {
                      final e = dayEvents[idx];
                      final timeStr = e.isAllDay
                          ? 'All day'
                          : '${DateFormat('hh:mm a').format(e.startTime)} – ${DateFormat('hh:mm a').format(e.endTime)}';
                      return GestureDetector(
                        onTap: () => onEventTap(e),
                        child: Container(
                          padding: const EdgeInsets.symmetric(
                            horizontal: 16,
                            vertical: 12,
                          ),
                          decoration: BoxDecoration(
                            color: e.color.withValues(alpha: 0.12),
                            borderRadius: BorderRadius.circular(10),
                            border: Border.all(
                              color: e.color.withValues(alpha: 0.45),
                            ),
                          ),
                          child: Row(
                            children: [
                              Text(
                                timeStr,
                                style: TextStyle(
                                  color: palette.muted,
                                  fontSize: 12.5,
                                  fontWeight: FontWeight.w600,
                                ),
                              ),
                              const SizedBox(width: 18),
                              Expanded(
                                child: Text(
                                  e.title,
                                  style: TextStyle(
                                    color: palette.text,
                                    fontSize: 14,
                                    fontWeight: FontWeight.w600,
                                  ),
                                ),
                              ),
                              IconButton(
                                icon: const Icon(Icons.edit_outlined, size: 16),
                                tooltip: 'Edit event',
                                onPressed: () => onEventTap(e),
                              ),
                              IconButton(
                                icon: const Icon(
                                  Icons.delete_outline_rounded,
                                  size: 16,
                                  color: Colors.redAccent,
                                ),
                                tooltip: 'Delete event',
                                onPressed: () => ref
                                    .read(calendarProvider.notifier)
                                    .deleteEvent(e.id),
                              ),
                            ],
                          ),
                        ),
                      );
                    },
                  ),
          ),
        ],
      ),
    );
  }
}

class _WeekTimelineView extends ConsumerWidget {
  final CelestialThemePalette palette;
  final DateTime selectedDate;
  final List<CalendarEvent> events;
  final List<CalendarInfo> calendars;
  final ValueChanged<DateTime> onDayTap;
  final ValueChanged<CalendarEvent> onEventTap;

  const _WeekTimelineView({
    required this.palette,
    required this.selectedDate,
    required this.events,
    required this.calendars,
    required this.onDayTap,
    required this.onEventTap,
  });

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final weekStart = selectedDate.subtract(
      Duration(days: selectedDate.weekday - 1),
    );
    final visibleCalIds = calendars
        .where((c) => c.isVisible)
        .map((c) => c.id)
        .toSet();
    final now = DateTime.now();

    return Container(
      decoration: BoxDecoration(
        color: palette.content,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: palette.border, width: 1.0),
      ),
      child: Row(
        children: List.generate(7, (idx) {
          final day = weekStart.add(Duration(days: idx));
          final isToday =
              day.year == now.year &&
              day.month == now.month &&
              day.day == now.day;
          final dayEvents = events.where((e) {
            return visibleCalIds.contains(e.calendarId) &&
                e.startTime.year == day.year &&
                e.startTime.month == day.month &&
                e.startTime.day == day.day;
          }).toList()..sort((a, b) => a.startTime.compareTo(b.startTime));

          return Expanded(
            child: InkWell(
              onTap: () => onDayTap(day),
              child: Container(
                padding: const EdgeInsets.all(10),
                decoration: BoxDecoration(
                  color: isToday ? (palette.selectedCard) : Colors.transparent,
                  border: Border(
                    right: BorderSide(
                      color: palette.border,
                      width: idx == 6 ? 0 : 0.8,
                    ),
                  ),
                ),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      DateFormat('EEE d').format(day),
                      style: TextStyle(
                        color: isToday ? palette.accent : palette.text,
                        fontSize: 12.5,
                        fontWeight: isToday ? FontWeight.w700 : FontWeight.w600,
                      ),
                    ),
                    const SizedBox(height: 8),
                    Expanded(
                      child: dayEvents.isEmpty
                          ? Text(
                              '—',
                              style: TextStyle(
                                color: palette.muted.withValues(alpha: 0.4),
                                fontSize: 12,
                              ),
                            )
                          : ListView.builder(
                              itemCount: dayEvents.length,
                              itemBuilder: (ctx, i) {
                                final e = dayEvents[i];
                                final t = e.isAllDay
                                    ? 'All day'
                                    : DateFormat('HH:mm').format(e.startTime);
                                return GestureDetector(
                                  behavior: HitTestBehavior.opaque,
                                  onTap: () => onEventTap(e),
                                  child: Container(
                                    margin: const EdgeInsets.only(bottom: 4),
                                    padding: const EdgeInsets.symmetric(
                                      horizontal: 6,
                                      vertical: 4,
                                    ),
                                    decoration: BoxDecoration(
                                      color: e.color.withValues(alpha: 0.2),
                                      borderRadius: BorderRadius.circular(5),
                                      border: Border.all(
                                        color: e.color.withValues(alpha: 0.5),
                                      ),
                                    ),
                                    child: Text(
                                      '$t ${e.title}',
                                      maxLines: 2,
                                      overflow: TextOverflow.ellipsis,
                                      style: TextStyle(
                                        color: palette.text,
                                        fontSize: 11,
                                      ),
                                    ),
                                  ),
                                );
                              },
                            ),
                    ),
                  ],
                ),
              ),
            ),
          );
        }),
      ),
    );
  }
}

class _AgendaView extends ConsumerWidget {
  final CelestialThemePalette palette;
  final List<CalendarEvent> events;
  final List<CalendarInfo> calendars;
  final ValueChanged<CalendarEvent> onEventTap;

  const _AgendaView({
    required this.palette,
    required this.events,
    required this.calendars,
    required this.onEventTap,
  });

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final visibleCalIds = calendars
        .where((c) => c.isVisible)
        .map((c) => c.id)
        .toSet();
    final visibleEvents =
        events.where((e) => visibleCalIds.contains(e.calendarId)).toList()
          ..sort((a, b) => a.startTime.compareTo(b.startTime));

    if (visibleEvents.isEmpty) {
      return Center(
        child: Column(
          mainAxisAlignment: MainAxisAlignment.center,
          children: [
            Icon(
              Icons.event_note_rounded,
              size: 48,
              color: palette.muted.withValues(alpha: 0.5),
            ),
            const SizedBox(height: 12),
            Text(
              'No upcoming events scheduled',
              style: TextStyle(
                color: palette.text,
                fontSize: 16,
                fontWeight: FontWeight.w600,
              ),
            ),
            const SizedBox(height: 4),
            Text(
              'Click "+ New event" above to schedule an event in your local calendar.',
              style: TextStyle(color: palette.muted, fontSize: 13),
            ),
          ],
        ),
      );
    }

    // Group events by formatted date string
    final grouped = <String, List<CalendarEvent>>{};
    for (final e in visibleEvents) {
      final key = DateFormat('EEEE, MMMM d, y')
          .format(e.startTime)
          .toUpperCase();
      grouped.putIfAbsent(key, () => []).add(e);
    }

    return SingleChildScrollView(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            'Your upcoming schedule',
            style: TextStyle(
              color: palette.text,
              fontSize: 22,
              fontWeight: FontWeight.w700,
              letterSpacing: -0.3,
            ),
          ),
          const SizedBox(height: 20),

          ...grouped.entries.map((entry) {
            return Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  entry.key,
                  style: TextStyle(
                    color: palette.muted,
                    fontSize: 11,
                    fontWeight: FontWeight.w700,
                    letterSpacing: 1.1,
                  ),
                ),
                const SizedBox(height: 10),
                ...entry.value.map((e) {
                  final timeStr = e.isAllDay
                      ? 'All day'
                      : '${DateFormat('hh:mm a').format(e.startTime)} – ${DateFormat('hh:mm a').format(e.endTime)}';
                  final calName = calendars
                      .firstWhere(
                        (c) => c.id == e.calendarId,
                        orElse: () => const CalendarInfo(
                          id: '',
                          name: 'Calendar',
                          color: Colors.blue,
                        ),
                      )
                      .name;

                  return Padding(
                    padding: const EdgeInsets.only(bottom: 8),
                    child: GestureDetector(
                      onTap: () => onEventTap(e),
                      child: Container(
                        width: double.infinity,
                        padding: const EdgeInsets.symmetric(
                          horizontal: 20,
                          vertical: 14,
                        ),
                        decoration: BoxDecoration(
                          color: palette.content,
                          borderRadius: BorderRadius.circular(10),
                          border: Border.all(color: palette.border, width: 0.8),
                        ),
                        child: Row(
                          children: [
                            Container(
                              width: 10,
                              height: 10,
                              decoration: BoxDecoration(
                                color: e.color,
                                shape: BoxShape.circle,
                              ),
                            ),
                            const SizedBox(width: 14),
                            Text(
                              timeStr,
                              style: TextStyle(
                                color: palette.muted,
                                fontSize: 13,
                                fontWeight: FontWeight.w500,
                              ),
                            ),
                            const SizedBox(width: 24),
                            Expanded(
                              child: Column(
                                crossAxisAlignment: CrossAxisAlignment.start,
                                children: [
                                  Text(
                                    e.title,
                                    style: TextStyle(
                                      color: palette.text,
                                      fontSize: 14,
                                      fontWeight: FontWeight.w600,
                                    ),
                                  ),
                                  if (e.location != null &&
                                      e.location!.isNotEmpty)
                                    Text(
                                      e.location!,
                                      style: TextStyle(
                                        color: palette.muted,
                                        fontSize: 12,
                                      ),
                                    ),
                                ],
                              ),
                            ),
                            Text(
                              calName,
                              style: TextStyle(
                                color: palette.muted,
                                fontSize: 12.5,
                              ),
                            ),
                            const SizedBox(width: 8),
                            IconButton(
                              icon: const Icon(Icons.edit_outlined, size: 16),
                              tooltip: 'Edit event',
                              onPressed: () => onEventTap(e),
                            ),
                            IconButton(
                              icon: const Icon(
                                Icons.delete_outline_rounded,
                                size: 16,
                                color: Colors.redAccent,
                              ),
                              tooltip: 'Delete event',
                              onPressed: () => ref
                                  .read(calendarProvider.notifier)
                                  .deleteEvent(e.id),
                            ),
                          ],
                        ),
                      ),
                    ),
                  );
                }),
                const SizedBox(height: 16),
              ],
            );
          }),
        ],
      ),
    );
  }
}

class _CreateEventDialog extends ConsumerStatefulWidget {
  final DateTime? initialDate;
  final CalendarEvent? existingEvent;

  const _CreateEventDialog({this.initialDate, this.existingEvent});

  @override
  ConsumerState<_CreateEventDialog> createState() => _CreateEventDialogState();
}

class _CreateEventDialogState extends ConsumerState<_CreateEventDialog> {
  final _titleController = TextEditingController();
  final _locationController = TextEditingController();
  final _descriptionController = TextEditingController();

  late DateTime _selectedDate;
  TimeOfDay _startTime = const TimeOfDay(hour: 10, minute: 0);
  TimeOfDay _endTime = const TimeOfDay(hour: 11, minute: 0);
  bool _isAllDay = false;
  String? _selectedCalendarId;
  String? _errorText;
  bool _isSaving = false;

  bool get _isEditing => widget.existingEvent != null;

  @override
  void initState() {
    super.initState();
    final existing = widget.existingEvent;
    if (existing != null) {
      _titleController.text = existing.title;
      _locationController.text = existing.location ?? '';
      _descriptionController.text = existing.description ?? '';
      _selectedDate = DateTime(
        existing.startTime.year,
        existing.startTime.month,
        existing.startTime.day,
      );
      _startTime = TimeOfDay(
        hour: existing.startTime.hour,
        minute: existing.startTime.minute,
      );
      _endTime = TimeOfDay(
        hour: existing.endTime.hour,
        minute: existing.endTime.minute,
      );
      _isAllDay = existing.isAllDay;
      _selectedCalendarId = existing.calendarId;
    } else {
      _selectedDate = widget.initialDate ?? DateTime.now();
    }
  }

  @override
  void dispose() {
    _titleController.dispose();
    _locationController.dispose();
    _descriptionController.dispose();
    super.dispose();
  }

  Future<void> _handleSave() async {
    if (_isSaving) return;
    final title = _titleController.text.trim();
    if (title.isEmpty) {
      setState(() => _errorText = 'Please enter an event title.');
      return;
    }

    final calendars = ref.read(calendarProvider).calendars;
    final calId =
        _selectedCalendarId ??
        (calendars.isNotEmpty ? calendars.first.id : 'cal_default_personal');
    final cal = calendars.firstWhere(
      (c) => c.id == calId,
      orElse: () => const CalendarInfo(
        id: 'cal_default_personal',
        name: 'Personal',
        color: Color(0xFF38BDF8),
      ),
    );

    final startDateTime = DateTime(
      _selectedDate.year,
      _selectedDate.month,
      _selectedDate.day,
      _isAllDay ? 0 : _startTime.hour,
      _isAllDay ? 0 : _startTime.minute,
    );

    final endDateTime = DateTime(
      _selectedDate.year,
      _selectedDate.month,
      _selectedDate.day,
      _isAllDay ? 23 : _endTime.hour,
      _isAllDay ? 59 : _endTime.minute,
    );

    if (!_isAllDay && endDateTime.isBefore(startDateTime)) {
      setState(() => _errorText = 'End time must be after start time.');
      return;
    }

    setState(() {
      _isSaving = true;
      _errorText = null;
    });

    try {
      final event = CalendarEvent(
        id:
            widget.existingEvent?.id ??
            'evt_${DateTime.now().millisecondsSinceEpoch}',
        calendarId: calId,
        title: title,
        location: _locationController.text.trim().isEmpty
            ? null
            : _locationController.text.trim(),
        description: _descriptionController.text.trim().isEmpty
            ? null
            : _descriptionController.text.trim(),
        startTime: startDateTime,
        endTime: endDateTime,
        isAllDay: _isAllDay,
        color: cal.color,
      );

      if (_isEditing) {
        await ref.read(calendarProvider.notifier).updateEvent(event);
      } else {
        await ref.read(calendarProvider.notifier).addEvent(event);
      }
      if (mounted) Navigator.of(context).pop();
    } catch (e) {
      if (mounted) {
        setState(() {
          _isSaving = false;
          _errorText = 'Failed to save event: $e';
        });
      }
    }
  }

  Future<void> _handleDelete() async {
    final existing = widget.existingEvent;
    if (existing == null || _isSaving) return;
    setState(() => _isSaving = true);
    try {
      await ref.read(calendarProvider.notifier).deleteEvent(existing.id);
      if (mounted) Navigator.of(context).pop();
    } catch (e) {
      if (mounted) {
        setState(() {
          _isSaving = false;
          _errorText = 'Failed to delete event: $e';
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final calendars = ref.watch(calendarProvider).calendars;

    return Dialog(
      backgroundColor: Colors.transparent,
      child: Container(
        width: 500,
        padding: const EdgeInsets.all(28),
        decoration: BoxDecoration(
          color: palette.content,
          borderRadius: BorderRadius.circular(16),
          border: Border.all(color: palette.border, width: 1.0),
          boxShadow: [
            BoxShadow(
              color: Colors.black.withValues(alpha: 0.4),
              blurRadius: 32,
              offset: const Offset(0, 16),
            ),
          ],
        ),
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Row(
                children: [
                  Text(
                    _isEditing ? 'Edit Event' : 'New Event',
                    style: TextStyle(
                      color: palette.text,
                      fontSize: 18,
                      fontWeight: FontWeight.w700,
                    ),
                  ),
                  const Spacer(),
                  IconButton(
                    icon: Icon(
                      Icons.close_rounded,
                      size: 20,
                      color: palette.muted,
                    ),
                    onPressed: () => Navigator.of(context).pop(),
                  ),
                ],
              ),
              const SizedBox(height: 18),

              // Title Input
              TextField(
                controller: _titleController,
                autofocus: true,
                style: TextStyle(color: palette.text, fontSize: 14),
                decoration: InputDecoration(
                  labelText: 'Event Title',
                  labelStyle: TextStyle(color: palette.muted, fontSize: 13),
                  filled: true,
                  fillColor: palette.soft,
                  border: OutlineInputBorder(
                    borderRadius: BorderRadius.circular(8),
                    borderSide: BorderSide(color: palette.border),
                  ),
                  enabledBorder: OutlineInputBorder(
                    borderRadius: BorderRadius.circular(8),
                    borderSide: BorderSide(color: palette.border),
                  ),
                ),
              ),

              const SizedBox(height: 14),

              // Calendar Dropdown
              DropdownButtonFormField<String>(
                initialValue:
                    _selectedCalendarId ??
                    (calendars.isNotEmpty ? calendars.first.id : null),
                dropdownColor: palette.soft,
                decoration: InputDecoration(
                  labelText: 'Calendar',
                  labelStyle: TextStyle(color: palette.muted, fontSize: 13),
                  filled: true,
                  fillColor: palette.soft,
                  border: OutlineInputBorder(
                    borderRadius: BorderRadius.circular(8),
                    borderSide: BorderSide(color: palette.border),
                  ),
                  enabledBorder: OutlineInputBorder(
                    borderRadius: BorderRadius.circular(8),
                    borderSide: BorderSide(color: palette.border),
                  ),
                ),
                items: calendars.map((c) {
                  return DropdownMenuItem(
                    value: c.id,
                    child: Row(
                      children: [
                        Container(
                          width: 8,
                          height: 8,
                          decoration: BoxDecoration(
                            color: c.color,
                            shape: BoxShape.circle,
                          ),
                        ),
                        const SizedBox(width: 8),
                        Text(
                          c.name,
                          style: TextStyle(color: palette.text, fontSize: 13),
                        ),
                      ],
                    ),
                  );
                }).toList(),
                onChanged: (val) => setState(() => _selectedCalendarId = val),
              ),

              const SizedBox(height: 14),

              // Date & Time Row
              Row(
                children: [
                  Expanded(
                    child: OutlinedButton.icon(
                      icon: Icon(
                        Icons.calendar_today_rounded,
                        size: 14,
                        color: palette.text,
                      ),
                      label: Text(
                        DateFormat('MMM d, y').format(_selectedDate),
                        style: TextStyle(color: palette.text, fontSize: 12),
                      ),
                      style: OutlinedButton.styleFrom(
                        padding: const EdgeInsets.symmetric(vertical: 14),
                        side: BorderSide(color: palette.border),
                      ),
                      onPressed: () async {
                        final picked = await showDatePicker(
                          context: context,
                          initialDate: _selectedDate,
                          firstDate: DateTime(2020),
                          lastDate: DateTime(2035),
                        );
                        if (picked != null) {
                          setState(() => _selectedDate = picked);
                        }
                      },
                    ),
                  ),
                  const SizedBox(width: 10),
                  Expanded(
                    child: SwitchListTile(
                      title: Text(
                        'All day',
                        style: TextStyle(color: palette.text, fontSize: 12),
                      ),
                      value: _isAllDay,
                      contentPadding: EdgeInsets.zero,
                      onChanged: (val) => setState(() => _isAllDay = val),
                    ),
                  ),
                ],
              ),

              if (!_isAllDay) ...[
                const SizedBox(height: 10),
                Row(
                  children: [
                    Expanded(
                      child: OutlinedButton.icon(
                        icon: Icon(
                          Icons.access_time_rounded,
                          size: 14,
                          color: palette.text,
                        ),
                        label: Text(
                          'Start: ${_startTime.format(context)}',
                          style: TextStyle(color: palette.text, fontSize: 12),
                        ),
                        style: OutlinedButton.styleFrom(
                          padding: const EdgeInsets.symmetric(vertical: 12),
                          side: BorderSide(color: palette.border),
                        ),
                        onPressed: () async {
                          final picked = await showTimePicker(
                            context: context,
                            initialTime: _startTime,
                          );
                          if (picked != null) {
                            setState(() => _startTime = picked);
                          }
                        },
                      ),
                    ),
                    const SizedBox(width: 10),
                    Expanded(
                      child: OutlinedButton.icon(
                        icon: Icon(
                          Icons.access_time_filled_rounded,
                          size: 14,
                          color: palette.text,
                        ),
                        label: Text(
                          'End: ${_endTime.format(context)}',
                          style: TextStyle(color: palette.text, fontSize: 12),
                        ),
                        style: OutlinedButton.styleFrom(
                          padding: const EdgeInsets.symmetric(vertical: 12),
                          side: BorderSide(color: palette.border),
                        ),
                        onPressed: () async {
                          final picked = await showTimePicker(
                            context: context,
                            initialTime: _endTime,
                          );
                          if (picked != null) setState(() => _endTime = picked);
                        },
                      ),
                    ),
                  ],
                ),
              ],

              const SizedBox(height: 14),

              // Location Input
              TextField(
                controller: _locationController,
                style: TextStyle(color: palette.text, fontSize: 13),
                decoration: InputDecoration(
                  labelText: 'Location (optional)',
                  labelStyle: TextStyle(color: palette.muted, fontSize: 12),
                  filled: true,
                  fillColor: palette.soft,
                  border: OutlineInputBorder(
                    borderRadius: BorderRadius.circular(8),
                    borderSide: BorderSide(color: palette.border),
                  ),
                  enabledBorder: OutlineInputBorder(
                    borderRadius: BorderRadius.circular(8),
                    borderSide: BorderSide(color: palette.border),
                  ),
                ),
              ),

              const SizedBox(height: 12),

              // Description Input
              TextField(
                controller: _descriptionController,
                maxLines: 2,
                style: TextStyle(color: palette.text, fontSize: 13),
                decoration: InputDecoration(
                  labelText: 'Notes / Description (optional)',
                  labelStyle: TextStyle(color: palette.muted, fontSize: 12),
                  filled: true,
                  fillColor: palette.soft,
                  border: OutlineInputBorder(
                    borderRadius: BorderRadius.circular(8),
                    borderSide: BorderSide(color: palette.border),
                  ),
                  enabledBorder: OutlineInputBorder(
                    borderRadius: BorderRadius.circular(8),
                    borderSide: BorderSide(color: palette.border),
                  ),
                ),
              ),

              if (_errorText != null) ...[
                const SizedBox(height: 10),
                Text(
                  _errorText!,
                  style: const TextStyle(color: Colors.redAccent, fontSize: 12),
                ),
              ],

              const SizedBox(height: 20),

              // Buttons
              Row(
                children: [
                  if (_isEditing)
                    TextButton.icon(
                      onPressed: _isSaving ? null : _handleDelete,
                      icon: const Icon(
                        Icons.delete_outline_rounded,
                        size: 16,
                        color: Colors.redAccent,
                      ),
                      label: const Text(
                        'Delete',
                        style: TextStyle(color: Colors.redAccent),
                      ),
                    ),
                  const Spacer(),
                  TextButton(
                    onPressed: () => Navigator.of(context).pop(),
                    child: Text(
                      'Cancel',
                      style: TextStyle(color: palette.muted),
                    ),
                  ),
                  const SizedBox(width: 12),
                  ElevatedButton(
                    onPressed: _isSaving ? null : _handleSave,
                    style: ElevatedButton.styleFrom(
                      backgroundColor: palette.accent,
                      foregroundColor: palette.actionText,
                      shape: RoundedRectangleBorder(
                        borderRadius: BorderRadius.circular(8),
                      ),
                      padding: const EdgeInsets.symmetric(
                        horizontal: 20,
                        vertical: 12,
                      ),
                    ),
                    child: Text(
                      _isEditing ? 'Update Event' : 'Save Event',
                      style: const TextStyle(fontWeight: FontWeight.w600),
                    ),
                  ),
                ],
              ),
            ],
          ),
        ),
      ),
    );
  }
}
