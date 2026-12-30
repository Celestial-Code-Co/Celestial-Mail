import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../../core/models/sync_status.dart';
import '../../core/theme/celestial_colors.dart';
import '../../core/theme/theme_provider.dart';
import '../navigation/navigation_provider.dart';
import '../accounts/sync_diagnostics_dialog.dart';
import 'mail_provider.dart';

/// Compact bottom status bar + expandable Synchronization & Network Monitor panel.
class SyncStatusBarArea extends ConsumerWidget {
  const SyncStatusBarArea({super.key});

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final palette = CelestialThemePalette.of(context);
    final mailState = ref.watch(mailProvider);
    final progress = mailState.syncProgress;
    final probe = mailState.internetSpeedProbe ?? progress.internetSpeedTest;

    final isError =
        mailState.notifySyncErrors && mailState.syncConnectionState.isError;
    final isCancelled =
        mailState.syncConnectionState == SyncConnectionState.cancelled;
    final dotColor = mailState.notifySyncErrors
        ? _statusDotColor(mailState.syncConnectionState, palette)
        : palette.statusOnline;
    final fraction = progress.progressFraction;

    final themeSettings = ref.watch(themeSettingsProvider);
    final statusBarBg = themeSettings.panelColor(
      palette,
      palette.page,
      showWallpaperInArea: true,
    );
    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        if (mailState.isSyncMonitorExpanded) const _SyncMonitorExpandedPanel(),

