import 'dart:async';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:window_manager/window_manager.dart';

import 'core/notifications/notification_service.dart';
import 'core/shortcuts/shortcut_registry.dart';
import 'core/theme/celestial_colors.dart';
import 'core/theme/theme_provider.dart';
import 'core/widgets/wallpaper_scrim.dart';
import 'core/widgets/custom_title_bar.dart';
import 'core/widgets/startup_screen.dart';
import 'core/widgets/startup_window_controller.dart';
import 'core/rust/native_mail_service.dart';
import 'features/navigation/sidebar_navigation.dart';
import 'features/navigation/navigation_provider.dart';
import 'features/mail/message_list_view.dart';
import 'features/mail/reading_pane_view.dart';
import 'features/mail/compose_view.dart';
import 'features/mail/advanced_search_view.dart';
import 'features/mail/mail_provider.dart';
import 'features/mail/sync_monitor_panel.dart';
import 'features/accounts/add_account_dialog.dart';
import 'features/calendar/calendar_view.dart';
import 'features/contacts/contacts_view.dart';
import 'features/tasks/tasks_view.dart';
import 'features/settings/settings_view.dart';

class CelestialMailApp extends ConsumerWidget {
  final List<String> initialArgs;
  const CelestialMailApp({super.key, this.initialArgs = const []});

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final themeSettings = ref.watch(themeSettingsProvider);

    return MaterialApp(
      title: 'CELESTIAL Mail',
      debugShowCheckedModeBanner: false,
      themeMode: themeSettings.themeMode,
      theme: ThemeData(
        useMaterial3: true,
        brightness: Brightness.light,
        scaffoldBackgroundColor: Colors.transparent,
        fontFamily: 'Segoe UI',
        colorScheme: ColorScheme.fromSeed(
          seedColor: CelestialColors.lightAccent,
          brightness: Brightness.light,
        ),
        extensions: const [CelestialThemeVariant(isAmoled: false)],
      ),
      darkTheme: ThemeData(
        useMaterial3: true,
        brightness: Brightness.dark,
        scaffoldBackgroundColor: themeSettings.isAmoledBlack
            ? const Color(0xFF000000)
            : Colors.transparent,
        fontFamily: 'Segoe UI',
        colorScheme:
            ColorScheme.fromSeed(
              seedColor: CelestialColors.darkAccent,
              brightness: Brightness.dark,
            ).copyWith(
              surface: themeSettings.isAmoledBlack
                  ? const Color(0xFF080808)
                  : CelestialColors.darkSurface,
            ),
        cardColor: themeSettings.isAmoledBlack
            ? const Color(0xFF080808)
            : CelestialColors.darkSurface,
        dialogTheme: DialogThemeData(
          backgroundColor: themeSettings.isAmoledBlack
              ? const Color(0xFF080808)
              : CelestialColors.darkSurface,
        ),
        inputDecorationTheme: InputDecorationTheme(
          filled: true,
          fillColor: themeSettings.isAmoledBlack
              ? const Color(0xFF080808)
              : CelestialColors.darkSearch,
          enabledBorder: const OutlineInputBorder(
            borderSide: BorderSide(color: Color(0xFF202020)),
          ),
        ),
        extensions: [
          CelestialThemeVariant(isAmoled: themeSettings.isAmoledBlack),
        ],
      ),
      home: CelestialMainScaffold(initialArgs: initialArgs),
    );
  }
}

class CelestialMainScaffold extends ConsumerStatefulWidget {
  final List<String> initialArgs;
  const CelestialMainScaffold({super.key, this.initialArgs = const []});

  @override
  ConsumerState<CelestialMainScaffold> createState() =>
      _CelestialMainScaffoldState();
}

class _CelestialMainScaffoldState extends ConsumerState<CelestialMainScaffold> {
  bool _didPromptInitialAccount = false;

