import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import '../../core/calendar/calendar_sync_service.dart';
import '../../core/models/calendar_event.dart';
import '../../core/models/email_account.dart';
import '../../core/rust/native_mail_service.dart';
import '../mail/mail_provider.dart';

class CalendarInfo {
  final String id;
  final String? accountId;
  final String name;
  final Color color;
  final bool isVisible;

  const CalendarInfo({
    required this.id,
    this.accountId,
    required this.name,
    required this.color,
    this.isVisible = true,
  });

  CalendarInfo copyWith({bool? isVisible, String? name, Color? color}) {
    return CalendarInfo(
      id: id,
      accountId: accountId,
      name: name ?? this.name,
      color: color ?? this.color,
      isVisible: isVisible ?? this.isVisible,
    );
  }
}

class CalendarState {
  final DateTime currentMonth;
  final DateTime selectedDate;
  final CalendarViewType viewType;
  final List<CalendarInfo> calendars;
  final List<CalendarEvent> events;
  final bool isLoading;
  final bool isSyncing;
  final String? syncStatus;
  final List<CalendarSyncConflict> conflicts;
  final String? error;

  const CalendarState({
    required this.currentMonth,
    required this.selectedDate,
    this.viewType = CalendarViewType.month,
    this.calendars = const [],
    this.events = const [],
    this.isLoading = false,
    this.isSyncing = false,
    this.syncStatus,
    this.conflicts = const [],
    this.error,
  });

  CalendarState copyWith({
    DateTime? currentMonth,
    DateTime? selectedDate,
    CalendarViewType? viewType,
    List<CalendarInfo>? calendars,
    List<CalendarEvent>? events,
    bool? isLoading,
    bool? isSyncing,
    String? Function()? syncStatus,
    List<CalendarSyncConflict>? conflicts,
    String? Function()? error,
  }) {
    return CalendarState(
      currentMonth: currentMonth ?? this.currentMonth,
      selectedDate: selectedDate ?? this.selectedDate,
      viewType: viewType ?? this.viewType,
      calendars: calendars ?? this.calendars,
      events: events ?? this.events,
      isLoading: isLoading ?? this.isLoading,
      isSyncing: isSyncing ?? this.isSyncing,
      syncStatus: syncStatus != null ? syncStatus() : this.syncStatus,
      conflicts: conflicts ?? this.conflicts,
      error: error != null ? error() : this.error,
    );
  }
}

class CalendarNotifier extends Notifier<CalendarState> {
  @override
  CalendarState build() {
    final now = DateTime.now();
    final today = DateTime(now.year, now.month, now.day);
    final firstOfMonth = DateTime(now.year, now.month, 1);

    Future.microtask(() => initialize());

    return CalendarState(currentMonth: firstOfMonth, selectedDate: today);
  }

  Future<void> initialize() async {
    state = state.copyWith(isLoading: true);
    await loadCalendars();
    await loadEvents();
    state = state.copyWith(isLoading: false);
  }

  Future<void> loadCalendars() async {
    try {
      final raw = await NativeMailService.instance.getCalendars();
      final list = raw.map((map) {
        Color col = const Color(0xFF38BDF8);
        try {
          final cStr = (map['color'] as String? ?? '').replaceAll('#', '');
          if (cStr.length == 6) col = Color(int.parse('0xFF$cStr'));
        } catch (_) {}

        return CalendarInfo(
          id: map['id'] as String,
          accountId: map['account_id'] as String?,
          name: map['name'] as String,
          color: col,
          isVisible: map['is_visible'] as bool? ?? true,
        );
      }).toList();

      if (list.isEmpty) {
        // Fallback default calendars
        list.addAll([
          const CalendarInfo(id: 'cal_default_personal', name: 'Personal', color: Color(0xFF14B8A6), isVisible: true),
          const CalendarInfo(id: 'cal_default_work', name: 'Work', color: Color(0xFF3B82F6), isVisible: true),
          const CalendarInfo(id: 'cal_default_local', name: 'Local calendar', color: Color(0xFFA855F7), isVisible: true),
        ]);
      }

      state = state.copyWith(calendars: list, error: () => null);
    } catch (e) {
      debugPrint('[CalendarProvider] Load calendars error: $e');
      state = state.copyWith(error: () => 'Failed to load calendars: $e');
    }
  }

  Future<void> loadEvents() async {
    try {
      final start = state.currentMonth.subtract(const Duration(days: 10));
      final end = DateTime(state.currentMonth.year, state.currentMonth.month + 1, 15);

      final events = await NativeMailService.instance.getEvents(start, end);
      state = state.copyWith(events: events, error: () => null);
    } catch (e) {
      debugPrint('[CalendarProvider] Load events error: $e');
      state = state.copyWith(error: () => 'Failed to load events: $e');
    }
  }

  void setViewType(CalendarViewType type) {
    state = state.copyWith(viewType: type);
  }

  void nextPeriod() {
    switch (state.viewType) {
      case CalendarViewType.day:
        final nextDay = state.selectedDate.add(const Duration(days: 1));
        state = state.copyWith(
          selectedDate: nextDay,
          currentMonth: DateTime(nextDay.year, nextDay.month, 1),
        );
        break;
      case CalendarViewType.week:
        final nextWeek = state.selectedDate.add(const Duration(days: 7));
        state = state.copyWith(
          selectedDate: nextWeek,
          currentMonth: DateTime(nextWeek.year, nextWeek.month, 1),
        );
        break;
      case CalendarViewType.month:
      case CalendarViewType.agenda:
        final nextMonthDt = DateTime(state.currentMonth.year, state.currentMonth.month + 1, 1);
        state = state.copyWith(
          currentMonth: nextMonthDt,
          selectedDate: nextMonthDt,
        );
        break;
    }
    loadEvents();
  }

