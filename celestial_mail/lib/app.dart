import 'dart:async';
import 'dart:io';
import 'dart:math' as math;

import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:window_manager/window_manager.dart';

import 'core/notifications/notification_service.dart';
import 'core/shortcuts/shortcut_registry.dart';
import 'core/theme/celestial_colors.dart';
import 'core/theme/celestial_motion.dart';
import 'core/theme/theme_provider.dart';
import 'core/updates/update_service.dart';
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
import 'features/mail/execution_history_view.dart';
import 'features/mail/advanced_search_view.dart';
import 'features/mail/command_palette_dialog.dart';
import 'features/mail/mail_provider.dart';
import 'features/mail/rules_dialog.dart';
import 'features/mail/sync_monitor_panel.dart';
import 'features/accounts/account_setup_dialog.dart';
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
      themeAnimationDuration: CelestialMotion.theme,
      themeAnimationCurve: CelestialMotion.enter,
      theme: ThemeData(
        useMaterial3: true,
        brightness: Brightness.light,
        scaffoldBackgroundColor: Colors.transparent,
        fontFamily: 'Segoe UI',
        colorScheme: ColorScheme.fromSeed(
          seedColor: CelestialColors.lightAccent,
          brightness: Brightness.light,
        ).copyWith(surface: CelestialColors.lightContent),
        cardColor: CelestialColors.lightContent,
        dividerColor: CelestialColors.lightBorder,
        dividerTheme: const DividerThemeData(
          color: CelestialColors.lightBorder,
          thickness: 1,
        ),
        dialogTheme: DialogThemeData(
          backgroundColor: CelestialColors.lightContent,
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(14),
            side: const BorderSide(color: CelestialColors.lightBorder),
          ),
        ),
        popupMenuTheme: PopupMenuThemeData(
          color: CelestialColors.lightContent,
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(12),
            side: const BorderSide(color: CelestialColors.lightBorder),
          ),
        ),
        tooltipTheme: TooltipThemeData(
          decoration: BoxDecoration(
            color: const Color(0xFF1F2937),
            borderRadius: BorderRadius.circular(6),
          ),
          textStyle: const TextStyle(color: Colors.white, fontSize: 11.5),
        ),
        snackBarTheme: SnackBarThemeData(
          behavior: SnackBarBehavior.floating,
          backgroundColor: const Color(0xFF18191D),
          contentTextStyle: const TextStyle(color: Colors.white, fontSize: 12.5),
          shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(10)),
        ),
        inputDecorationTheme: InputDecorationTheme(
          filled: true,
          fillColor: CelestialColors.lightSearch,
          border: OutlineInputBorder(
            borderRadius: BorderRadius.circular(10),
            borderSide: const BorderSide(
              color: CelestialColors.lightSearchBorder,
            ),
          ),
          enabledBorder: OutlineInputBorder(
            borderRadius: BorderRadius.circular(10),
            borderSide: const BorderSide(
              color: CelestialColors.lightSearchBorder,
            ),
          ),
          focusedBorder: OutlineInputBorder(
            borderRadius: BorderRadius.circular(10),
            borderSide: const BorderSide(
              color: CelestialColors.lightAccent,
              width: 1.4,
            ),
          ),
        ),
        extensions: const [CelestialThemeVariant(isAmoled: false)],
      ),
      darkTheme: ThemeData(
        useMaterial3: true,
        brightness: Brightness.dark,
        scaffoldBackgroundColor: themeSettings.isAmoledBlack
            ? CelestialThemePalette.amoled.page
            : Colors.transparent,
        fontFamily: 'Segoe UI',
        colorScheme: ColorScheme.fromSeed(
          seedColor: CelestialColors.darkAccent,
          brightness: Brightness.dark,
        ).copyWith(
          surface: themeSettings.isAmoledBlack
              ? CelestialThemePalette.amoled.soft
              : CelestialColors.darkSurface,
        ),
        cardColor: themeSettings.isAmoledBlack
            ? CelestialThemePalette.amoled.soft
            : CelestialColors.darkSurface,
        dividerColor: themeSettings.isAmoledBlack
            ? CelestialThemePalette.amoled.border
            : CelestialColors.darkBorder,
        dividerTheme: DividerThemeData(
          color: themeSettings.isAmoledBlack
              ? CelestialThemePalette.amoled.border
              : CelestialColors.darkBorder,
          thickness: 1,
        ),
        dialogTheme: DialogThemeData(
          backgroundColor: themeSettings.isAmoledBlack
              ? const Color(0xFF0A0A0D)
              : CelestialColors.darkContent,
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(16),
            side: BorderSide(
              color: themeSettings.isAmoledBlack
                  ? const Color(0xFF24242C)
                  : CelestialColors.darkBorder,
            ),
          ),
        ),
        popupMenuTheme: PopupMenuThemeData(
          color: themeSettings.isAmoledBlack
              ? const Color(0xFF0A0A0D)
              : CelestialColors.darkContent,
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(12),
            side: BorderSide(
              color: themeSettings.isAmoledBlack
                  ? const Color(0xFF24242C)
                  : CelestialColors.darkBorder,
            ),
          ),
        ),
        tooltipTheme: TooltipThemeData(
          decoration: BoxDecoration(
            color: themeSettings.isAmoledBlack
                ? const Color(0xFF141418)
                : const Color(0xFF2A2D36),
            borderRadius: BorderRadius.circular(6),
            border: Border.all(
              color: themeSettings.isAmoledBlack
                  ? const Color(0xFF282830)
                  : Colors.transparent,
            ),
          ),
          textStyle: const TextStyle(color: Colors.white, fontSize: 11.5),
        ),
        snackBarTheme: SnackBarThemeData(
          behavior: SnackBarBehavior.floating,
          backgroundColor: themeSettings.isAmoledBlack
              ? const Color(0xFF121216)
              : const Color(0xFF23252E),
          contentTextStyle: const TextStyle(color: Colors.white, fontSize: 12.5),
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(10),
            side: BorderSide(
              color: themeSettings.isAmoledBlack
                  ? const Color(0xFF26262E)
                  : CelestialColors.darkBorder,
            ),
          ),
        ),
        inputDecorationTheme: InputDecorationTheme(
          filled: true,
          fillColor: themeSettings.isAmoledBlack
              ? CelestialThemePalette.amoled.search
              : CelestialColors.darkSearch,
          border: OutlineInputBorder(
            borderRadius: BorderRadius.circular(10),
            borderSide: BorderSide(
              color: themeSettings.isAmoledBlack
                  ? CelestialThemePalette.amoled.searchBorder
                  : CelestialColors.darkBorder,
            ),
          ),
          enabledBorder: OutlineInputBorder(
            borderRadius: BorderRadius.circular(10),
            borderSide: BorderSide(
              color: themeSettings.isAmoledBlack
                  ? CelestialThemePalette.amoled.searchBorder
                  : CelestialColors.darkBorder,
            ),
          ),
          focusedBorder: OutlineInputBorder(
            borderRadius: BorderRadius.circular(10),
            borderSide: const BorderSide(
              color: CelestialColors.darkAccent,
              width: 1.4,
            ),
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
      builder: (context) => const AccountSetupDialog(),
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
          unawaited(
            controller.applyErrorMode().whenComplete(() {
              if (mounted) setState(() {});
            }),
          );
        case StartupWindowMode.main:
          unawaited(
            controller.applyMainWindowMode().whenComplete(() {
              if (mounted) setState(() {});
            }),
          );
      }
    });
  }

  Future<void> _createNewLocalProfile() async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (dialogCtx) => AlertDialog(
        backgroundColor: CelestialThemePalette.of(dialogCtx).content,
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
        ?currentPath,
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
          builder: (ctx) => const AccountSetupDialog(),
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

    final controller = StartupWindowController.instance;
    final viewportSize = MediaQuery.sizeOf(context);
    final isWaitingForMainResize =
        isReady &&
        (controller.currentMode == StartupWindowMode.splash ||
            controller.currentMode == StartupWindowMode.error ||
            viewportSize.width < 640 ||
            viewportSize.height < 420);
    final showWorkspace = isReady && !isWaitingForMainResize;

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
        : showWorkspace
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
              : showWorkspace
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
          builder: (ctx) => const AccountSetupDialog(),
        );
      });
    }

    Widget contentBody;
    Object contentKey;
    switch (navState.currentSection) {
      case NavSection.mail:
        if (mailState.isComposeOpen) {
          contentBody = const ComposeView();
          contentKey = 'mail-compose';
        } else if (mailState.isAdvancedSearchOpen) {
          contentBody = const AdvancedSearchView();
          contentKey = 'mail-search';
        } else {
          contentBody = const _MailPanelsLayout();
          contentKey = 'mail-main';
        }
        break;

      case NavSection.rules:
        contentBody = const RulesWorkspaceView();
        contentKey = 'rules';
        break;

      case NavSection.executionHistory:
        contentBody = const ExecutionHistoryView();
        contentKey = 'history';
        break;

      case NavSection.settings:
        contentBody = const SettingsView();
        contentKey = 'settings';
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
              if (msg != null) {
                ref.read(mailProvider.notifier).deleteMessage(msg.id);
              }
              return null;
            },
          ),
          ArchiveMessageIntent: CallbackAction<ArchiveMessageIntent>(
            onInvoke: (_) {
              final msg = ref.read(mailProvider).selectedMessage;
              if (msg != null) {
                ref.read(mailProvider.notifier).archiveMessage(msg.id);
              }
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
              if (msg != null) {
                ref.read(mailProvider.notifier).markAsRead(msg.id, !msg.isRead);
              }
              return null;
            },
          ),
          ToggleStarIntent: CallbackAction<ToggleStarIntent>(
            onInvoke: (_) {
              final msg = ref.read(mailProvider).selectedMessage;
              if (msg != null) {
                ref.read(mailProvider.notifier).toggleStar(msg.id);
              }
              return null;
            },
          ),
        },
        child: CallbackShortcuts(
          bindings: {
            const SingleActivator(
              LogicalKeyboardKey.keyP,
              control: true,
              shift: true,
            ): () {
              showDialog(
                context: context,
                barrierColor: Colors.black.withValues(alpha: 0.6),
                builder: (_) => const CommandPaletteDialog(),
              );
            },
          },
          child: Focus(
            autofocus: true,
            child: Scaffold(
            backgroundColor: Colors.transparent,
            body: WallpaperScrim(
              child: Column(
                children: [
                  // 1. Unified Compact Header (Brand icon, Search, Sync, Layout, Filter, Notifications & Window Controls)
                  const ActionHeaderBar(),

                  // 1b. Non-intrusive signed OTA update notification banner
                  const _UpdateNotificationBanner(),

                  // 2. Main Three-Pane Workspace (Left Sidebar + Right Workspace Column)
                  Expanded(
                    child: Row(
                      children: [
                        // Left Workspace Sidebar
                        const SidebarNavigation(),

                        // Right Workspace Column
                        Expanded(
                          child: CelestialPageTransition(
                            transitionKey: contentKey,
                            child: contentBody,
                          ),
                        ),
                      ],
                    ),
                  ),

                  // 3. Bottom Status Bar & Expandable Sync / Speed Monitor
                  const SyncStatusBarArea(),
                ],
              ),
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

class _UpdateNotificationBanner extends ConsumerWidget {
  const _UpdateNotificationBanner();

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final updateState = ref.watch(updateServiceProvider);
    final show = updateState.showBanner;
    final st = updateState.status;
    final palette = CelestialThemePalette.of(context);
    final notifier = ref.read(updateServiceProvider.notifier);

    return AnimatedSize(
      duration: CelestialMotion.resolve(context, CelestialMotion.normal),
      curve: CelestialMotion.enter,
      alignment: Alignment.topCenter,
      child: show
          ? Container(
              width: double.infinity,
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 7),
              decoration: BoxDecoration(
                color: palette.isAmoled
                    ? const Color(0xFF0A0F1A)
                    : palette.accent.withValues(alpha: 0.12),
                border: Border(
                  bottom: BorderSide(
                    color: palette.accent.withValues(alpha: 0.35),
                  ),
                ),
              ),
              child: Row(
                children: [
                  Icon(
                    st.phase == 'install_failed'
                        ? Icons.error_outline_rounded
                        : st.isReadyToInstall
                        ? Icons.verified_rounded
                        : Icons.system_update_alt_rounded,
                    size: 16,
                    color: st.phase == 'install_failed'
                        ? const Color(0xFFEF4444)
                        : palette.accent,
                  ),
                  const SizedBox(width: 8),
                  Expanded(
                    child: Text(
                      st.phase == 'install_failed'
                          ? 'Previous update failed: ${st.lastError ?? st.message}'
                          : st.isReadyToInstall
                          ? 'CELESTIAL Mail ${st.availableVersion ?? ''} is verified and ready to install.'
                          : 'CELESTIAL Mail ${st.availableVersion ?? ''} is available on the ${st.channel} channel.',
                      style: TextStyle(
                        color: palette.text,
                        fontSize: 12,
                        fontWeight: FontWeight.w500,
                      ),
                    ),
                  ),
                  TextButton(
                    onPressed: notifier.deferUpdate,
                    child: Text(
                      'Later',
                      style: TextStyle(
                        color: palette.textSecondary,
                        fontSize: 11.5,
                      ),
                    ),
                  ),
                  const SizedBox(width: 4),
                  FilledButton(
                    style: FilledButton.styleFrom(
                      backgroundColor: st.phase == 'install_failed'
                          ? const Color(0xFFEF4444)
                          : palette.accent,
                      padding: const EdgeInsets.symmetric(
                        horizontal: 12,
                        vertical: 4,
                      ),
                      minimumSize: const Size(0, 26),
                    ),
                    onPressed: st.phase == 'install_failed'
                        ? notifier.checkForUpdates
                        : st.isReadyToInstall
                        ? () => notifier.installUpdate(restartAfter: true)
                        : notifier.downloadUpdate,
                    child: Text(
                      st.phase == 'install_failed'
                          ? 'Retry Check'
                          : st.isReadyToInstall
                          ? 'Install & Restart'
                          : 'Download',
                      style: const TextStyle(fontSize: 11.5),
                    ),
                  ),
                  const SizedBox(width: 4),
                  IconButton(
                    iconSize: 15,
                    splashRadius: 14,
                    tooltip: 'Dismiss',
                    onPressed: notifier.dismissBanner,
                    icon: Icon(Icons.close_rounded, color: palette.muted),
                  ),
                ],
              ),
            )
          : const SizedBox.shrink(),
    );
  }
}

class _MailPanelsLayout extends ConsumerStatefulWidget {
  const _MailPanelsLayout();

  @override
  ConsumerState<_MailPanelsLayout> createState() => _MailPanelsLayoutState();
}

class _MailPanelsLayoutState extends ConsumerState<_MailPanelsLayout> {
  double? _customListWidth;
  double? _customBottomListFraction;
  bool _isResizing = false;

  double _defaultListWidth(double availableWidth) {
    if (availableWidth >= 1400) {
      return (availableWidth * 0.26).clamp(340.0, 440.0);
    }
    if (availableWidth >= 1100) {
      return (availableWidth * 0.31).clamp(320.0, 410.0);
    }
    return (availableWidth * 0.34).clamp(296.0, 370.0);
  }

  @override
  Widget build(BuildContext context) {
    final mailState = ref.watch(mailProvider);
    final palette = CelestialThemePalette.of(context);

    if (mailState.isFocusedReadingOpen) {
      return const ReadingPaneView();
    }

    if (!mailState.isReadingPaneVisible ||
        mailState.readingPaneLayout == 'Hidden') {
      return const MessageListView();
    }

    return LayoutBuilder(
      builder: (context, constraints) {
        final availW = constraints.maxWidth.isFinite
            ? constraints.maxWidth
            : 1000.0;
        final availH = constraints.maxHeight.isFinite
            ? constraints.maxHeight
            : 700.0;

        if (mailState.readingPaneLayout == 'Bottom') {
          final double minListH = availH >= 520 ? 220.0 : math.min(220.0, availH * 0.38);
          final double minPaneH = availH >= 520 ? 260.0 : math.min(260.0, availH * 0.42);
          final maxListH = math.max(minListH, availH - minPaneH - 5);
          final defaultListH = (availH * 0.43).clamp(minListH, maxListH);
          final listH = _customBottomListFraction != null
              ? (_customBottomListFraction! * availH).clamp(minListH, maxListH)
              : defaultListH;

          return Column(
            children: [
              SizedBox(height: listH, child: const MessageListView()),
              _PaneSplitter(
                axis: Axis.horizontal,
                palette: palette,
                isActive: _isResizing,
                onDragStart: () => setState(() => _isResizing = true),
                onDragEnd: () => setState(() => _isResizing = false),
                onDragDelta: (delta) {
                  setState(() {
                    final next = (listH + delta).clamp(minListH, maxListH);
                    _customBottomListFraction = next / math.max(1.0, availH);
                  });
                },
                onDoubleTap: () =>
                    setState(() => _customBottomListFraction = null),
              ),
              const Expanded(child: ReadingPaneView()),
            ],
          );
        }

        // Right split (default desktop layout)
        const double splitterWidth = 4.0;
        final double minReadingWidth = availW >= 820
            ? 440.0
            : math.min(340.0, availW * 0.52);
        final double minListWidth = availW >= 820
            ? 296.0
            : math.min(260.0, math.max(160.0, availW * 0.36));
        final double maxListWidth = math.max(
          minListWidth,
          math.min(480.0, availW - minReadingWidth - splitterWidth),
        );

        final targetWidth = _customListWidth ?? _defaultListWidth(availW);
        final listWidth = targetWidth.clamp(minListWidth, maxListWidth);

        return Row(
          children: [
            SizedBox(width: listWidth, child: const MessageListView()),
            _PaneSplitter(
              axis: Axis.vertical,
              palette: palette,
              isActive: _isResizing,
              onDragStart: () => setState(() => _isResizing = true),
              onDragEnd: () => setState(() => _isResizing = false),
              onDragDelta: (delta) {
                setState(() {
                  _customListWidth =
                      (listWidth + delta).clamp(minListWidth, maxListWidth);
                });
              },
              onDoubleTap: () => setState(() => _customListWidth = null),
            ),
            const Expanded(child: ReadingPaneView()),
          ],
        );
      },
    );
  }
}

class _PaneSplitter extends StatefulWidget {
  final Axis axis;
  final CelestialThemePalette palette;
  final bool isActive;
  final VoidCallback onDragStart;
  final VoidCallback onDragEnd;
  final ValueChanged<double> onDragDelta;
  final VoidCallback onDoubleTap;

  const _PaneSplitter({
    required this.axis,
    required this.palette,
    required this.isActive,
    required this.onDragStart,
    required this.onDragEnd,
    required this.onDragDelta,
    required this.onDoubleTap,
  });

  @override
  State<_PaneSplitter> createState() => _PaneSplitterState();
}

class _PaneSplitterState extends State<_PaneSplitter> {
  bool _isHovered = false;

  @override
  Widget build(BuildContext context) {
    final isVertical = widget.axis == Axis.vertical;
    final highlighted = _isHovered || widget.isActive;
    final lineColor = highlighted
        ? widget.palette.accent.withValues(alpha: 0.7)
        : widget.palette.border;

    return MouseRegion(
      cursor: isVertical
          ? SystemMouseCursors.resizeColumn
          : SystemMouseCursors.resizeRow,
      onEnter: (_) => setState(() => _isHovered = true),
      onExit: (_) => setState(() => _isHovered = false),
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onDoubleTap: widget.onDoubleTap,
        onHorizontalDragStart: isVertical ? (_) => widget.onDragStart() : null,
        onHorizontalDragEnd: isVertical ? (_) => widget.onDragEnd() : null,
        onHorizontalDragUpdate:
            isVertical ? (d) => widget.onDragDelta(d.delta.dx) : null,
        onVerticalDragStart: !isVertical ? (_) => widget.onDragStart() : null,
        onVerticalDragEnd: !isVertical ? (_) => widget.onDragEnd() : null,
        onVerticalDragUpdate:
            !isVertical ? (d) => widget.onDragDelta(d.delta.dy) : null,
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 120),
          width: isVertical ? 4 : double.infinity,
          height: isVertical ? double.infinity : 4,
          color: highlighted
              ? widget.palette.accent.withValues(alpha: 0.12)
              : Colors.transparent,
          alignment: Alignment.center,
          child: Container(
            width: isVertical ? (highlighted ? 1.5 : 1.0) : double.infinity,
            height: isVertical ? double.infinity : (highlighted ? 1.5 : 1.0),
            color: lineColor,
          ),
        ),
      ),
    );
  }
}