  Future<void> _openRecoveryAccountSetup() async {
    await StartupWindowController.instance.applyMainWindowMode();
    if (!mounted) return;
    await showDialog<void>(
      context: context,
      barrierDismissible: true,
      barrierColor: Colors.black.withValues(alpha: 0.65),
      builder: (context) => const AddAccountDialog(),
    );
    if (!mounted) return;
    if (ref.read(mailProvider).startupError != null) {
      await StartupWindowController.instance.applyErrorMode();
    }
  }

  StartupWindowMode? _scheduledWindowMode;

  void _scheduleWindowMode(StartupWindowMode mode) {
    if (_scheduledWindowMode == mode) return;
    _scheduledWindowMode = mode;

    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || _scheduledWindowMode != mode) return;
      final controller = StartupWindowController.instance;
      switch (mode) {
        case StartupWindowMode.none:
          return;
        case StartupWindowMode.splash:
          unawaited(controller.applySplashMode());
        case StartupWindowMode.error:
          unawaited(controller.applyErrorMode());
        case StartupWindowMode.main:
          unawaited(controller.applyMainWindowMode());
      }
    });
  }

  Future<void> _createNewLocalProfile() async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        backgroundColor: const Color(0xFF080808),
        title: const Text('Create a new local profile?'),
        content: const Text(
          'A separate, empty storage directory and database will be created. Your current mail profile and credentials will not be deleted or overwritten.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context, false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(context, true),
            child: const Text('Continue'),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;

    final service = NativeMailService.instance;
    if (!service.isEngineLoaded) {
      throw StateError(
        'The mail engine must be repaired before a new local profile can initialize. Existing storage will remain unchanged.',
      );
    }
    final parent = await service.pickLocalDirectory();
    if (parent == null || !mounted) return;
    final stamp = DateTime.now().toUtc().millisecondsSinceEpoch;
    final profilePath = '$parent\\CELESTIAL Mail - Profile $stamp';
    final profileDirectory = Directory(profilePath);
    if (await profileDirectory.exists()) {
      throw StateError('The selected new profile directory already exists.');
    }
    final currentPath =
        service.storageRoot ?? service.recoverableExistingStoragePath;
    if (currentPath != null &&
        Directory(currentPath).absolute.path.toLowerCase() ==
            profileDirectory.absolute.path.toLowerCase()) {
      throw StateError('A new profile must use a separate storage directory.');
    }

    await profileDirectory.create(recursive: true);
    final appData = Platform.environment['APPDATA'];
    if (appData != null && appData.isNotEmpty) {
      final registry = File('$appData\\CelestialMail\\profiles.txt');
      await registry.parent.create(recursive: true);
      final existing = registry.existsSync()
          ? await registry.readAsLines()
          : <String>[];
      final paths = <String>{
        if (currentPath != null) currentPath,
        ...existing,
        profileDirectory.absolute.path,
      };
      await registry.writeAsString(paths.join('\n'), flush: true);
    }

    await service.restartWithStoragePath(profileDirectory.path);
  }

  @override
  void initState() {
    super.initState();
    NotificationService.instance.onNotificationClick = (messageId) {
      try {
        final win = WindowManager.instance.getCurrent();
        win?.show();
        win?.focus();
      } catch (_) {}
      ref.read(navigationProvider.notifier).setSection(NavSection.mail);
      ref.read(mailProvider.notifier).openMessageById(messageId);
    };
    if (widget.initialArgs.contains('--add-account')) {
      _didPromptInitialAccount = true;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        showDialog(
          context: context,
          barrierDismissible: true,
          barrierColor: Colors.black.withValues(alpha: 0.6),
          builder: (ctx) => const AddAccountDialog(),
        );
      });
    } else if (widget.initialArgs.contains('--settings')) {
      _didPromptInitialAccount = true;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        ref.read(navigationProvider.notifier).setSection(NavSection.settings);
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final mailState = ref.watch(mailProvider);
    final isReady =
        mailState.startupError == null &&
        mailState.isInitialLoadDone &&
        !mailState.isStartupInitializing;

    final targetWindowMode = mailState.startupError != null
        ? StartupWindowMode.error
        : isReady
        ? StartupWindowMode.main
        : StartupWindowMode.splash;
    _scheduleWindowMode(targetWindowMode);

    final Widget page = mailState.startupError != null
        ? StartupErrorScreen(
            error: mailState.startupError!,
            onRetry: () =>
                ref.read(mailProvider.notifier).retryStartupMigration(),
            onRepairEngine: () async {
              await NativeMailService.instance.repairNativeEngine();
              if (!mounted) return;
              await ref.read(mailProvider.notifier).retryStartupMigration();
            },
            onOpenStorage: (path) =>
                ref.read(mailProvider.notifier).openStorageForRecovery(path),
            onActivateNativeEngine: (path) async {
              await NativeMailService.instance.activateValidatedNativeEngine(
                path,
              );
              if (!mounted) return;
              await ref.read(mailProvider.notifier).retryStartupMigration();
            },
            onCreateLocalProfile: _createNewLocalProfile,
            onCreateAccount: _openRecoveryAccountSetup,
          )
        : isReady
        ? _buildWorkspace(context, ref, mailState)
        : StartupLoadingScreen(stage: mailState.startupStage);

    return AnimatedSwitcher(
      duration: const Duration(milliseconds: 350),
      switchInCurve: Curves.easeOutCubic,
      switchOutCurve: Curves.easeInCubic,
      child: KeyedSubtree(
        key: ValueKey(
          mailState.startupError != null
              ? 'startup-error'
              : isReady
              ? 'workspace'
              : 'startup-loading',
        ),
        child: page,
      ),
    );
  }

  Widget _buildWorkspace(
    BuildContext context,
    WidgetRef ref,
    MailState mailState,
  ) {
    final navState = ref.watch(navigationProvider);

    if (mailState.isInitialLoadDone &&
        mailState.accounts.isEmpty &&
        !_didPromptInitialAccount &&
        navState.currentSection == NavSection.mail) {
      _didPromptInitialAccount = true;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted) return;
        showDialog(
          context: context,
          barrierDismissible: true,
          barrierColor: Colors.black.withValues(alpha: 0.65),
          builder: (ctx) => const AddAccountDialog(),
        );
      });
    }

    Widget contentBody;
    switch (navState.currentSection) {
      case NavSection.mail:
        if (mailState.isComposeOpen) {
          contentBody = const ComposeView();
        } else if (mailState.isAdvancedSearchOpen) {
          contentBody = const AdvancedSearchView();
        } else {
          contentBody = const _MailPanelsLayout();
        }
        break;

      case NavSection.calendar:
        contentBody = const CalendarView();
        break;

      case NavSection.contacts:
        contentBody = const ContactsView();
        break;

      case NavSection.tasks:
        contentBody = const TasksView();
        break;

      case NavSection.settings:
        contentBody = const SettingsView();
        break;
    }

    final shortcutBindings = ref.watch(shortcutProvider).bindings;
    final shortcutsMap = <ShortcutActivator, Intent>{
      for (final entry in shortcutBindings.entries)
        entry.value: _intentForAction(entry.key),
    };

    bool isEditingText() {
      final widget = FocusManager.instance.primaryFocus?.context?.widget;
      return widget is EditableText;
    }

    void openReplyCompose({required bool replyAll}) {
      final msg = ref.read(mailProvider).selectedMessage;
      if (msg == null) return;
      final account = ref.read(mailProvider).activeAccount;
      final subj = msg.subject.toLowerCase().startsWith('re:')
          ? msg.subject
          : 'Re: ${msg.subject}';
      final cc = replyAll
          ? [
              ...msg.toRecipients.where(
                (a) =>
                    a.toLowerCase() != account.emailAddress.toLowerCase() &&
                    a.toLowerCase() != msg.senderAddress.toLowerCase(),
              ),
              ...msg.ccRecipients.where(
                (a) => a.toLowerCase() != account.emailAddress.toLowerCase(),
              ),
            ].join(', ')
          : '';
      ref.read(navigationProvider.notifier).setSection(NavSection.mail);
      ref
          .read(mailProvider.notifier)
          .setComposeOpen(
            true,
            prefill: ComposeDraftPrefill(
              accountId: msg.accountId,
              to: msg.senderAddress,
              cc: cc,
              subject: subj,
              bodyText: '\n\n> ${msg.bodyText.replaceAll('\n', '\n> ')}',
            ),
          );
    }

    void openForwardCompose() {
      final msg = ref.read(mailProvider).selectedMessage;
      if (msg == null) return;
      final subj = msg.subject.toLowerCase().startsWith('fwd:')
          ? msg.subject
          : 'Fwd: ${msg.subject}';
      ref.read(navigationProvider.notifier).setSection(NavSection.mail);
      ref
          .read(mailProvider.notifier)
          .setComposeOpen(
            true,
            prefill: ComposeDraftPrefill(
              accountId: msg.accountId,
              subject: subj,
              bodyText:
                  '\n\n---------- Forwarded message ---------\nFrom: ${msg.senderName} <${msg.senderAddress}>\nSubject: ${msg.subject}\n\n${msg.bodyText}',
            ),
          );
    }

    void stepMessage(int delta) {
      final st = ref.read(mailProvider);
      final list = st.filteredMessages;
      if (list.isEmpty) return;
      final curIdx = st.selectedMessage == null
          ? -1
          : list.indexWhere((m) => m.id == st.selectedMessage!.id);
      final nextIdx = curIdx == -1
          ? (delta > 0 ? 0 : list.length - 1)
          : (curIdx + delta).clamp(0, list.length - 1);
      ref.read(mailProvider.notifier).selectMessage(list[nextIdx]);
    }

    return Shortcuts(
      shortcuts: shortcutsMap,
      child: Actions(
        actions: <Type, Action<Intent>>{
          NewMailIntent: CallbackAction<NewMailIntent>(
            onInvoke: (_) {
              ref.read(navigationProvider.notifier).setSection(NavSection.mail);
              ref.read(mailProvider.notifier).setComposeOpen(true);
              return null;
            },
          ),
          ReplyIntent: CallbackAction<ReplyIntent>(
            onInvoke: (_) {
              openReplyCompose(replyAll: false);
              return null;
            },
          ),
          ReplyAllIntent: CallbackAction<ReplyAllIntent>(
            onInvoke: (_) {
              openReplyCompose(replyAll: true);
              return null;
            },
          ),
          ForwardIntent: CallbackAction<ForwardIntent>(
            onInvoke: (_) {
              openForwardCompose();
              return null;
            },
          ),
          DeleteMessageIntent: CallbackAction<DeleteMessageIntent>(
            onInvoke: (_) {
              if (isEditingText()) return null;
              final msg = ref.read(mailProvider).selectedMessage;
              if (msg != null)
                ref.read(mailProvider.notifier).deleteMessage(msg.id);
              return null;
            },
          ),
          ArchiveMessageIntent: CallbackAction<ArchiveMessageIntent>(
            onInvoke: (_) {
              final msg = ref.read(mailProvider).selectedMessage;
              if (msg != null)
                ref.read(mailProvider.notifier).archiveMessage(msg.id);
              return null;
            },
          ),
          FocusSearchIntent: CallbackAction<FocusSearchIntent>(
            onInvoke: (_) {
              ref.read(mailProvider.notifier).closeCompose();
              ref.read(mailProvider.notifier).closeAdvancedSearch();
              ref.read(navigationProvider.notifier).requestSearchFocus();
              return null;
            },
          ),
          SendReceiveIntent: CallbackAction<SendReceiveIntent>(
            onInvoke: (_) {
              ref.read(mailProvider.notifier).triggerSendReceive();
              return null;
            },
          ),
          NextMessageIntent: CallbackAction<NextMessageIntent>(
            onInvoke: (_) {
              if (isEditingText()) return null;
              stepMessage(1);
              return null;
            },
          ),
          PreviousMessageIntent: CallbackAction<PreviousMessageIntent>(
            onInvoke: (_) {
              if (isEditingText()) return null;
              stepMessage(-1);
              return null;
            },
          ),
          ToggleReadIntent: CallbackAction<ToggleReadIntent>(
            onInvoke: (_) {
              final msg = ref.read(mailProvider).selectedMessage;
              if (msg != null)
                ref.read(mailProvider.notifier).markAsRead(msg.id, !msg.isRead);
              return null;
            },
          ),
          ToggleStarIntent: CallbackAction<ToggleStarIntent>(
            onInvoke: (_) {
              final msg = ref.read(mailProvider).selectedMessage;
              if (msg != null)
                ref.read(mailProvider.notifier).toggleStar(msg.id);
              return null;
            },
          ),
        },
        child: Focus(
          autofocus: true,
          child: Scaffold(
            backgroundColor: Colors.transparent,
            body: WallpaperScrim(
              child: Column(
                children: [
                  // 1. Frameless Windows 11 Title Bar (Top 36px)
                  const WindowTitleBar(),

                  // 2. Action Header Bar (52px: 'New message' + Search box + Utilities)
                  const ActionHeaderBar(),

                  // 3. Main Workspace Row (Sidebar + Active Workspace)
                  Expanded(
                    child: Row(
                      children: [
                        // Left Workspace Sidebar (Width: 220px)
                        const SidebarNavigation(),

                        // Active Workspace Area
                        Expanded(child: contentBody),
                      ],
                    ),
                  ),

                  // 4. Bottom Status Bar & Expandable Sync / Speed Monitor
                  const SyncStatusBarArea(),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }

  Intent _intentForAction(ShortcutActionId id) {
    switch (id) {
      case ShortcutActionId.newMail:
        return const NewMailIntent();
      case ShortcutActionId.reply:
        return const ReplyIntent();
      case ShortcutActionId.replyAll:
        return const ReplyAllIntent();
      case ShortcutActionId.forward:
        return const ForwardIntent();
      case ShortcutActionId.deleteMessage:
        return const DeleteMessageIntent();
      case ShortcutActionId.archiveMessage:
        return const ArchiveMessageIntent();
      case ShortcutActionId.search:
        return const FocusSearchIntent();
      case ShortcutActionId.sendReceive:
        return const SendReceiveIntent();
      case ShortcutActionId.nextMessage:
        return const NextMessageIntent();
      case ShortcutActionId.previousMessage:
        return const PreviousMessageIntent();
      case ShortcutActionId.toggleRead:
        return const ToggleReadIntent();
      case ShortcutActionId.toggleStar:
        return const ToggleStarIntent();
    }
  }
}

class _MailPanelsLayout extends ConsumerWidget {
  const _MailPanelsLayout();

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final mailState = ref.watch(mailProvider);

    if (!mailState.isReadingPaneVisible ||
        mailState.readingPaneLayout == 'Hidden') {
      // Reading pane hidden
      return const MessageListView();
    }

    if (mailState.readingPaneLayout == 'Bottom') {
      return Column(
        children: const [
          Expanded(flex: 5, child: MessageListView()),
          Expanded(flex: 6, child: ReadingPaneView()),
        ],
      );
    }

    return Row(
      children: const [
        // Middle Email List (Width: 380px)
        MessageListView(),

        // Right Reading Pane (Expanded)
        Expanded(child: ReadingPaneView()),
      ],
    );
  }
}