        // Compact bottom status bar (Height: 26px)
        Container(
          height: 26,
          padding: const EdgeInsets.symmetric(horizontal: 14),
          decoration: BoxDecoration(
            color: statusBarBg,
            border: Border(top: BorderSide(color: palette.border, width: 0.8)),
          ),
          child: Row(
            children: [
              // Left side: Network/monitor toggle & real measured metrics
              MouseRegion(
                cursor: SystemMouseCursors.click,
                child: GestureDetector(
                  onTap: () =>
                      ref.read(mailProvider.notifier).toggleSyncMonitor(),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Icon(
                        mailState.isSyncMonitorExpanded
                            ? Icons.keyboard_arrow_down_rounded
                            : Icons.keyboard_arrow_up_rounded,
                        size: 15,
                        color: palette.muted,
                      ),
                      const SizedBox(width: 4),
                      Text(
                        'Sync & Network',
                        style: TextStyle(
                          color: palette.muted,
                          fontSize: 10.5,
                          fontWeight: FontWeight.w500,
                        ),
                      ),
                      if (progress.mailLatencyMs != null) ...[
                        const SizedBox(width: 8),
                        _CompactBadge(
                          text: '${progress.mailLatencyMs} ms',
                          palette: palette,
                        ),
                      ],
                      if (probe != null &&
                          probe.enabled &&
                          probe.downloadMbps != null) ...[
                        const SizedBox(width: 6),
                        _CompactBadge(
                          text:
                              'Net ${SyncProgressSnapshot.formatMbps(probe.downloadMbps)}',
                          palette: palette,
                        ),
                      ],
                    ],
                  ),
                ),
              ),

              const Spacer(),

              // Active sync inline compact progress & throughput
              if (mailState.isSyncing) ...[
                if (progress.messagesDiscovered > 0)
                  Padding(
                    padding: const EdgeInsets.only(right: 8),
                    child: TweenAnimationBuilder<int>(
                      tween: IntTween(
                        begin: progress.messagesDownloaded,
                        end: progress.messagesDownloaded,
                      ),
                      duration: const Duration(milliseconds: 220),
                      curve: Curves.easeOutCubic,
                      builder: (context, downloaded, child) => Text(
                        '$downloaded/${progress.messagesDiscovered}',
                        style: TextStyle(
                          color: palette.textSecondary,
                          fontSize: 10.5,
                          fontWeight: FontWeight.w600,
                          fontFeatures: const [FontFeature.tabularFigures()],
                        ),
                      ),
                    ),
                  ),
                SizedBox(
                  width: 72,
                  height: 4,
                  child: ClipRRect(
                    borderRadius: BorderRadius.circular(2),
                    child: TweenAnimationBuilder<double>(
                      tween: Tween<double>(
                        begin: 0,
                        end: (fraction ?? 0).clamp(0.0, 1.0),
                      ),
                      duration: const Duration(milliseconds: 260),
                      curve: Curves.easeOutCubic,
                      builder: (context, value, child) => LinearProgressIndicator(
                        value: value,
                        backgroundColor: palette.border,
                        valueColor: AlwaysStoppedAnimation<Color>(palette.accent),
                      ),
                    ),
                  ),
                ),
                const SizedBox(width: 8),
                _CompactBadge(
                  text: SyncProgressSnapshot.formatThroughput(
                    progress.currentBytesPerSec,
                  ),
                  palette: palette,
                  highlight: true,
                ),
                if (progress.estimatedRemainingMs != null) ...[
                  const SizedBox(width: 6),
                  Text(
                    'ETA ${SyncProgressSnapshot.formatDurationClock(progress.estimatedRemainingMs!)}',
                    style: TextStyle(
                      color: palette.muted,
                      fontSize: 10.5,
                      fontFeatures: const [FontFeature.tabularFigures()],
                    ),
                  ),
                ],
                const SizedBox(width: 8),
                Tooltip(
                  message: 'Cancel synchronization',
                  child: MouseRegion(
                    cursor: SystemMouseCursors.click,
                    child: GestureDetector(
                      onTap: progress.cancellationRequested
                          ? null
                          : () => ref.read(mailProvider.notifier).cancelSync(),
                      child: Container(
                        padding: const EdgeInsets.symmetric(
                          horizontal: 6,
                          vertical: 1,
                        ),
                        decoration: BoxDecoration(
                          color: Colors.redAccent.withValues(alpha: 0.14),
                          borderRadius: BorderRadius.circular(4),
                          border: Border.all(
                            color: Colors.redAccent.withValues(alpha: 0.4),
                            width: 0.6,
                          ),
                        ),
                        child: Text(
                          progress.cancellationRequested
                              ? 'Cancelling'
                              : 'Cancel',
                          style: const TextStyle(
                            color: Colors.redAccent,
                            fontSize: 9.5,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
                const SizedBox(width: 10),
              ],

              // Pause / Resume Sync toggle pill
              Tooltip(
                message: mailState.isSyncPaused
                    ? 'Resume background sync'
                    : 'Pause background sync',
                child: MouseRegion(
                  cursor: SystemMouseCursors.click,
                  child: GestureDetector(
                    onTap: () {
                      final notifier = ref.read(mailProvider.notifier);
                      if (mailState.isSyncPaused) {
                        notifier.resumeSync();
                      } else {
                        notifier.pauseSync();
                      }
                    },
                    child: Container(
                      margin: const EdgeInsets.only(right: 10),
                      padding: const EdgeInsets.symmetric(
                        horizontal: 6,
                        vertical: 1,
                      ),
                      decoration: BoxDecoration(
                        color: mailState.isSyncPaused
                            ? Colors.amber.withValues(alpha: 0.16)
                            : palette.border.withValues(alpha: 0.35),
                        borderRadius: BorderRadius.circular(4),
                        border: Border.all(
                          color: mailState.isSyncPaused
                              ? Colors.amber.withValues(alpha: 0.5)
                              : palette.border,
                          width: 0.6,
                        ),
                      ),
                      child: Text(
                        mailState.isSyncPaused ? 'Resume' : 'Pause',
                        style: TextStyle(
                          color: mailState.isSyncPaused
                              ? Colors.amber
                              : palette.muted,
                          fontSize: 9.5,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                    ),
                  ),
                ),
              ),

              // Right side: Connection status dot & message
              MouseRegion(
                cursor: SystemMouseCursors.click,
                child: GestureDetector(
                  onTap: () =>
                      ref.read(mailProvider.notifier).toggleSyncMonitor(),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Container(
                        width: 6,
                        height: 6,
                        decoration: BoxDecoration(
                          shape: BoxShape.circle,
                          color: dotColor,
                        ),
                      ),
                      const SizedBox(width: 6),
                      ConstrainedBox(
                        constraints: const BoxConstraints(maxWidth: 340),
                        child: Text(
                          mailState.syncStatus,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: TextStyle(
                            color: isError
                                ? Colors.redAccent
                                : (isCancelled ? Colors.amber : palette.muted),
                            fontSize: 10.5,
                            fontWeight: FontWeight.w400,
                          ),
                        ),
                      ),
                      if (mailState.accounts.isNotEmpty) ...[
                        const SizedBox(width: 8),
                        TextButton(
                          style: TextButton.styleFrom(
                            minimumSize: Size.zero,
                            padding: const EdgeInsets.symmetric(horizontal: 6),
                            tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                            foregroundColor: palette.accent,
                          ),
                          onPressed: () => showDialog<void>(
                            context: context,
                            barrierColor: Colors.black.withValues(alpha: 0.65),
                            builder: (_) => SyncDiagnosticsDialog(
                              accounts: mailState.accounts,
                            ),
                          ),
                          child: const Text(
                            'View Sync Details',
                            style: TextStyle(fontSize: 10),
                          ),
                        ),
                      ],
                    ],
                  ),
                ),
              ),
            ],
          ),
        ),
      ],
    );
  }

  Color _statusDotColor(
    SyncConnectionState state,
    CelestialThemePalette palette,
  ) {
    switch (state) {
      case SyncConnectionState.upToDate:
        return palette.statusOnline;
      case SyncConnectionState.connecting:
      case SyncConnectionState.synchronizing:
      case SyncConnectionState.partiallySynchronized:
      case SyncConnectionState.cancelled:
        return Colors.amber;
      case SyncConnectionState.authenticationRequired:
      case SyncConnectionState.synchronizationFailed:
        return Colors.redAccent;
      case SyncConnectionState.notConnected:
      case SyncConnectionState.offline:
      case SyncConnectionState.syncPaused:
        return palette.muted;
    }
  }
}

class _CompactBadge extends StatelessWidget {
  final String text;
  final CelestialThemePalette palette;
  final bool highlight;

