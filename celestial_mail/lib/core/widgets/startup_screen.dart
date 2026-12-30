import 'package:material_ui/material_ui.dart';
import 'package:window_manager/window_manager.dart';

import '../theme/celestial_colors.dart';
import 'startup_recovery_screen.dart';

class StartupLoadingScreen extends StatelessWidget {
  final String? stage;

  const StartupLoadingScreen({super.key, this.stage});

  @override
  Widget build(BuildContext context) => _StartupShell(stage: stage);
}

class StartupErrorScreen extends StatelessWidget {
  final String error;
  final VoidCallback onRetry;
  final Future<void> Function() onRepairEngine;
  final Future<void> Function(String path) onOpenStorage;
  final Future<void> Function(String path) onActivateNativeEngine;
  final Future<void> Function() onCreateLocalProfile;
  final VoidCallback onCreateAccount;

  const StartupErrorScreen({
    super.key,
    required this.error,
    required this.onRetry,
    required this.onRepairEngine,
    required this.onOpenStorage,
    required this.onActivateNativeEngine,
    required this.onCreateLocalProfile,
    required this.onCreateAccount,
  });

  @override
  Widget build(BuildContext context) => StartupRecoveryScreen(
    error: error,
    onRetry: onRetry,
    onRepairEngine: onRepairEngine,
    onOpenStorage: onOpenStorage,
    onActivateNativeEngine: onActivateNativeEngine,
    onCreateLocalProfile: onCreateLocalProfile,
    onCreateAccount: onCreateAccount,
  );
}

class _StartupShell extends StatelessWidget {
  final String? stage;

  const _StartupShell({required this.stage});

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      backgroundColor: const Color(0xFF000000),
      body: Container(
        width: double.infinity,
        height: double.infinity,
        decoration: BoxDecoration(
          color: const Color(0xFF000000),
          borderRadius: BorderRadius.circular(12),
          border: Border.all(color: const Color(0xFF252525), width: 1),
        ),
        child: DragToMoveArea(child: _buildSplashBody(context)),
      ),
    );
  }

  Widget _buildSplashBody(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 24, vertical: 20),
      child: Column(
        children: [
          const Spacer(flex: 3),
          TweenAnimationBuilder<double>(
            tween: Tween(begin: 0.94, end: 1.0),
            duration: const Duration(milliseconds: 450),
            curve: Curves.easeOutCubic,
            builder: (context, scale, child) => Opacity(
              opacity: scale,
              child: Transform.scale(scale: scale, child: child),
            ),
            child: Image.asset(
              'assets/images/CelestialMail_Logo_150x150.png',
              width: 58,
              height: 58,
              errorBuilder: (_, _, _) => const Icon(
                Icons.mail_outline_rounded,
                color: CelestialColors.darkAccent,
                size: 50,
              ),
            ),
          ),
          const SizedBox(height: 12),
          const Text(
            'CELESTIAL Mail',
            style: TextStyle(
              color: Colors.white,
              fontSize: 16,
              fontWeight: FontWeight.w600,
              letterSpacing: 0.35,
            ),
          ),
          const Spacer(flex: 4),
          SizedBox(
            width: 176,
            child: ClipRRect(
              borderRadius: BorderRadius.circular(2),
              child: const LinearProgressIndicator(
                minHeight: 2.5,
                backgroundColor: Color(0xFF1A1A22),
                valueColor: AlwaysStoppedAnimation<Color>(
                  CelestialColors.darkAccent,
                ),
              ),
            ),
          ),
          const SizedBox(height: 12),
          Text(
            stage ?? 'Starting CELESTIAL Mail...',
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            textAlign: TextAlign.center,
            style: const TextStyle(
              color: Color(0xFFA1A1AA),
              fontSize: 11.5,
              fontWeight: FontWeight.w400,
            ),
          ),
        ],
      ),
    );
  }
}