  void prevPeriod() {
    switch (state.viewType) {
      case CalendarViewType.day:
        final prevDay = state.selectedDate.subtract(const Duration(days: 1));
        state = state.copyWith(
          selectedDate: prevDay,
          currentMonth: DateTime(prevDay.year, prevDay.month, 1),
        );
        break;
      case CalendarViewType.week:
        final prevWeek = state.selectedDate.subtract(const Duration(days: 7));
        state = state.copyWith(
          selectedDate: prevWeek,
          currentMonth: DateTime(prevWeek.year, prevWeek.month, 1),
        );
        break;
      case CalendarViewType.month:
      case CalendarViewType.agenda:
        final prevMonthDt = DateTime(state.currentMonth.year, state.currentMonth.month - 1, 1);
        state = state.copyWith(
          currentMonth: prevMonthDt,
          selectedDate: prevMonthDt,
        );
        break;
    }
    loadEvents();
  }

  void nextMonth() => nextPeriod();
  void prevMonth() => prevPeriod();

  void selectDate(DateTime date) {
    final normalized = DateTime(date.year, date.month, date.day);
    state = state.copyWith(
      selectedDate: normalized,
      currentMonth: DateTime(normalized.year, normalized.month, 1),
    );
    loadEvents();
  }

  void goToToday() {
    final now = DateTime.now();
    final today = DateTime(now.year, now.month, now.day);
    final firstOfMonth = DateTime(now.year, now.month, 1);
    state = state.copyWith(currentMonth: firstOfMonth, selectedDate: today);
    loadEvents();
  }

  Future<void> toggleCalendar(String calendarId) async {
    final prevCalendars = state.calendars;
    CalendarInfo? target;
    final updated = state.calendars.map((c) {
      if (c.id == calendarId) {
        target = c.copyWith(isVisible: !c.isVisible);
        return target!;
      }
      return c;
    }).toList();

    state = state.copyWith(calendars: updated, error: () => null);
    if (target != null) {
      try {
        await NativeMailService.instance.saveCalendar(
          id: target!.id,
          accountId: target!.accountId,
          name: target!.name,
          color: '#${(target!.color.toARGB32() & 0xFFFFFF).toRadixString(16).padLeft(6, '0')}',
          isVisible: target!.isVisible,
        );
      } catch (e) {
        state = state.copyWith(
          calendars: prevCalendars,
          error: () => 'Failed to save calendar visibility: $e',
        );
      }
    }
  }

  EmailAccount? _findAccountForCalendar(String calendarId) {
    final cal = state.calendars.where((c) => c.id == calendarId).firstOrNull;
    if (cal?.accountId == null) return null;
    final accounts = ref.read(mailProvider).accounts;
    return accounts.where((a) => a.id == cal!.accountId).firstOrNull;
  }

  Future<void> syncAllCalendars() async {
    if (state.isSyncing) return;
    final accounts = ref.read(mailProvider).accounts.where((a) => a.isActive && a.hasCredentials).toList();
    if (accounts.isEmpty) {
      state = state.copyWith(syncStatus: () => 'No connected accounts for calendar sync.');
      return;
    }

    state = state.copyWith(isSyncing: true, syncStatus: () => 'Syncing calendars…', error: () => null);
    int totalPulled = 0;
    int totalDeleted = 0;
    final allConflicts = <CalendarSyncConflict>[];
    final errors = <String>[];

    for (final acc in accounts) {
      try {
        final report = await CalendarSyncService.instance.syncAccount(acc);
        totalPulled += report.pulled;
        totalDeleted += report.deleted;
        allConflicts.addAll(report.conflicts);
        errors.addAll(report.errors);
      } catch (e) {
        errors.add('${acc.displayName}: ${e.toString().replaceFirst('Exception: ', '')}');
      }
    }

    await loadCalendars();
    await loadEvents();

    state = state.copyWith(
      isSyncing: false,
      conflicts: allConflicts,
      syncStatus: () => errors.isEmpty
          ? 'Synced ($totalPulled updated, $totalDeleted removed)'
          : 'Sync finished with ${errors.length} error(s)',
      error: () => errors.isNotEmpty ? errors.first : null,
    );
  }

  Future<void> addEvent(CalendarEvent event) async {
    await NativeMailService.instance.saveEvent(event);
    final acc = _findAccountForCalendar(event.calendarId);
    if (acc != null) {
      try {
        await CalendarSyncService.instance.pushLocalUpsert(acc, event);
      } catch (e) {
        state = state.copyWith(error: () => 'Saved locally; remote push failed: $e');
      }
    }
    await loadEvents();
  }

  Future<void> updateEvent(CalendarEvent event) async {
    await NativeMailService.instance.saveEvent(event);
    final acc = _findAccountForCalendar(event.calendarId);
    if (acc != null) {
      try {
        await CalendarSyncService.instance.pushLocalUpsert(acc, event);
      } catch (e) {
        state = state.copyWith(error: () => 'Saved locally; remote push failed: $e');
      }
    }
    await loadEvents();
  }

  Future<void> deleteEvent(String id) async {
    final existing = state.events.where((e) => e.id == id).firstOrNull;
    await NativeMailService.instance.deleteEvent(id);
    if (existing != null) {
      final acc = _findAccountForCalendar(existing.calendarId);
      if (acc != null) {
        await CalendarSyncService.instance.pushLocalDelete(acc, id);
      }
    }
    await loadEvents();
  }
}

final calendarProvider = NotifierProvider<CalendarNotifier, CalendarState>(CalendarNotifier.new);