  const _CompactBadge({
    required this.text,
    required this.palette,
    this.highlight = false,
  });

  @override
  Widget build(BuildContext context) {
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1),
      decoration: BoxDecoration(
        color: highlight
            ? palette.accent.withValues(alpha: 0.14)
            : palette.soft,
        borderRadius: BorderRadius.circular(4),
        border: Border.all(
          color: highlight
              ? palette.accent.withValues(alpha: 0.35)
              : palette.border,
          width: 0.6,
        ),
      ),
      child: Text(
        text,
        style: TextStyle(
          color: highlight ? palette.accent : palette.textSecondary,
          fontSize: 9.8,
          fontWeight: FontWeight.w600,
          fontFeatures: const [FontFeature.tabularFigures()],
        ),
      ),
    );
  }
}

class _SyncMonitorExpandedPanel extends ConsumerWidget {
  const _SyncMonitorExpandedPanel();

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final palette = CelestialThemePalette.of(context);
    final mailState = ref.watch(mailProvider);
    final p = mailState.syncProgress;
    final probe = mailState.internetSpeedProbe ?? p.internetSpeedTest;
    final isError =
        mailState.syncConnectionState.isError || p.phase == SyncPhase.failed;
    final isCancelled =
        mailState.syncConnectionState == SyncConnectionState.cancelled ||
        p.phase == SyncPhase.cancelled;
    final isPartial =
        !mailState.isSyncing &&
        mailState.syncConnectionState ==
            SyncConnectionState.partiallySynchronized;
    final isDone =
        !mailState.isSyncing &&
        !isPartial &&
        (mailState.syncConnectionState == SyncConnectionState.upToDate ||
            p.phase == SyncPhase.completed);

    final Color phaseColor;
    if (isError) {
      phaseColor = Colors.redAccent;
    } else if (isCancelled || isPartial) {
      phaseColor = Colors.amber;
    } else if (mailState.isSyncing) {
      phaseColor = palette.accent;
    } else if (isDone) {
      phaseColor = palette.statusOnline;
    } else {
      phaseColor = palette.muted;
    }

