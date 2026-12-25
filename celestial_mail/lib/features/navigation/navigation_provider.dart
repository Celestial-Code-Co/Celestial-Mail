import 'package:flutter_riverpod/flutter_riverpod.dart';

enum NavSection { mail, contacts, calendar, tasks, rules, executionHistory, settings }

class NavigationState {
  final NavSection currentSection;
  final bool isSidebarExpanded;
  final String requestedSettingsTab;
  final int searchFocusTick;

  const NavigationState({
    this.currentSection = NavSection.mail,
    this.isSidebarExpanded = true,
    this.requestedSettingsTab = 'general',
    this.searchFocusTick = 0,
  });

  NavigationState copyWith({
    NavSection? currentSection,
    bool? isSidebarExpanded,
    String? requestedSettingsTab,
    int? searchFocusTick,
  }) {
    return NavigationState(
      currentSection: currentSection ?? this.currentSection,
      isSidebarExpanded: isSidebarExpanded ?? this.isSidebarExpanded,
      requestedSettingsTab: requestedSettingsTab ?? this.requestedSettingsTab,
      searchFocusTick: searchFocusTick ?? this.searchFocusTick,
    );
  }
}

class NavigationNotifier extends Notifier<NavigationState> {
  @override
  NavigationState build() => const NavigationState();

  void setSection(NavSection section, {String? settingsTab}) {
    state = state.copyWith(
      currentSection: section,
      requestedSettingsTab: settingsTab ?? state.requestedSettingsTab,
    );
  }

  void openSettings({String tab = 'general'}) {
    state = state.copyWith(
      currentSection: NavSection.settings,
      requestedSettingsTab: tab,
    );
  }

  void requestSearchFocus() {
    state = state.copyWith(
      currentSection: NavSection.mail,
      searchFocusTick: state.searchFocusTick + 1,
    );
  }

  void toggleSidebar() {
    state = state.copyWith(isSidebarExpanded: !state.isSidebarExpanded);
  }
}

final navigationProvider =
    NotifierProvider<NavigationNotifier, NavigationState>(
      NavigationNotifier.new,
    );