    final phaseLabel = mailState.isSyncing
        ? p.phase.label
        : (isError
              ? 'Synchronization failed'
              : (isCancelled
                    ? 'Synchronization cancelled'
                    : (isPartial
                          ? 'Partially complete'
                          : (isDone
                                ? 'Synchronization completed'
                                : p.phase.label))));

    final progressValue = mailState.isSyncing
        ? p.progressFraction
        : (isDone ? 1.0 : p.progressFraction);

    final String etaLabel;
    if (!mailState.isSyncing) {
      etaLabel = '--:--';
    } else if (p.estimatedRemainingMs != null) {
      etaLabel = SyncProgressSnapshot.formatDurationClock(
        p.estimatedRemainingMs!,
      );
    } else {
      etaLabel = 'Calculating…';
    }

    return Container(
      width: double.infinity,
      padding: const EdgeInsets.fromLTRB(16, 12, 16, 12),
      decoration: BoxDecoration(
        color: palette.surface,
        border: Border(top: BorderSide(color: palette.border, width: 1.0)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        mainAxisSize: MainAxisSize.min,
        children: [
          // Header Row
          Row(
            children: [
              Container(
                width: 8,
                height: 8,
                decoration: BoxDecoration(
                  shape: BoxShape.circle,
                  color: phaseColor,
                ),
              ),
              const SizedBox(width: 8),
              Text(
                phaseLabel,
                style: TextStyle(
                  color: isError ? Colors.redAccent : palette.text,
                  fontSize: 12.5,
                  fontWeight: FontWeight.w700,
                ),
              ),
              if (p.accountName != null) ...[
                const SizedBox(width: 8),
                _CompactBadge(
                  text: p.protocol != null
                      ? '${p.accountName!} · ${p.protocol!.toUpperCase()}'
                      : p.accountName!,
                  palette: palette,
                ),
              ],
              if (p.currentFolder != null && mailState.isSyncing) ...[
                const SizedBox(width: 6),
                _CompactBadge(text: p.currentFolder!, palette: palette),
              ],
              const Spacer(),
              if (mailState.isSyncing)
                OutlinedButton.icon(
                  onPressed: p.cancellationRequested
                      ? null
                      : () => ref.read(mailProvider.notifier).cancelSync(),
                  icon: const Icon(Icons.stop_circle_outlined, size: 14),
                  label: Text(
                    p.cancellationRequested ? 'Cancelling…' : 'Cancel Sync',
                  ),
                  style: OutlinedButton.styleFrom(
                    foregroundColor: Colors.redAccent,
                    side: BorderSide(
                      color: Colors.redAccent.withValues(alpha: 0.5),
                    ),
                    padding: const EdgeInsets.symmetric(
                      horizontal: 10,
                      vertical: 6,
                    ),
                    minimumSize: Size.zero,
                    tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                    textStyle: const TextStyle(
                      fontSize: 11,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                )
              else
                PopupMenuButton<String>(
                  tooltip: 'Choose accounts to send and receive',
                  onSelected: (accountId) {
                    if (accountId == '__all_accounts__') {
                      ref
                          .read(mailProvider.notifier)
                          .triggerSendReceive(allAccounts: true);
                    } else {
                      ref
                          .read(mailProvider.notifier)
                          .triggerSendReceive(accountId: accountId);
                    }
                  },
                  itemBuilder: (context) => [
                    const PopupMenuItem<String>(
                      value: '__all_accounts__',
                      child: Row(
                        children: [
                          Icon(Icons.sync_rounded, size: 16),
                          SizedBox(width: 8),
                          Text('Send & Receive All Accounts'),
                        ],
                      ),
                    ),
                    if (mailState.accounts.any((account) => account.isActive))
                      const PopupMenuDivider(),
                    ...mailState.accounts
                        .where((account) => account.isActive)
                        .map(
                          (account) => PopupMenuItem<String>(
                            value: account.id,
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Text(account.displayName),
                                Text(
                                  '${account.emailAddress} · ${account.providerLabel} · ${account.syncState.label}',
                                  style: TextStyle(
                                    color: palette.muted,
                                    fontSize: 10.5,
                                  ),
                                ),
                              ],
                            ),
                          ),
                        ),
                  ],
                  child: Container(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 10,
                      vertical: 6,
                    ),
                    decoration: BoxDecoration(
                      border: Border.all(
                        color: palette.accent.withValues(alpha: 0.4),
                      ),
                      borderRadius: BorderRadius.circular(6),
                    ),
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Icon(
                          Icons.sync_rounded,
                          size: 14,
                          color: palette.accent,
                        ),
                        const SizedBox(width: 6),
                        Text(
                          'Send & Receive',
                          style: TextStyle(
                            color: palette.accent,
                            fontSize: 11,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                        const SizedBox(width: 4),
                        Icon(
                          Icons.arrow_drop_down_rounded,
                          size: 16,
                          color: palette.accent,
                        ),
                      ],
                    ),
                  ),
                ),
              const SizedBox(width: 8),
              IconButton(
                icon: Icon(Icons.close_rounded, size: 16, color: palette.muted),
                padding: EdgeInsets.zero,
                constraints: const BoxConstraints(minWidth: 26, minHeight: 26),
                tooltip: 'Collapse monitor',
                onPressed: () => ref
                    .read(mailProvider.notifier)
                    .setSyncMonitorExpanded(false),
              ),
            ],
          ),

          const SizedBox(height: 8),

          // Progress Bar
          ClipRRect(
            borderRadius: BorderRadius.circular(3),
            child: TweenAnimationBuilder<double>(
              tween: Tween<double>(
                begin: 0,
                end: mailState.isSyncing ? (progressValue ?? 0) : (isDone ? 1.0 : 0.0),
              ),
              duration: const Duration(milliseconds: 300),
              curve: Curves.easeOutCubic,
              builder: (context, value, child) => LinearProgressIndicator(
                value: value.clamp(0.0, 1.0),
                minHeight: 5,
                backgroundColor: palette.soft,
                valueColor: AlwaysStoppedAnimation<Color>(phaseColor),
              ),
            ),
          ),

          if (isError &&
              (mailState.syncErrors.isNotEmpty ||
                  (p.errorMessage ?? '').isNotEmpty)) ...[
            const SizedBox(height: 8),
            Container(
              width: double.infinity,
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
              decoration: BoxDecoration(
                color: Colors.redAccent.withValues(alpha: 0.1),
                borderRadius: BorderRadius.circular(6),
                border: Border.all(
                  color: Colors.redAccent.withValues(alpha: 0.35),
                ),
              ),
              child: Text(
                mailState.syncErrors.isNotEmpty
                    ? mailState.syncErrors.join(' · ')
                    : (p.errorMessage ?? 'Synchronization failed'),
                style: const TextStyle(color: Colors.redAccent, fontSize: 11),
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
              ),
            ),
          ],

          const SizedBox(height: 10),

          // Two Telemetry Cards Side-by-Side
          Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              // Left Card: Email Download Statistics
              Expanded(
                child: Container(
                  padding: const EdgeInsets.all(14),
                  decoration: BoxDecoration(
                    color: palette.soft,
                    borderRadius: BorderRadius.circular(12),
                    border: Border.all(color: palette.border),
                  ),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Row(
                        children: [
                          Icon(
                            Icons.sync_rounded,
                            size: 14,
                            color: palette.accent,
                          ),
                          const SizedBox(width: 7),
                          Text(
                            'EMAIL SYNCHRONIZATION PROGRESS',
                            style: TextStyle(
                              color: palette.textSecondary,
                              fontSize: 10,
                              fontWeight: FontWeight.w700,
                              letterSpacing: 0.7,
                            ),
                          ),
                        ],
                      ),
                      const SizedBox(height: 6),
                      Wrap(
                        spacing: 22,
                        runSpacing: 10,
                        children: [
                          _MetricCell(
                            label: 'Messages',
                            value:
                                '${p.messagesDownloaded} / ${p.messagesDiscovered}',
                            palette: palette,
                          ),
                          _MetricCell(
                            label: 'Remaining',
                            value: '${p.messagesRemaining}',
                            palette: palette,
                          ),
                          _MetricCell(
                            label: 'Failed',
                            value: '${p.failedMessages}',
                            palette: palette,
                            error: p.failedMessages > 0,
                          ),
                          _MetricCell(
                            label: 'Retried',
                            value: '${p.retriedMessages}',
                            palette: palette,
                            highlight: p.retriedMessages > 0,
                          ),
                          _MetricCell(
                            label: 'Messages/sec',
                            value: p.messagesPerSecond.toStringAsFixed(2),
                            palette: palette,
                          ),
                          _MetricCell(
                            label: 'Download speed',
                            value: SyncProgressSnapshot.formatThroughput(
                              p.currentBytesPerSec,
                            ),
                            palette: palette,
                            highlight:
                                mailState.isSyncing && p.currentBytesPerSec > 0,
                          ),
                          _MetricCell(
                            label: 'Average speed',
                            value: SyncProgressSnapshot.formatThroughput(
                              p.averageBytesPerSec,
                            ),
                            palette: palette,
                          ),
                          _MetricCell(
                            label: 'Speed limit',
                            value: p.downloadSpeedLimitBytesPerSec > 0
                                ? SyncProgressSnapshot.formatThroughput(
                                    p.downloadSpeedLimitBytesPerSec.toDouble(),
                                  )
                                : 'Unlimited',
                            palette: palette,
                          ),
                          _MetricCell(
                            label: 'Transferred',
                            value: SyncProgressSnapshot.formatBytes(
                              p.totalBytesDownloaded,
                            ),
                            palette: palette,
                          ),
                          _MetricCell(
                            label: 'Remaining bytes',
                            value: p.remainingBytes != null
                                ? SyncProgressSnapshot.formatBytes(p.remainingBytes!)
                                : 'Measuring',
                            palette: palette,
                          ),
                          _MetricCell(
                            label: 'Last network request',
                            value: p.networkRequestDurationMs > 0
                                ? '${p.networkRequestDurationMs} ms'
                                : '--',
                            palette: palette,
                          ),
                          _MetricCell(
                            label: 'Elapsed',
                            value: SyncProgressSnapshot.formatDurationClock(
                              p.elapsedMs,
                            ),
                            palette: palette,
                          ),
                          _MetricCell(
                            label: 'Estimated remaining',
                            value: etaLabel,
                            palette: palette,
                          ),
                          _MetricCell(
                            label: 'Latest message',
                            value: p.latestMessageTimestampMs != null
                                ? _formatTimestamp(p.latestMessageTimestampMs!)
                                : '--',
                            palette: palette,
                          ),
                          _MetricCell(
                            label: 'Phase',
                            value: phaseLabel,
                            palette: palette,
                          ),
                        ],
                      ),
                    ],
                  ),
                ),
              ),

              const SizedBox(width: 12),

              // Right Card: Live Network & Controlled Internet Speed Monitor
              Expanded(
                child: Container(
                  padding: const EdgeInsets.all(14),
                  decoration: BoxDecoration(
                    color: palette.soft,
                    borderRadius: BorderRadius.circular(12),
                    border: Border.all(color: palette.border),
                  ),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Row(
                        children: [
                          Icon(
                            Icons.wifi_tethering_rounded,
                            size: 14,
                            color: palette.accent,
                          ),
                          const SizedBox(width: 7),
                          Text(
                            'NETWORK & SPEED MONITOR',
                            style: TextStyle(
                              color: palette.textSecondary,
                              fontSize: 10,
                              fontWeight: FontWeight.w700,
                              letterSpacing: 0.7,
                            ),
                          ),
                          const Spacer(),
                          if (mailState.speedTestEnabled &&
                              mailState.speedTestDownloadUrl.trim().isNotEmpty)
                            MouseRegion(
                              cursor: SystemMouseCursors.click,
                              child: GestureDetector(
                                onTap: mailState.isMeasuringSpeed
                                    ? null
                                    : () => ref
                                          .read(mailProvider.notifier)
                                          .runSpeedTest(),
                                child: Text(
                                  mailState.isMeasuringSpeed
                                      ? 'Testing…'
                                      : 'Test Internet Speed',
                                  style: TextStyle(
                                    color: palette.accent,
                                    fontSize: 10.5,
                                    fontWeight: FontWeight.w600,
                                  ),
                                ),
                              ),
                            )
                          else
                            MouseRegion(
                              cursor: SystemMouseCursors.click,
                              child: GestureDetector(
                                onTap: () => ref
                                    .read(navigationProvider.notifier)
                                    .openSettings(tab: 'network'),
                                child: Text(
                                  'Configure Speed Test',
                                  style: TextStyle(
                                    color: palette.accent,
                                    fontSize: 10.5,
                                    fontWeight: FontWeight.w600,
                                  ),
                                ),
                              ),
                            ),
                        ],
                      ),
                      const SizedBox(height: 6),
                      Wrap(
                        spacing: 22,
                        runSpacing: 10,
                        children: [
                          _MetricCell(
                            label: 'Connection status',
                            value: mailState.isSyncing
                                ? p.connectionStatus
                                : mailState.syncConnectionState.label,
                            palette: palette,
                          ),
                          _MetricCell(
                            label: 'Mail throughput',
                            value:
                                '${SyncProgressSnapshot.formatThroughput(p.currentBytesPerSec)} (${SyncProgressSnapshot.formatMbps(p.mailDownloadMbps)})',
                            palette: palette,
                          ),
                          _MetricCell(
                            label: 'Network latency',
                            value: (probe?.latencyMs ?? p.mailLatencyMs) != null
                                ? '${probe?.latencyMs ?? p.mailLatencyMs} ms'
                                : 'Not measured',
                            palette: palette,
                          ),
                          _MetricCell(
                            label: 'Internet download',
                            value: !mailState.speedTestEnabled
                                ? 'Disabled'
                                : (probe?.isRunning == true
                                      ? 'Measuring…'
                                      : (probe?.downloadMbps != null
                                            ? SyncProgressSnapshot.formatMbps(
                                                probe!.downloadMbps,
                                              )
                                            : 'Not measured')),
                            palette: palette,
                          ),
                          _MetricCell(
                            label: 'Internet upload',
                            value: !mailState.speedTestEnabled
                                ? 'Disabled'
                                : (probe?.isRunning == true
                                      ? 'Measuring…'
                                      : SyncProgressSnapshot.formatMbps(
                                          probe?.uploadMbps,
                                        )),
                            palette: palette,
                          ),
                        ],
                      ),
                      if (probe?.error != null && probe!.error!.isNotEmpty) ...[
                        const SizedBox(height: 4),
                        Text(
                          'Speed probe: ${probe.error}',
                          style: const TextStyle(
                            color: Colors.redAccent,
                            fontSize: 10,
                          ),
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                        ),
                      ],
                    ],
                  ),
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }

  static String _formatTimestamp(int ms) {
    final dt = DateTime.fromMillisecondsSinceEpoch(ms).toLocal();
    String two(int v) => v.toString().padLeft(2, '0');
    return '${dt.year}-${two(dt.month)}-${two(dt.day)} ${two(dt.hour)}:${two(dt.minute)}';
  }
}

class _MetricCell extends StatelessWidget {
  final String label;
  final String value;
  final CelestialThemePalette palette;
  final bool highlight;
  final bool error;

  const _MetricCell({
    required this.label,
    required this.value,
    required this.palette,
    this.highlight = false,
    this.error = false,
  });

  @override
  Widget build(BuildContext context) {
    final valueColor = error
        ? Colors.redAccent
        : (highlight ? palette.accent : palette.text);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        Text(label, style: TextStyle(color: palette.muted, fontSize: 10)),
        const SizedBox(height: 1),
        Text(
          value,
          style: TextStyle(
            color: valueColor,
            fontSize: 12,
            fontWeight: FontWeight.w600,
            fontFeatures: const [FontFeature.tabularFigures()],
          ),
        ),
      ],
    );
  }
}
