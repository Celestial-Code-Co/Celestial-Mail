import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../../core/models/email_account.dart';
import '../../core/theme/celestial_colors.dart';
import '../mail/mail_provider.dart';

/// Complete, provider-independent account setup wizard backed directly by the
/// native Rust `account_engine` (Thunderbird-adapted architecture).
///
/// Screens:
/// 1. Welcome
/// 2. Email entry
/// 3. Display name & password entry
/// 4. Automatic configuration detection (real backend progress)
/// 5. Detected server configuration (IMAP / POP3 + SMTP summary)
/// 6. Manual server configuration (full IMAP/POP3/SMTP/TLS/auth/username controls)
/// 7. Connection verification (real parallel incoming & outgoing checks)
/// 8. Authentication / connection error handling
/// 9. Successful account creation
enum _SetupStep {
  welcome,
  email,
  credentials,
  detecting,
  detected,
  manual,
  verifying,
  error,
  success,
}

class AccountSetupDialog extends ConsumerStatefulWidget {
  const AccountSetupDialog({super.key});

  @override
  ConsumerState<AccountSetupDialog> createState() => _AccountSetupDialogState();
}

class _AccountSetupDialogState extends ConsumerState<AccountSetupDialog> {
  _SetupStep _step = _SetupStep.welcome;

  final _emailCtrl = TextEditingController();
  final _nameCtrl = TextEditingController();
  final _passwordCtrl = TextEditingController();
  final _smtpPasswordCtrl = TextEditingController();

  final _inHostCtrl = TextEditingController();
  final _inPortCtrl = TextEditingController(text: '993');
  final _inUserCtrl = TextEditingController();

  final _outHostCtrl = TextEditingController();
  final _outPortCtrl = TextEditingController(text: '465');
  final _outUserCtrl = TextEditingController();

  final _oauthTokenCtrl = TextEditingController();

  bool _obscurePassword = true;
  bool _obscureSmtpPassword = true;
  bool _useSeparateSmtpAuth = false;
  bool _leaveOnServer = true;
  bool _syncAfterAdd = true;
  bool _isSaving = false;
  bool _detectionCancelled = false;

  String _incomingProtocol = 'imap'; // 'imap' | 'pop3'
  String _incomingSecurity = 'ssl_tls'; // 'ssl_tls' | 'starttls' | 'none'
  String _incomingAuth = 'password'; // 'password' | 'app_password' | 'oauth2'
  String _smtpSecurity = 'ssl_tls';
  String _smtpAuth = 'password';

  String _providerName = 'Email Account';
  String _configSource = 'manual';
  String? _discoveryNote;
  List<Map<String, dynamic>> _discoverySteps = const [];
  List<Map<String, dynamic>> _incomingOptions = const [];

  String? _inlineError;
  Map<String, dynamic>? _verificationReport;
  EmailAccount? _createdAccount;

  @override
  void dispose() {
    _emailCtrl.dispose();
    _nameCtrl.dispose();
    _passwordCtrl.dispose();
    _smtpPasswordCtrl.dispose();
    _inHostCtrl.dispose();
    _inPortCtrl.dispose();
    _inUserCtrl.dispose();
    _outHostCtrl.dispose();
    _outPortCtrl.dispose();
    _outUserCtrl.dispose();
    _oauthTokenCtrl.dispose();
    super.dispose();
  }

  bool _isValidEmail(String raw) {
    final trimmed = raw.trim();
    final at = trimmed.indexOf('@');
    if (at <= 0 || at != trimmed.lastIndexOf('@')) return false;
    final domain = trimmed.substring(at + 1);
    return !trimmed.contains(' ') &&
        domain.contains('.') &&
        !domain.startsWith('.') &&
        !domain.endsWith('.');
  }

  bool _isLoopbackHost(String host) {
    final h = host.trim().toLowerCase();
    return h == 'localhost' || h == '127.0.0.1' || h == '::1' || h == '[::1]';
  }

  String? _validateManualFields() {
    final inHost = _inHostCtrl.text.trim();
    final outHost = _outHostCtrl.text.trim();
    final inPort = int.tryParse(_inPortCtrl.text.trim());
    final outPort = int.tryParse(_outPortCtrl.text.trim());

    if (inHost.isEmpty) {
      return '${_incomingProtocol.toUpperCase()} server hostname is required.';
    }
    if (inPort == null || inPort < 1 || inPort > 65535) {
      return '${_incomingProtocol.toUpperCase()} port must be between 1 and 65535.';
    }
    if (_incomingSecurity == 'none' && !_isLoopbackHost(inHost)) {
      return 'Unencrypted connections are only permitted on localhost.';
    }
    if (_incomingProtocol == 'imap' && inPort == 993 && _incomingSecurity != 'ssl_tls') {
      return 'IMAP port 993 requires SSL/TLS. Switch to port 143 for STARTTLS.';
    }
    if (_incomingProtocol == 'pop3' && inPort == 995 && _incomingSecurity != 'ssl_tls') {
      return 'POP3 port 995 requires SSL/TLS. Switch to port 110 for STARTTLS.';
    }
    if (_inUserCtrl.text.trim().isEmpty) {
      return '${_incomingProtocol.toUpperCase()} username is required.';
    }

    if (outHost.isEmpty) return 'SMTP server hostname is required.';
    if (outPort == null || outPort < 1 || outPort > 65535) {
      return 'SMTP port must be between 1 and 65535.';
    }
    if (_smtpSecurity == 'none' && !_isLoopbackHost(outHost)) {
      return 'Unencrypted SMTP is only permitted on localhost.';
    }
    if (outPort == 465 && _smtpSecurity != 'ssl_tls') {
      return 'SMTP port 465 requires SSL/TLS. Switch to port 587 for STARTTLS.';
    }
    if ((outPort == 587 || outPort == 2525) && _smtpSecurity == 'ssl_tls') {
      return 'SMTP port $outPort uses STARTTLS rather than implicit SSL/TLS.';
    }
    final outUser = _useSeparateSmtpAuth
        ? _outUserCtrl.text.trim()
        : _inUserCtrl.text.trim();
    if (_smtpAuth != 'none' && outUser.isEmpty) {
      return 'SMTP username is required.';
    }
    if (_effectiveIncomingSecret.isEmpty) {
      return _incomingAuth == 'oauth2'
          ? 'Enter an OAuth2 access token or token bundle JSON.'
          : 'Enter your password or app password.';
    }
    return null;
  }

  String get _effectiveIncomingSecret => _incomingAuth == 'oauth2'
      ? _oauthTokenCtrl.text.trim()
      : _passwordCtrl.text;

  String get _effectiveSmtpSecret => _useSeparateSmtpAuth &&
          _smtpPasswordCtrl.text.isNotEmpty
      ? _smtpPasswordCtrl.text
      : _effectiveIncomingSecret;

  void _prefillUsernamesIfEmpty() {
    final email = _emailCtrl.text.trim();
    if (_inUserCtrl.text.trim().isEmpty) _inUserCtrl.text = email;
    if (_outUserCtrl.text.trim().isEmpty) _outUserCtrl.text = email;
    if (_nameCtrl.text.trim().isEmpty && email.contains('@')) {
      final local = email.split('@').first.replaceAll(RegExp(r'[._-]+'), ' ');
      if (local.isNotEmpty) {
        _nameCtrl.text = local
            .split(' ')
            .where((w) => w.isNotEmpty)
            .map((w) => '${w[0].toUpperCase()}${w.substring(1)}')
            .join(' ');
      }
    }
  }

  Future<void> _startAutoDetection() async {
    final email = _emailCtrl.text.trim();
    _prefillUsernamesIfEmpty();
    _detectionCancelled = false;
    setState(() {
      _inlineError = null;
      _discoverySteps = const [];
      _step = _SetupStep.detecting;
    });

    try {
      final repo = ref.read(mailRepositoryProvider);
      final report = await repo.discoverAccountConfig(
        email: email,
        preferredProtocol: _incomingProtocol,
      );
      if (!mounted || _detectionCancelled) return;

      final steps = (report['steps'] as List<dynamic>? ?? const [])
          .map((e) => Map<String, dynamic>.from(e as Map))
          .toList();
      final inOpts = (report['incoming_options'] as List<dynamic>? ?? const [])
          .map((e) => Map<String, dynamic>.from(e as Map))
          .toList();

      setState(() {
        _discoverySteps = steps;
        _incomingOptions = inOpts;
        _providerName = report['provider_name'] as String? ?? 'Custom Mail';
        _configSource = report['source'] as String? ?? 'manual';
        _discoveryNote = report['note'] as String?;
      });

      final found = report['found'] == true;
      final recIn = report['recommended_incoming'] as Map<dynamic, dynamic>?;
      final recOut = report['recommended_outgoing'] as Map<dynamic, dynamic>?;

      if (found && recIn != null && recOut != null) {
        _applyServerOption(
          Map<String, dynamic>.from(recIn),
          isIncoming: true,
        );
        _applyServerOption(
          Map<String, dynamic>.from(recOut),
          isIncoming: false,
        );
        setState(() => _step = _SetupStep.detected);
      } else {
        setState(() {
          _inlineError = _discoveryNote ??
              'Automatic configuration could not find servers for this domain. Enter them manually below.';
          _step = _SetupStep.manual;
        });
      }
    } catch (e) {
      if (!mounted || _detectionCancelled) return;
      setState(() {
        _inlineError =
            'Server discovery failed: ${e.toString().replaceFirst('Exception: ', '')}';
        _step = _SetupStep.manual;
      });
    }
  }

  void _applyServerOption(Map<String, dynamic> opt, {required bool isIncoming}) {
    if (isIncoming) {
      _incomingProtocol = (opt['protocol'] as String? ?? 'imap').toLowerCase();
      _inHostCtrl.text = opt['hostname'] as String? ?? '';
      _inPortCtrl.text = (opt['port'] ?? (_incomingProtocol == 'pop3' ? 995 : 993))
          .toString();
      _incomingSecurity = opt['security'] as String? ?? 'ssl_tls';
      final user = opt['username'] as String? ?? '';
      _inUserCtrl.text = user.isNotEmpty ? user : _emailCtrl.text.trim();
      final auth = opt['auth_method'] as String? ?? 'password';
      if (auth == 'app_password') {
        _incomingAuth = 'app_password';
      } else if (_incomingAuth != 'oauth2') {
        _incomingAuth = 'password';
      }
    } else {
      _outHostCtrl.text = opt['hostname'] as String? ?? '';
      _outPortCtrl.text = (opt['port'] ?? 465).toString();
      _smtpSecurity = opt['security'] as String? ?? 'ssl_tls';
      final user = opt['username'] as String? ?? '';
      _outUserCtrl.text = user.isNotEmpty ? user : _inUserCtrl.text.trim();
      if (!_useSeparateSmtpAuth) _smtpAuth = _incomingAuth;
    }
  }

  Future<void> _verifyAndMaybeCreate({required bool autoCreateOnSuccess}) async {
    final validationErr = _validateManualFields();
    if (validationErr != null) {
      setState(() => _inlineError = validationErr);
      return;
    }

    setState(() {
      _inlineError = null;
      _verificationReport = null;
      _step = _SetupStep.verifying;
    });

    final payload = {
      'email': _emailCtrl.text.trim(),
      'incoming_protocol': _incomingProtocol,
      'incoming_host': _inHostCtrl.text.trim(),
      'incoming_port': int.parse(_inPortCtrl.text.trim()),
      'incoming_security': _incomingSecurity,
      'incoming_auth_method': _incomingAuth,
      'incoming_username': _inUserCtrl.text.trim(),
      'incoming_password': _effectiveIncomingSecret,
      'smtp_host': _outHostCtrl.text.trim(),
      'smtp_port': int.parse(_outPortCtrl.text.trim()),
      'smtp_security': _smtpSecurity,
      'smtp_auth_method': _useSeparateSmtpAuth ? _smtpAuth : _incomingAuth,
      'smtp_username': _useSeparateSmtpAuth
          ? _outUserCtrl.text.trim()
          : _inUserCtrl.text.trim(),
      if (_useSeparateSmtpAuth && _smtpPasswordCtrl.text.isNotEmpty)
        'smtp_password': _smtpPasswordCtrl.text,
    };

    try {
      final repo = ref.read(mailRepositoryProvider);
      final report = await repo.validateAccountConfig(payload);
      if (!mounted) return;
      final ok = report['overall_ok'] == true;
      setState(() => _verificationReport = report);
      if (ok && autoCreateOnSuccess) {
        await _persistAccount();
      } else if (!ok) {
        setState(() {
          _inlineError = report['summary'] as String? ??
              'Server verification failed.';
          _step = _SetupStep.error;
        });
      }
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _inlineError = e.toString().replaceFirst('Exception: ', '');
        _step = _SetupStep.error;
      });
    }
  }

  Future<void> _persistAccount() async {
    setState(() {
      _isSaving = true;
      _inlineError = null;
    });
    try {
      final repo = ref.read(mailRepositoryProvider);
      final created = await repo.createAccountV2({
        'email': _emailCtrl.text.trim(),
        'display_name': _nameCtrl.text.trim().isNotEmpty
            ? _nameCtrl.text.trim()
            : _emailCtrl.text.trim().split('@').first,
        'provider_name': _providerName,
        'incoming_protocol': _incomingProtocol,
        'incoming_host': _inHostCtrl.text.trim(),
        'incoming_port': int.parse(_inPortCtrl.text.trim()),
        'incoming_security': _incomingSecurity,
        'incoming_auth_method': _incomingAuth,
        'incoming_username': _inUserCtrl.text.trim(),
        'incoming_password': _effectiveIncomingSecret,
        'leave_on_server': _leaveOnServer,
        'smtp_host': _outHostCtrl.text.trim(),
        'smtp_port': int.parse(_outPortCtrl.text.trim()),
        'smtp_security': _smtpSecurity,
        'smtp_auth_method': _useSeparateSmtpAuth ? _smtpAuth : _incomingAuth,
        'smtp_username': _useSeparateSmtpAuth
            ? _outUserCtrl.text.trim()
            : _inUserCtrl.text.trim(),
        if (_useSeparateSmtpAuth && _smtpPasswordCtrl.text.isNotEmpty)
          'smtp_password': _effectiveSmtpSecret,
      });
      await ref.read(mailProvider.notifier).loadPersistedData();
      if (!mounted) return;
      setState(() {
        _isSaving = false;
        _createdAccount = created;
        _step = _SetupStep.success;
      });
      if (_syncAfterAdd) {
        unawaited(
          ref
              .read(mailProvider.notifier)
              .triggerSendReceive(accountId: created.id),
        );
      }
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _isSaving = false;
        _inlineError = e.toString().replaceFirst('Exception: ', '');
        _step = _SetupStep.error;
      });
    }
  }

  String _securityLabel(String code) {
    switch (code) {
      case 'ssl_tls':
        return 'SSL/TLS';
      case 'starttls':
        return 'STARTTLS';
      case 'none':
        return 'None (local only)';
      default:
        return code;
    }
  }

  String _authLabel(String code) {
    switch (code) {
      case 'app_password':
        return 'App Password';
      case 'oauth2':
        return 'OAuth2 (Custom)';
      case 'none':
        return 'No Auth';
      default:
        return 'Normal Password';
    }
  }

  String _sourceLabel(String code) {
    switch (code) {
      case 'preset':
        return 'Known Provider';
      case 'ispdb':
        return 'Mozilla ISPDB';
      case 'domain_autoconfig':
        return 'Domain Autoconfig';
      case 'dns_mx_hint':
        return 'DNS MX';
      case 'dns_srv':
        return 'DNS SRV';
      case 'probed':
        return 'Verified Probe';
      case 'verified':
        return 'Verified';
      default:
        return 'Manual';
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final isWideStep =
        _step == _SetupStep.manual || _step == _SetupStep.detected;

    return Dialog(
      backgroundColor: Colors.transparent,
      insetPadding: const EdgeInsets.all(24),
      child: AnimatedContainer(
        duration: const Duration(milliseconds: 220),
        curve: Curves.easeOutCubic,
        width: isWideStep ? 600 : 496,
        constraints: const BoxConstraints(maxHeight: 680),
        decoration: BoxDecoration(
          color: palette.content,
          borderRadius: BorderRadius.circular(20),
          border: Border.all(color: palette.border),
          boxShadow: [
            BoxShadow(
              color: Colors.black.withValues(alpha: palette.isDark ? 0.5 : 0.14),
              blurRadius: 40,
              offset: const Offset(0, 18),
            ),
          ],
        ),
        child: ClipRRect(
          borderRadius: BorderRadius.circular(20),
          child: Material(
            type: MaterialType.transparency,
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                _buildHeader(palette),
                Flexible(
                  child: SingleChildScrollView(
                    padding: const EdgeInsets.fromLTRB(28, 20, 28, 24),
                    child: AnimatedSwitcher(
                      duration: const Duration(milliseconds: 180),
                      switchInCurve: Curves.easeOutCubic,
                      switchOutCurve: Curves.easeInCubic,
                      child: KeyedSubtree(
                        key: ValueKey(_step),
                        child: _buildCurrentStep(palette),
                      ),
                    ),
                  ),
                ),
                _buildFooter(palette),
              ],
            ),
          ),
        ),
      ),
    );
  }

  Widget _buildHeader(CelestialThemePalette palette) {
    final title = switch (_step) {
      _SetupStep.welcome => 'Add Email Account',
      _SetupStep.email => 'Your Email Address',
      _SetupStep.credentials => 'Account Details',
      _SetupStep.detecting => 'Finding Mail Servers',
      _SetupStep.detected => 'Server Settings Found',
      _SetupStep.manual => 'Manual Configuration',
      _SetupStep.verifying => 'Verifying Connection',
      _SetupStep.error => 'Could Not Verify Account',
      _SetupStep.success => 'Account Connected',
    };

    return Container(
      padding: const EdgeInsets.fromLTRB(24, 18, 16, 14),
      decoration: BoxDecoration(
        border: Border(bottom: BorderSide(color: palette.border, width: 0.8)),
      ),
      child: Row(
        children: [
          Image.asset(
            'assets/images/CelestialMail_Logo_44x44.png',
            width: 24,
            height: 24,
            fit: BoxFit.contain,
            errorBuilder: (_, _, _) => Icon(
              Icons.mail_outline_rounded,
              color: palette.accent,
              size: 22,
            ),
          ),
          const SizedBox(width: 10),
          Expanded(
            child: Text(
              title,
              style: TextStyle(
                color: palette.text,
                fontSize: 16.5,
                fontWeight: FontWeight.w600,
                letterSpacing: -0.2,
              ),
            ),
          ),
          if (_step != _SetupStep.verifying && _step != _SetupStep.detecting)
            IconButton(
              tooltip: 'Close',
              onPressed: () => Navigator.of(context).pop(),
              icon: Icon(Icons.close_rounded, size: 19, color: palette.muted),
            ),
        ],
      ),
    );
  }

  Widget _buildCurrentStep(CelestialThemePalette palette) {
    return switch (_step) {
      _SetupStep.welcome => _buildWelcome(palette),
      _SetupStep.email => _buildEmailStep(palette),
      _SetupStep.credentials => _buildCredentialsStep(palette),
      _SetupStep.detecting => _buildDetectingStep(palette),
      _SetupStep.detected => _buildDetectedStep(palette),
      _SetupStep.manual => _buildManualStep(palette),
      _SetupStep.verifying => _buildVerifyingStep(palette),
      _SetupStep.error => _buildErrorStep(palette),
      _SetupStep.success => _buildSuccessStep(palette),
    };
  }

  // 1. Welcome Screen
  Widget _buildWelcome(CelestialThemePalette palette) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          'Private, direct email on your desktop.',
          style: TextStyle(
            color: palette.text,
            fontSize: 21,
            fontWeight: FontWeight.w700,
            letterSpacing: -0.4,
          ),
        ),
        const SizedBox(height: 10),
        Text(
          'Connect any IMAP, POP3, and SMTP mailbox. Celestial Mail discovers server settings automatically, verifies TLS certificates directly, stores passwords in Windows Credential Manager, and persists messages in your encrypted .cst vault.',
          style: TextStyle(
            color: palette.textSecondary,
            fontSize: 13.5,
            height: 1.5,
          ),
        ),
        const SizedBox(height: 22),
        _FeatureBullet(
          palette: palette,
          icon: Icons.travel_explore_rounded,
          title: 'Automatic discovery',
          subtitle: 'Uses provider presets, ISPDB XML, domain autoconfig, DNS MX, and SRV records.',
        ),
        const SizedBox(height: 12),
        _FeatureBullet(
          palette: palette,
          icon: Icons.lock_outline_rounded,
          title: 'OS-protected credentials',
          subtitle: 'Passwords never touch plaintext files or SQLite.',
        ),
        const SizedBox(height: 12),
        _FeatureBullet(
          palette: palette,
          icon: Icons.storage_rounded,
          title: 'Encrypted .cst storage',
          subtitle: 'Messages and attachments stay persisted locally across restarts.',
        ),
      ],
    );
  }

  // 2. Email Address Entry
  Widget _buildEmailStep(CelestialThemePalette palette) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          'Enter the email address you want to add. Celestial Mail will detect its incoming and outgoing server settings automatically.',
          style: TextStyle(
            color: palette.textSecondary,
            fontSize: 13,
            height: 1.45,
          ),
        ),
        const SizedBox(height: 18),
        _LabeledField(
          palette: palette,
          label: 'Email Address',
          child: TextField(
            controller: _emailCtrl,
            autofocus: true,
            keyboardType: TextInputType.emailAddress,
            onSubmitted: (_) {
              if (_isValidEmail(_emailCtrl.text)) {
                _prefillUsernamesIfEmpty();
                setState(() {
                  _inlineError = null;
                  _step = _SetupStep.credentials;
                });
              } else {
                setState(() => _inlineError = 'Enter a valid email address.');
              }
            },
            style: TextStyle(color: palette.text, fontSize: 14),
            decoration: _inputDecoration(palette, hint: 'name@example.com'),
          ),
        ),
        const SizedBox(height: 14),
        Row(
          children: [
            Expanded(
              child: Text(
                'Preferred protocol',
                style: TextStyle(
                  color: palette.textSecondary,
                  fontSize: 12.5,
                  fontWeight: FontWeight.w500,
                ),
                overflow: TextOverflow.ellipsis,
              ),
            ),
            const SizedBox(width: 12),
            SegmentedButton<String>(
              segments: const [
                ButtonSegment(value: 'imap', label: Text('IMAP')),
                ButtonSegment(value: 'pop3', label: Text('POP3')),
              ],
              selected: {_incomingProtocol},
              onSelectionChanged: (sel) {
                setState(() => _incomingProtocol = sel.first);
              },
            ),
          ],
        ),
        if (_inlineError != null) ...[
          const SizedBox(height: 12),
          _ErrorBanner(message: _inlineError!),
        ],
      ],
    );
  }

  // 3. Display Name & Password Entry
  Widget _buildCredentialsStep(CelestialThemePalette palette) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Container(
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
          decoration: BoxDecoration(
            color: palette.soft,
            borderRadius: BorderRadius.circular(10),
            border: Border.all(color: palette.border),
          ),
          child: Row(
            children: [
              Icon(Icons.alternate_email_rounded, size: 16, color: palette.accent),
              const SizedBox(width: 8),
              Expanded(
                child: Text(
                  _emailCtrl.text.trim(),
                  style: TextStyle(
                    color: palette.text,
                    fontSize: 13,
                    fontWeight: FontWeight.w600,
                  ),
                ),
              ),
              TextButton(
                onPressed: () => setState(() => _step = _SetupStep.email),
                child: const Text('Change'),
              ),
            ],
          ),
        ),
        const SizedBox(height: 16),
        _LabeledField(
          palette: palette,
          label: 'Your Name',
          child: TextField(
            controller: _nameCtrl,
            style: TextStyle(color: palette.text, fontSize: 13.5),
            decoration: _inputDecoration(palette, hint: 'Shown on sent emails'),
          ),
        ),
        const SizedBox(height: 14),
        _LabeledField(
          palette: palette,
          label: _incomingAuth == 'oauth2'
              ? 'OAuth2 Access Token / Bundle JSON'
              : 'Password or App Password',
          child: _incomingAuth == 'oauth2'
              ? TextField(
                  controller: _oauthTokenCtrl,
                  maxLines: 3,
                  style: TextStyle(color: palette.text, fontSize: 12.5),
                  decoration: _inputDecoration(
                    palette,
                    hint: 'Paste bearer token or {"access_token": ...}',
                  ),
                )
              : TextField(
                  controller: _passwordCtrl,
                  autofocus: true,
                  obscureText: _obscurePassword,
                  style: TextStyle(color: palette.text, fontSize: 13.5),
                  onSubmitted: (_) {
                    if (_passwordCtrl.text.isNotEmpty) {
                      _startAutoDetection();
                    }
                  },
                  decoration: _inputDecoration(
                    palette,
                    hint: 'Password stored securely in Windows Credential Manager',
                    suffix: IconButton(
                      icon: Icon(
                        _obscurePassword
                            ? Icons.visibility_off_rounded
                            : Icons.visibility_rounded,
                        size: 18,
                        color: palette.muted,
                      ),
                      onPressed: () =>
                          setState(() => _obscurePassword = !_obscurePassword),
                    ),
                  ),
                ),
        ),
        const SizedBox(height: 10),
        Text(
          'Providers like Gmail, iCloud, Yahoo, and Fastmail require an App Password when 2-Step Verification is enabled.',
          style: TextStyle(color: palette.muted, fontSize: 11.5, height: 1.4),
        ),
        if (_inlineError != null) ...[
          const SizedBox(height: 12),
          _ErrorBanner(message: _inlineError!),
        ],
      ],
    );
  }

  // 4. Automatic Configuration Detection
  Widget _buildDetectingStep(CelestialThemePalette palette) {
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 20),
      child: Column(
        children: [
          SizedBox(
            width: 30,
            height: 30,
            child: CircularProgressIndicator(
              strokeWidth: 2.6,
              color: palette.accent,
            ),
          ),
          const SizedBox(height: 16),
          Text(
            'Discovering server settings for ${_emailCtrl.text.trim()}…',
            textAlign: TextAlign.center,
            style: TextStyle(
              color: palette.text,
              fontSize: 14,
              fontWeight: FontWeight.w600,
            ),
          ),
          const SizedBox(height: 8),
          Text(
            'Checking provider presets, Thunderbird ISPDB, domain autoconfig XML, DNS MX/SRV records, and protocol banners.',
            textAlign: TextAlign.center,
            style: TextStyle(color: palette.muted, fontSize: 12, height: 1.4),
          ),
        ],
      ),
    );
  }

  // 5. Detected Server Configuration
  Widget _buildDetectedStep(CelestialThemePalette palette) {
    final hasImap = _incomingOptions.any((o) => o['protocol'] == 'imap');
    final hasPop3 = _incomingOptions.any((o) => o['protocol'] == 'pop3');

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          children: [
            Icon(Icons.check_circle_rounded, color: palette.statusOnline, size: 20),
            const SizedBox(width: 8),
            Expanded(
              child: Text(
                _providerName,
                style: TextStyle(
                  color: palette.text,
                  fontSize: 16,
                  fontWeight: FontWeight.w700,
                ),
              ),
            ),
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 3),
              decoration: BoxDecoration(
                color: palette.accent.withValues(alpha: 0.12),
                borderRadius: BorderRadius.circular(20),
              ),
              child: Text(
                _sourceLabel(_configSource),
                style: TextStyle(
                  color: palette.accent,
                  fontSize: 11,
                  fontWeight: FontWeight.w600,
                ),
              ),
            ),
          ],
        ),
        if (_discoveryNote != null && _discoveryNote!.isNotEmpty) ...[
          const SizedBox(height: 8),
          Text(
            _discoveryNote!,
            style: TextStyle(color: palette.textSecondary, fontSize: 12, height: 1.4),
          ),
        ],
        if (hasImap && hasPop3) ...[
          const SizedBox(height: 16),
          Row(
            children: [
              Text(
                'Incoming protocol',
                style: TextStyle(color: palette.textSecondary, fontSize: 12.5),
              ),
              const Spacer(),
              SegmentedButton<String>(
                segments: const [
                  ButtonSegment(value: 'imap', label: Text('IMAP')),
                  ButtonSegment(value: 'pop3', label: Text('POP3')),
                ],
                selected: {_incomingProtocol},
                onSelectionChanged: (sel) {
                  final target = sel.first;
                  final match = _incomingOptions
                      .where((o) => o['protocol'] == target)
                      .firstOrNull;
                  if (match != null) {
                    setState(() => _applyServerOption(match, isIncoming: true));
                  }
                },
              ),
            ],
          ),
        ],
        const SizedBox(height: 16),
        _SummaryCard(
          palette: palette,
          title: 'INCOMING (${_incomingProtocol.toUpperCase()})',
          rows: [
            ('Hostname', _inHostCtrl.text.trim()),
            ('Port & Security', '${_inPortCtrl.text.trim()} · ${_securityLabel(_incomingSecurity)}'),
            ('Username', _inUserCtrl.text.trim()),
            ('Authentication', _authLabel(_incomingAuth)),
          ],
        ),
        const SizedBox(height: 10),
        _SummaryCard(
          palette: palette,
          title: 'OUTGOING (SMTP)',
          rows: [
            ('Hostname', _outHostCtrl.text.trim()),
            ('Port & Security', '${_outPortCtrl.text.trim()} · ${_securityLabel(_smtpSecurity)}'),
            ('Username', _useSeparateSmtpAuth ? _outUserCtrl.text.trim() : _inUserCtrl.text.trim()),
            ('Authentication', _authLabel(_useSeparateSmtpAuth ? _smtpAuth : _incomingAuth)),
          ],
        ),
        if (_incomingAuth == 'app_password' &&
            (_inHostCtrl.text.toLowerCase().contains('gmail.com') ||
                _outHostCtrl.text.toLowerCase().contains('gmail.com'))) ...[
          const SizedBox(height: 10),
          Container(
            width: double.infinity,
            padding: const EdgeInsets.all(10),
            decoration: BoxDecoration(
              color: palette.accent.withValues(alpha: 0.08),
              borderRadius: BorderRadius.circular(10),
              border: Border.all(color: palette.accent.withValues(alpha: 0.25)),
            ),
            child: Text(
              'Google Workspace / Gmail requires a 16-letter App Password generated for this exact email address (spaces are removed automatically). Ordinary account passwords are rejected with 535 5.7.8.',
              style: TextStyle(
                color: palette.textSecondary,
                fontSize: 11.5,
                height: 1.35,
              ),
            ),
          ),
        ],
        if (_discoverySteps.isNotEmpty) ...[
          const SizedBox(height: 12),
          ExpansionTile(
            tilePadding: EdgeInsets.zero,
            title: Text(
              'Discovery details (${_discoverySteps.length} checks)',
              style: TextStyle(color: palette.muted, fontSize: 12),
            ),
            children: _discoverySteps
                .map(
                  (s) => Padding(
                    padding: const EdgeInsets.only(bottom: 4),
                    child: Row(
                      children: [
                        Icon(
                          s['status'] == 'matched'
                              ? Icons.check_rounded
                              : Icons.remove_rounded,
                          size: 14,
                          color: s['status'] == 'matched'
                              ? palette.statusOnline
                              : palette.muted,
                        ),
                        const SizedBox(width: 6),
                        Expanded(
                          child: Text(
                            '${s['stage']}: ${s['detail']}',
                            style: TextStyle(color: palette.muted, fontSize: 11.5),
                          ),
                        ),
                      ],
                    ),
                  ),
                )
                .toList(),
          ),
        ],
        if (_inlineError != null) ...[
          const SizedBox(height: 12),
          _ErrorBanner(message: _inlineError!),
        ],
      ],
    );
  }

  // 6. Manual Configuration
  Widget _buildManualStep(CelestialThemePalette palette) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (_inlineError != null) ...[
          _ErrorBanner(message: _inlineError!),
          const SizedBox(height: 14),
        ],
        Row(
          children: [
            Text(
              'INCOMING SERVER',
              style: TextStyle(
                color: palette.muted,
                fontSize: 11,
                fontWeight: FontWeight.w700,
                letterSpacing: 0.7,
              ),
            ),
            const Spacer(),
            SegmentedButton<String>(
              segments: const [
                ButtonSegment(value: 'imap', label: Text('IMAP')),
                ButtonSegment(value: 'pop3', label: Text('POP3')),
              ],
              selected: {_incomingProtocol},
              onSelectionChanged: (sel) {
                final next = sel.first;
                setState(() {
                  _incomingProtocol = next;
                  final currentPort = int.tryParse(_inPortCtrl.text.trim());
                  if (next == 'pop3' && (currentPort == 993 || currentPort == 143)) {
                    _inPortCtrl.text = _incomingSecurity == 'ssl_tls' ? '995' : '110';
                  } else if (next == 'imap' && (currentPort == 995 || currentPort == 110)) {
                    _inPortCtrl.text = _incomingSecurity == 'ssl_tls' ? '993' : '143';
                  }
                });
              },
            ),
          ],
        ),
        const SizedBox(height: 10),
        Row(
          children: [
            Expanded(
              flex: 3,
              child: _LabeledField(
                palette: palette,
                label: 'Hostname',
                child: TextField(
                  controller: _inHostCtrl,
                  style: TextStyle(color: palette.text, fontSize: 13),
                  decoration: _inputDecoration(
                    palette,
                    hint: _incomingProtocol == 'pop3'
                        ? 'pop.example.com'
                        : 'imap.example.com',
                  ),
                ),
              ),
            ),
            const SizedBox(width: 10),
            Expanded(
              child: _LabeledField(
                palette: palette,
                label: 'Port',
                child: TextField(
                  controller: _inPortCtrl,
                  keyboardType: TextInputType.number,
                  style: TextStyle(color: palette.text, fontSize: 13),
                  decoration: _inputDecoration(palette, hint: '993'),
                ),
              ),
            ),
          ],
        ),
        const SizedBox(height: 10),
        Row(
          children: [
            Expanded(
              child: _LabeledField(
                palette: palette,
                label: 'Connection Security',
                child: DropdownButtonFormField<String>(
                  isExpanded: true,
                  initialValue: _incomingSecurity,
                  decoration: _inputDecoration(palette, hint: ''),
                  items: const [
                    DropdownMenuItem(value: 'ssl_tls', child: Text('SSL/TLS')),
                    DropdownMenuItem(value: 'starttls', child: Text('STARTTLS')),
                    DropdownMenuItem(value: 'none', child: Text('None (local)')),
                  ],
                  onChanged: (v) {
                    if (v == null) return;
                    setState(() {
                      _incomingSecurity = v;
                      _inPortCtrl.text = _incomingProtocol == 'pop3'
                          ? (v == 'ssl_tls' ? '995' : '110')
                          : (v == 'ssl_tls' ? '993' : '143');
                    });
                  },
                ),
              ),
            ),
            const SizedBox(width: 10),
            Expanded(
              child: _LabeledField(
                palette: palette,
                label: 'Authentication',
                child: DropdownButtonFormField<String>(
                  isExpanded: true,
                  initialValue: _incomingAuth,
                  decoration: _inputDecoration(palette, hint: ''),
                  items: const [
                    DropdownMenuItem(value: 'password', child: Text('Normal Password', overflow: TextOverflow.ellipsis)),
                    DropdownMenuItem(value: 'app_password', child: Text('App Password', overflow: TextOverflow.ellipsis)),
                    DropdownMenuItem(value: 'oauth2', child: Text('OAuth2 (Custom)', overflow: TextOverflow.ellipsis)),
                  ],
                  onChanged: (v) {
                    if (v != null) setState(() => _incomingAuth = v);
                  },
                ),
              ),
            ),
          ],
        ),
        const SizedBox(height: 10),
        _LabeledField(
          palette: palette,
          label: 'Incoming Username',
          child: TextField(
            controller: _inUserCtrl,
            style: TextStyle(color: palette.text, fontSize: 13),
            decoration: _inputDecoration(palette, hint: 'Usually your email address'),
          ),
        ),
        if (_incomingProtocol == 'pop3') ...[
          const SizedBox(height: 4),
          SwitchListTile.adaptive(
            contentPadding: EdgeInsets.zero,
            title: Text(
              'Leave messages on server',
              style: TextStyle(color: palette.text, fontSize: 12.5),
            ),
            value: _leaveOnServer,
            onChanged: (v) => setState(() => _leaveOnServer = v),
          ),
        ],
        const Divider(height: 28),
        Text(
          'OUTGOING SERVER (SMTP)',
          style: TextStyle(
            color: palette.muted,
            fontSize: 11,
            fontWeight: FontWeight.w700,
            letterSpacing: 0.7,
          ),
        ),
        const SizedBox(height: 10),
        Row(
          children: [
            Expanded(
              flex: 3,
              child: _LabeledField(
                palette: palette,
                label: 'SMTP Hostname',
                child: TextField(
                  controller: _outHostCtrl,
                  style: TextStyle(color: palette.text, fontSize: 13),
                  decoration: _inputDecoration(palette, hint: 'smtp.example.com'),
                ),
              ),
            ),
            const SizedBox(width: 10),
            Expanded(
              child: _LabeledField(
                palette: palette,
                label: 'Port',
                child: TextField(
                  controller: _outPortCtrl,
                  keyboardType: TextInputType.number,
                  style: TextStyle(color: palette.text, fontSize: 13),
                  decoration: _inputDecoration(palette, hint: '465'),
                ),
              ),
            ),
          ],
        ),
        const SizedBox(height: 10),
        _LabeledField(
          palette: palette,
          label: 'SMTP Security',
          child: DropdownButtonFormField<String>(
            isExpanded: true,
            initialValue: _smtpSecurity,
            decoration: _inputDecoration(palette, hint: ''),
            items: const [
              DropdownMenuItem(value: 'ssl_tls', child: Text('SSL/TLS')),
              DropdownMenuItem(value: 'starttls', child: Text('STARTTLS')),
              DropdownMenuItem(value: 'none', child: Text('None (local)')),
            ],
            onChanged: (v) {
              if (v == null) return;
              setState(() {
                _smtpSecurity = v;
                _outPortCtrl.text = v == 'ssl_tls' ? '465' : '587';
              });
            },
          ),
        ),
        SwitchListTile.adaptive(
          contentPadding: EdgeInsets.zero,
          title: Text(
            'Use separate SMTP credentials',
            style: TextStyle(color: palette.text, fontSize: 12.5),
          ),
          value: _useSeparateSmtpAuth,
          onChanged: (v) => setState(() => _useSeparateSmtpAuth = v),
        ),
        if (_useSeparateSmtpAuth) ...[
          Row(
            children: [
              Expanded(
                child: _LabeledField(
                  palette: palette,
                  label: 'SMTP Username',
                  child: TextField(
                    controller: _outUserCtrl,
                    style: TextStyle(color: palette.text, fontSize: 13),
                    decoration: _inputDecoration(palette, hint: 'SMTP username'),
                  ),
                ),
              ),
              const SizedBox(width: 10),
              Expanded(
                child: _LabeledField(
                  palette: palette,
                  label: 'SMTP Auth',
                  child: DropdownButtonFormField<String>(
                    isExpanded: true,
                    initialValue: _smtpAuth,
                    decoration: _inputDecoration(palette, hint: ''),
                    items: const [
                      DropdownMenuItem(value: 'password', child: Text('Password')),
                      DropdownMenuItem(value: 'app_password', child: Text('App Password')),
                      DropdownMenuItem(value: 'oauth2', child: Text('OAuth2')),
                      DropdownMenuItem(value: 'none', child: Text('No Auth')),
                    ],
                    onChanged: (v) {
                      if (v != null) setState(() => _smtpAuth = v);
                    },
                  ),
                ),
              ),
            ],
          ),
          const SizedBox(height: 10),
          _LabeledField(
            palette: palette,
            label: 'SMTP Password (optional if same as incoming)',
            child: TextField(
              controller: _smtpPasswordCtrl,
              obscureText: _obscureSmtpPassword,
              style: TextStyle(color: palette.text, fontSize: 13),
              decoration: _inputDecoration(
                palette,
                hint: 'Leave blank to reuse incoming password',
                suffix: IconButton(
                  icon: Icon(
                    _obscureSmtpPassword
                        ? Icons.visibility_off_rounded
                        : Icons.visibility_rounded,
                    size: 18,
                    color: palette.muted,
                  ),
                  onPressed: () => setState(
                    () => _obscureSmtpPassword = !_obscureSmtpPassword,
                  ),
                ),
              ),
            ),
          ),
        ],
        const SizedBox(height: 12),
        _LabeledField(
          palette: palette,
          label: _incomingAuth == 'oauth2'
              ? 'OAuth2 Token / Bundle JSON'
              : 'Password',
          child: TextField(
            controller:
                _incomingAuth == 'oauth2' ? _oauthTokenCtrl : _passwordCtrl,
            obscureText: _incomingAuth != 'oauth2' && _obscurePassword,
            maxLines: _incomingAuth == 'oauth2' ? 2 : 1,
            style: TextStyle(color: palette.text, fontSize: 13),
            decoration: _inputDecoration(
              palette,
              hint: _incomingAuth == 'oauth2'
                  ? 'Bearer token or JSON token bundle'
                  : 'Incoming server password',
            ),
          ),
        ),
      ],
    );
  }

  // 7. Connection Verification
  Widget _buildVerifyingStep(CelestialThemePalette palette) {
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 28),
      child: Column(
        children: [
          SizedBox(
            width: 30,
            height: 30,
            child: CircularProgressIndicator(
              strokeWidth: 2.6,
              color: palette.accent,
            ),
          ),
          const SizedBox(height: 16),
          Text(
            _isSaving ? 'Saving account securely…' : 'Testing server connections…',
            style: TextStyle(
              color: palette.text,
              fontSize: 14.5,
              fontWeight: FontWeight.w600,
            ),
          ),
          const SizedBox(height: 6),
          Text(
            'Checking ${_incomingProtocol.toUpperCase()} (${_inHostCtrl.text.trim()}:${_inPortCtrl.text.trim()}) and SMTP (${_outHostCtrl.text.trim()}:${_outPortCtrl.text.trim()}) with Rust.',
            textAlign: TextAlign.center,
            style: TextStyle(color: palette.muted, fontSize: 12, height: 1.4),
          ),
        ],
      ),
    );
  }

  // 8. Error Handling
  Widget _buildErrorStep(CelestialThemePalette palette) {
    final incoming = _verificationReport?['incoming'] as Map<dynamic, dynamic>?;
    final outgoing = _verificationReport?['outgoing'] as Map<dynamic, dynamic>?;

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        _ErrorBanner(
          message: _inlineError ?? 'Unable to verify server connection.',
        ),
        if (incoming != null) ...[
          const SizedBox(height: 12),
          _VerificationSideTile(
            palette: palette,
            side: Map<String, dynamic>.from(incoming),
          ),
        ],
        if (outgoing != null) ...[
          const SizedBox(height: 8),
          _VerificationSideTile(
            palette: palette,
            side: Map<String, dynamic>.from(outgoing),
          ),
        ],
        const SizedBox(height: 14),
        Text(
          'Check your password (or App Password if 2FA is active), confirm the hostname and port, and verify your firewall allows TLS mail traffic.',
          style: TextStyle(color: palette.muted, fontSize: 12, height: 1.45),
        ),
      ],
    );
  }

  // 9. Success Screen
  Widget _buildSuccessStep(CelestialThemePalette palette) {
    final acc = _createdAccount;
    return Column(
      children: [
        Container(
          width: 48,
          height: 48,
          decoration: BoxDecoration(
            color: palette.statusOnline.withValues(alpha: 0.14),
            shape: BoxShape.circle,
          ),
          child: Icon(
            Icons.check_rounded,
            color: palette.statusOnline,
            size: 28,
          ),
        ),
        const SizedBox(height: 14),
        Text(
          'You’re ready to go.',
          style: TextStyle(
            color: palette.text,
            fontSize: 18,
            fontWeight: FontWeight.w700,
          ),
        ),
        const SizedBox(height: 6),
        Text(
          acc != null
              ? '${acc.emailAddress} (${acc.incomingProtocol.toUpperCase()} / SMTP) has been verified and saved in Windows Credential Manager and encrypted .cst storage.'
              : 'Account verified and persisted.',
          textAlign: TextAlign.center,
          style: TextStyle(
            color: palette.textSecondary,
            fontSize: 13,
            height: 1.45,
          ),
        ),
        const SizedBox(height: 16),
        SwitchListTile.adaptive(
          contentPadding: EdgeInsets.zero,
          title: Text(
            'Sync inbox immediately',
            style: TextStyle(color: palette.text, fontSize: 13),
          ),
          value: _syncAfterAdd,
          onChanged: (v) => setState(() => _syncAfterAdd = v),
        ),
      ],
    );
  }

  Widget _buildFooter(CelestialThemePalette palette) {
    return Container(
      padding: const EdgeInsets.fromLTRB(20, 12, 20, 16),
      decoration: BoxDecoration(
        border: Border(top: BorderSide(color: palette.border, width: 0.8)),
      ),
      child: Row(
        children: [
          Expanded(
            child: Wrap(
              spacing: 4,
              runSpacing: 4,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: _leftFooterButtons(),
            ),
          ),
          const SizedBox(width: 8),
          Wrap(
            spacing: 8,
            runSpacing: 4,
            alignment: WrapAlignment.end,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: _rightFooterButtons(palette),
          ),
        ],
      ),
    );
  }

  List<Widget> _leftFooterButtons() {
    switch (_step) {
      case _SetupStep.welcome:
        return [
          TextButton(
            onPressed: () => Navigator.of(context).pop(),
            child: const Text('Cancel'),
          ),
          TextButton(
            onPressed: () => setState(() {
              _prefillUsernamesIfEmpty();
              _inlineError = null;
              _step = _SetupStep.manual;
            }),
            child: const Text('Manual Setup'),
          ),
        ];
      case _SetupStep.email:
        return [
          TextButton(
            onPressed: () => setState(() => _step = _SetupStep.welcome),
            child: const Text('Back'),
          ),
        ];
      case _SetupStep.credentials:
        return [
          TextButton(
            onPressed: () => setState(() => _step = _SetupStep.email),
            child: const Text('Back'),
          ),
          TextButton(
            onPressed: () {
              _prefillUsernamesIfEmpty();
              setState(() {
                _inlineError = null;
                _step = _SetupStep.manual;
              });
            },
            child: const Text('Configure Manually'),
          ),
        ];
      case _SetupStep.detecting:
        return [
          TextButton(
            onPressed: () {
              _detectionCancelled = true;
              setState(() => _step = _SetupStep.manual);
            },
            child: const Text('Cancel & Enter Manually'),
          ),
        ];
      case _SetupStep.detected:
        return [
          TextButton(
            onPressed: () => setState(() => _step = _SetupStep.credentials),
            child: const Text('Back'),
          ),
          TextButton(
            onPressed: () => setState(() {
              _inlineError = null;
              _step = _SetupStep.manual;
            }),
            child: const Text('Edit Manually'),
          ),
        ];
      case _SetupStep.manual:
        return [
          TextButton(
            onPressed: () => setState(() => _step = _SetupStep.credentials),
            child: const Text('Back'),
          ),
          TextButton(
            onPressed: () {
              if (_isValidEmail(_emailCtrl.text)) {
                _startAutoDetection();
              } else {
                setState(() => _step = _SetupStep.email);
              }
            },
            child: const Text('Auto-Detect'),
          ),
        ];
      case _SetupStep.error:
        return [
          TextButton(
            onPressed: () => setState(() => _step = _SetupStep.manual),
            child: const Text('Edit Settings'),
          ),
          TextButton(
            onPressed: () => setState(() => _step = _SetupStep.credentials),
            child: const Text('Change Password'),
          ),
        ];
      case _SetupStep.verifying:
      case _SetupStep.success:
        return const [];
    }
  }

  List<Widget> _rightFooterButtons(CelestialThemePalette palette) {
    switch (_step) {
      case _SetupStep.welcome:
        return [
          FilledButton(
            style: FilledButton.styleFrom(
              backgroundColor: palette.accent,
              foregroundColor: palette.actionText,
              shape: RoundedRectangleBorder(
                borderRadius: BorderRadius.circular(10),
              ),
              padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 12),
            ),
            onPressed: () => setState(() {
              _inlineError = null;
              _step = _SetupStep.email;
            }),
            child: const Text('Get Started'),
          ),
        ];
      case _SetupStep.email:
        return [
          FilledButton(
            style: FilledButton.styleFrom(
              backgroundColor: palette.accent,
              foregroundColor: palette.actionText,
              shape: RoundedRectangleBorder(
                borderRadius: BorderRadius.circular(10),
              ),
            ),
            onPressed: () {
              if (!_isValidEmail(_emailCtrl.text)) {
                setState(() => _inlineError = 'Enter a valid email address.');
                return;
              }
              _prefillUsernamesIfEmpty();
              setState(() {
                _inlineError = null;
                _step = _SetupStep.credentials;
              });
            },
            child: const Text('Continue'),
          ),
        ];
      case _SetupStep.credentials:
        return [
          FilledButton(
            style: FilledButton.styleFrom(
              backgroundColor: palette.accent,
              foregroundColor: palette.actionText,
              shape: RoundedRectangleBorder(
                borderRadius: BorderRadius.circular(10),
              ),
            ),
            onPressed: () {
              if (_effectiveIncomingSecret.isEmpty) {
                setState(
                  () => _inlineError = 'Enter your password or app password.',
                );
                return;
              }
              _startAutoDetection();
            },
            child: const Text('Detect Settings'),
          ),
        ];
      case _SetupStep.detected:
      case _SetupStep.manual:
        return [
          FilledButton(
            style: FilledButton.styleFrom(
              backgroundColor: palette.accent,
              foregroundColor: palette.actionText,
              shape: RoundedRectangleBorder(
                borderRadius: BorderRadius.circular(10),
              ),
            ),
            onPressed: () => _verifyAndMaybeCreate(autoCreateOnSuccess: true),
            child: const Text('Verify & Connect'),
          ),
        ];
      case _SetupStep.error:
        return [
          FilledButton(
            style: FilledButton.styleFrom(
              backgroundColor: palette.accent,
              foregroundColor: palette.actionText,
              shape: RoundedRectangleBorder(
                borderRadius: BorderRadius.circular(10),
              ),
            ),
            onPressed: () => _verifyAndMaybeCreate(autoCreateOnSuccess: true),
            child: const Text('Retry'),
          ),
        ];
      case _SetupStep.success:
        return [
          FilledButton(
            style: FilledButton.styleFrom(
              backgroundColor: palette.accent,
              foregroundColor: palette.actionText,
              shape: RoundedRectangleBorder(
                borderRadius: BorderRadius.circular(10),
              ),
            ),
            onPressed: () => Navigator.of(context).pop(),
            child: const Text('Done'),
          ),
        ];
      case _SetupStep.detecting:
      case _SetupStep.verifying:
        return const [];
    }
  }
}

/// Clean Account Editing dialog backed by Rust `updateAccountV2` & `validateAccountConfig`.
class EditAccountDialog extends ConsumerStatefulWidget {
  final EmailAccount account;
  const EditAccountDialog({super.key, required this.account});

  @override
  ConsumerState<EditAccountDialog> createState() => _EditAccountDialogState();
}

class _EditAccountDialogState extends ConsumerState<EditAccountDialog> {
  late final TextEditingController _nameCtrl;
  late final TextEditingController _descCtrl;
  late final TextEditingController _identityCtrl;
  late final TextEditingController _inHostCtrl;
  late final TextEditingController _inPortCtrl;
  late final TextEditingController _inUserCtrl;
  late final TextEditingController _outHostCtrl;
  late final TextEditingController _outPortCtrl;
  late final TextEditingController _outUserCtrl;
  final _inPasswordCtrl = TextEditingController();
  final _outPasswordCtrl = TextEditingController();
  final _timeoutCtrl = TextEditingController(text: '30');
  final _batchCtrl = TextEditingController(text: '400');
  final _concurrencyCtrl = TextEditingController(text: '2');

  late String _providerName;
  late String _incomingProtocol;
  late String _incomingSecurity;
  late String _incomingAuth;
  late String _smtpSecurity;
  late String _smtpAuth;
  late bool _leaveOnServer;
  late bool _autoSyncEnabled;
  int _syncIntervalMinutes = 5;
  bool _obscurePassword = true;
  bool _isTesting = false;
  bool _isSaving = false;
  String? _statusMessage;
  bool _statusIsError = false;
  Map<String, dynamic>? _report;
  Map<String, dynamic>? _loadedPerfCfg;

  @override
  void initState() {
    super.initState();
    final a = widget.account;
    _nameCtrl = TextEditingController(text: a.displayName);
    _descCtrl = TextEditingController();
    _identityCtrl = TextEditingController(text: a.emailAddress);
    _inHostCtrl = TextEditingController(text: a.imapHost);
    _inPortCtrl = TextEditingController(text: a.imapPort.toString());
    _inUserCtrl = TextEditingController(
      text: a.incomingUsername.isNotEmpty ? a.incomingUsername : a.emailAddress,
    );
    _outHostCtrl = TextEditingController(text: a.smtpHost);
    _outPortCtrl = TextEditingController(text: a.smtpPort.toString());
    _outUserCtrl = TextEditingController(
      text: a.smtpUsername.isNotEmpty ? a.smtpUsername : a.emailAddress,
    );
    _providerName = a.providerLabel;
    _incomingProtocol = a.incomingProtocol;
    _incomingSecurity = a.incomingSecurity;
    _incomingAuth = switch (a.authMode) {
      AuthMode.appPassword => 'app_password',
      AuthMode.oauth2 => 'oauth2',
      _ => 'password',
    };
    _smtpSecurity = a.smtpSecurity;
    _smtpAuth = a.smtpAuthMode;
    _leaveOnServer = a.leaveOnServer;
    _autoSyncEnabled = a.autoSyncEnabled;
    _loadExtendedAccountSettings();
  }

  Future<void> _loadExtendedAccountSettings() async {
    try {
      final repo = ref.read(mailRepositoryProvider);
      final settings = await repo.getSettings();
      final perf = await repo.getSyncPerformanceConfig(widget.account.id);
      if (!mounted) return;
      final cfg = Map<String, dynamic>.from(
        (perf['config'] as Map?) ?? const {},
      );
      setState(() {
        _descCtrl.text = settings['account_description.${widget.account.id}'] ?? '';
        final defId = settings['account_default_identity.${widget.account.id}'] ?? '';
        if (defId.isNotEmpty) _identityCtrl.text = defId;
        final timeout = settings['account_timeout_secs.${widget.account.id}'] ?? '30';
        _timeoutCtrl.text = timeout;
        _loadedPerfCfg = cfg;
        _batchCtrl.text =
            '${((cfg['initial_batch_size'] as num?)?.toInt() ?? 400).clamp(50, 2000)}';
        _concurrencyCtrl.text =
            '${((cfg['max_concurrency'] as num?)?.toInt() ?? 2).clamp(1, 6)}';
        _syncIntervalMinutes =
            (cfg['sync_interval_minutes'] as num?)?.toInt() ?? 5;
      });
    } catch (_) {}
  }

  @override
  void dispose() {
    _nameCtrl.dispose();
    _descCtrl.dispose();
    _identityCtrl.dispose();
    _inHostCtrl.dispose();
    _inPortCtrl.dispose();
    _inUserCtrl.dispose();
    _outHostCtrl.dispose();
    _outPortCtrl.dispose();
    _outUserCtrl.dispose();
    _inPasswordCtrl.dispose();
    _outPasswordCtrl.dispose();
    _timeoutCtrl.dispose();
    _batchCtrl.dispose();
    _concurrencyCtrl.dispose();
    super.dispose();
  }

  Future<void> _test() async {
    final inPort = int.tryParse(_inPortCtrl.text.trim());
    final outPort = int.tryParse(_outPortCtrl.text.trim());
    if (inPort == null || outPort == null) {
      setState(() {
        _statusMessage = 'Ports must be valid numbers.';
        _statusIsError = true;
      });
      return;
    }
    setState(() {
      _isTesting = true;
      _statusMessage = null;
      _report = null;
    });
    try {
      final repo = ref.read(mailRepositoryProvider);
      final report = await repo.validateAccountConfig({
        'account_id': widget.account.id,
        'email': widget.account.emailAddress,
        'incoming_protocol': _incomingProtocol,
        'incoming_host': _inHostCtrl.text.trim(),
        'incoming_port': inPort,
        'incoming_security': _incomingSecurity,
        'incoming_auth_method': _incomingAuth,
        'incoming_username': _inUserCtrl.text.trim(),
        'incoming_password': _inPasswordCtrl.text,
        'smtp_host': _outHostCtrl.text.trim(),
        'smtp_port': outPort,
        'smtp_security': _smtpSecurity,
        'smtp_auth_method': _smtpAuth,
        'smtp_username': _outUserCtrl.text.trim(),
        if (_outPasswordCtrl.text.isNotEmpty)
          'smtp_password': _outPasswordCtrl.text,
      });
      if (!mounted) return;
      final ok = report['overall_ok'] == true;
      setState(() {
        _isTesting = false;
        _report = report;
        _statusMessage = report['summary'] as String?;
        _statusIsError = !ok;
      });
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _isTesting = false;
        _statusMessage = e.toString().replaceFirst('Exception: ', '');
        _statusIsError = true;
      });
    }
  }

  Future<void> _save() async {
    final inPort = int.tryParse(_inPortCtrl.text.trim());
    final outPort = int.tryParse(_outPortCtrl.text.trim());
    final timeoutSecs = int.tryParse(_timeoutCtrl.text.trim()) ?? 30;
    final batchSize = int.tryParse(_batchCtrl.text.trim()) ?? 400;
    final concurrency = int.tryParse(_concurrencyCtrl.text.trim()) ?? 2;
    if (inPort == null || outPort == null || inPort < 1 || outPort < 1) {
      setState(() {
        _statusMessage = 'Ports must be valid numbers between 1 and 65535.';
        _statusIsError = true;
      });
      return;
    }
    if (batchSize < 50 || batchSize > 2000) {
      setState(() {
        _statusMessage = 'Receiving batch size must be between 50 and 2,000.';
        _statusIsError = true;
      });
      return;
    }
    if (concurrency < 1 || concurrency > 6) {
      setState(() {
        _statusMessage = 'Max concurrent connections must be between 1 and 6.';
        _statusIsError = true;
      });
      return;
    }
    setState(() {
      _isSaving = true;
      _statusMessage = null;
    });
    try {
      final repo = ref.read(mailRepositoryProvider);
      await repo.updateAccountV2({
        'id': widget.account.id,
        'display_name': _nameCtrl.text.trim(),
        'provider_name': _providerName.trim(),
        'incoming_protocol': _incomingProtocol,
        'incoming_host': _inHostCtrl.text.trim(),
        'incoming_port': inPort,
        'incoming_security': _incomingSecurity,
        'incoming_auth_method': _incomingAuth,
        'incoming_username': _inUserCtrl.text.trim(),
        if (_inPasswordCtrl.text.isNotEmpty)
          'incoming_password': _inPasswordCtrl.text,
        'leave_on_server': _leaveOnServer,
        'smtp_host': _outHostCtrl.text.trim(),
        'smtp_port': outPort,
        'smtp_security': _smtpSecurity,
        'smtp_auth_method': _smtpAuth,
        'smtp_username': _outUserCtrl.text.trim(),
        if (_outPasswordCtrl.text.isNotEmpty)
          'smtp_password': _outPasswordCtrl.text,
      });
      // Persist non-secret metadata & per-account sync preferences without touching messages/checkpoints.
      await repo.setSetting(
        'account_description.${widget.account.id}',
        _descCtrl.text.trim(),
      );
      await repo.setSetting(
        'account_default_identity.${widget.account.id}',
        _identityCtrl.text.trim(),
      );
      await repo.setSetting(
        'account_timeout_secs.${widget.account.id}',
        timeoutSecs.clamp(5, 300).toString(),
      );
      final baseCfg = Map<String, dynamic>.from(_loadedPerfCfg ?? const {});
      baseCfg['initial_batch_size'] = batchSize;
      baseCfg['max_concurrency'] = concurrency;
      baseCfg['sync_interval_minutes'] = _syncIntervalMinutes;
      baseCfg['speed_mode'] = 'custom';
      await repo.setSyncPerformanceConfig(
        accountId: widget.account.id,
        config: baseCfg,
      );
      if (_autoSyncEnabled != widget.account.autoSyncEnabled) {
        await ref
            .read(mailProvider.notifier)
            .setAccountAutoSync(widget.account.id, _autoSyncEnabled);
      }
      await ref.read(mailProvider.notifier).loadPersistedData();
      if (!mounted) return;
      Navigator.of(context).pop();
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(
          content: Text(
            'Account settings saved securely without resetting messages or checkpoints.',
          ),
        ),
      );
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _isSaving = false;
        _statusMessage = e.toString().replaceFirst('Exception: ', '');
        _statusIsError = true;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    return Dialog(
      backgroundColor: Colors.transparent,
      child: Container(
        width: 560,
        constraints: const BoxConstraints(maxHeight: 680),
        padding: const EdgeInsets.all(24),
        decoration: BoxDecoration(
          color: palette.content,
          borderRadius: BorderRadius.circular(18),
          border: Border.all(color: palette.border),
        ),
        child: Material(
          type: MaterialType.transparency,
          child: SingleChildScrollView(
            child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            mainAxisSize: MainAxisSize.min,
            children: [
              Row(
                children: [
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          'Edit Account',
                          style: TextStyle(
                            color: palette.text,
                            fontSize: 17,
                            fontWeight: FontWeight.w700,
                          ),
                        ),
                        const SizedBox(height: 2),
                        Text(
                          widget.account.emailAddress,
                          style: TextStyle(color: palette.muted, fontSize: 12.5),
                        ),
                      ],
                    ),
                  ),
                  IconButton(
                    icon: Icon(Icons.close_rounded, color: palette.muted, size: 19),
                    onPressed: () => Navigator.of(context).pop(),
                  ),
                ],
              ),
              const SizedBox(height: 16),
              _LabeledField(
                palette: palette,
                label: 'Display Name',
                child: TextField(
                  controller: _nameCtrl,
                  style: TextStyle(color: palette.text, fontSize: 13),
                  decoration: _inputDecoration(palette, hint: 'Display name'),
                ),
              ),
              const SizedBox(height: 10),
              Row(
                children: [
                  Expanded(
                    child: _LabeledField(
                      palette: palette,
                      label: 'Account Description',
                      child: TextField(
                        controller: _descCtrl,
                        style: TextStyle(color: palette.text, fontSize: 13),
                        decoration: _inputDecoration(
                          palette,
                          hint: 'e.g. Work / Support mailbox',
                        ),
                      ),
                    ),
                  ),
                  const SizedBox(width: 8),
                  Expanded(
                    child: _LabeledField(
                      palette: palette,
                      label: 'Default Sending Identity',
                      child: TextField(
                        controller: _identityCtrl,
                        style: TextStyle(color: palette.text, fontSize: 13),
                        decoration: _inputDecoration(
                          palette,
                          hint: widget.account.emailAddress,
                        ),
                      ),
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 10),
              Row(
                children: [
                  Expanded(
                    child: _LabeledField(
                      palette: palette,
                      label: 'Provider',
                      child: Text(
                        _providerName,
                        style: TextStyle(
                          color: palette.textSecondary,
                          fontSize: 12.5,
                        ),
                      ),
                    ),
                  ),
                  const SizedBox(width: 8),
                  Expanded(
                    child: _LabeledField(
                      palette: palette,
                      label: 'Incoming Protocol',
                      child: DropdownButtonFormField<String>(
                        isExpanded: true,
                        initialValue: _incomingProtocol,
                        decoration: _inputDecoration(palette, hint: ''),
                        items: const [
                          DropdownMenuItem(value: 'imap', child: Text('IMAP')),
                          DropdownMenuItem(value: 'pop3', child: Text('POP3')),
                        ],
                        onChanged: (v) {
                          if (v != null && v != _incomingProtocol) {
                            setState(() {
                              _incomingProtocol = v;
                              if (v == 'pop3' && _inPortCtrl.text == '993') {
                                _inPortCtrl.text = '995';
                              } else if (v == 'imap' &&
                                  _inPortCtrl.text == '995') {
                                _inPortCtrl.text = '993';
                              }
                            });
                          }
                        },
                      ),
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 12),
              _LabeledField(
                palette: palette,
                label: _incomingAuth == 'oauth2'
                    ? 'New OAuth2 Token / Bundle (leave blank to keep stored)'
                    : 'New Password / App Password (leave blank to keep stored)',
                child: TextField(
                  controller: _inPasswordCtrl,
                  obscureText: _incomingAuth != 'oauth2' && _obscurePassword,
                  style: TextStyle(color: palette.text, fontSize: 13),
                  decoration: _inputDecoration(
                    palette,
                    hint: _incomingAuth == 'app_password'
                        ? '16-char App Password (spaces removed automatically)'
                        : 'Stored in Windows Credential Manager',
                    suffix: IconButton(
                      icon: Icon(
                        _obscurePassword
                            ? Icons.visibility_off_rounded
                            : Icons.visibility_rounded,
                        size: 18,
                        color: palette.muted,
                      ),
                      onPressed: () =>
                          setState(() => _obscurePassword = !_obscurePassword),
                    ),
                  ),
                ),
              ),
              const Divider(height: 24),
              Row(
                children: [
                  Expanded(
                    flex: 3,
                    child: _LabeledField(
                      palette: palette,
                      label: '${_incomingProtocol.toUpperCase()} Host',
                      child: TextField(
                        controller: _inHostCtrl,
                        style: TextStyle(color: palette.text, fontSize: 13),
                        decoration: _inputDecoration(palette, hint: 'imap.example.com'),
                      ),
                    ),
                  ),
                  const SizedBox(width: 8),
                  Expanded(
                    child: _LabeledField(
                      palette: palette,
                      label: 'Port',
                      child: TextField(
                        controller: _inPortCtrl,
                        style: TextStyle(color: palette.text, fontSize: 13),
                        decoration: _inputDecoration(palette, hint: '993'),
                      ),
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 10),
              Row(
                children: [
                  Expanded(
                    child: _LabeledField(
                      palette: palette,
                      label: 'Incoming Security',
                      child: DropdownButtonFormField<String>(
                        isExpanded: true,
                        initialValue: _incomingSecurity,
                        decoration: _inputDecoration(palette, hint: ''),
                        items: const [
                          DropdownMenuItem(value: 'ssl_tls', child: Text('SSL/TLS')),
                          DropdownMenuItem(value: 'starttls', child: Text('STARTTLS')),
                          DropdownMenuItem(value: 'none', child: Text('None (local)')),
                        ],
                        onChanged: (v) {
                          if (v != null) setState(() => _incomingSecurity = v);
                        },
                      ),
                    ),
                  ),
                  const SizedBox(width: 8),
                  Expanded(
                    child: _LabeledField(
                      palette: palette,
                      label: 'Incoming Auth',
                      child: DropdownButtonFormField<String>(
                        isExpanded: true,
                        initialValue: _incomingAuth,
                        decoration: _inputDecoration(palette, hint: ''),
                        items: const [
                          DropdownMenuItem(
                            value: 'app_password',
                            child: Text('App Password', overflow: TextOverflow.ellipsis),
                          ),
                          DropdownMenuItem(
                            value: 'password',
                            child: Text('Normal Password', overflow: TextOverflow.ellipsis),
                          ),
                          DropdownMenuItem(
                            value: 'oauth2',
                            child: Text('OAuth2 (Custom)', overflow: TextOverflow.ellipsis),
                          ),
                        ],
                        onChanged: (v) {
                          if (v != null) setState(() => _incomingAuth = v);
                        },
                      ),
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 10),
              _LabeledField(
                palette: palette,
                label: 'Incoming Username',
                child: TextField(
                  controller: _inUserCtrl,
                  style: TextStyle(color: palette.text, fontSize: 13),
                  decoration: _inputDecoration(palette, hint: 'Username'),
                ),
              ),
              const SizedBox(height: 12),
              Row(
                children: [
                  Expanded(
                    flex: 3,
                    child: _LabeledField(
                      palette: palette,
                      label: 'SMTP Host',
                      child: TextField(
                        controller: _outHostCtrl,
                        style: TextStyle(color: palette.text, fontSize: 13),
                        decoration: _inputDecoration(palette, hint: 'smtp.example.com'),
                      ),
                    ),
                  ),
                  const SizedBox(width: 8),
                  Expanded(
                    child: _LabeledField(
                      palette: palette,
                      label: 'Port',
                      child: TextField(
                        controller: _outPortCtrl,
                        style: TextStyle(color: palette.text, fontSize: 13),
                        decoration: _inputDecoration(palette, hint: '465'),
                      ),
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 10),
              Row(
                children: [
                  Expanded(
                    child: _LabeledField(
                      palette: palette,
                      label: 'SMTP Security',
                      child: DropdownButtonFormField<String>(
                        isExpanded: true,
                        initialValue: _smtpSecurity,
                        decoration: _inputDecoration(palette, hint: ''),
                        items: const [
                          DropdownMenuItem(value: 'ssl_tls', child: Text('SSL/TLS')),
                          DropdownMenuItem(value: 'starttls', child: Text('STARTTLS')),
                          DropdownMenuItem(value: 'none', child: Text('None (local)')),
                        ],
                        onChanged: (v) {
                          if (v != null) setState(() => _smtpSecurity = v);
                        },
                      ),
                    ),
                  ),
                  const SizedBox(width: 8),
                  Expanded(
                    child: _LabeledField(
                      palette: palette,
                      label: 'SMTP Auth',
                      child: DropdownButtonFormField<String>(
                        isExpanded: true,
                        initialValue: _smtpAuth,
                        decoration: _inputDecoration(palette, hint: ''),
                        items: const [
                          DropdownMenuItem(
                            value: 'app_password',
                            child: Text('App Password', overflow: TextOverflow.ellipsis),
                          ),
                          DropdownMenuItem(
                            value: 'password',
                            child: Text('Normal Password', overflow: TextOverflow.ellipsis),
                          ),
                          DropdownMenuItem(
                            value: 'oauth2',
                            child: Text('OAuth2 (Custom)', overflow: TextOverflow.ellipsis),
                          ),
                          DropdownMenuItem(
                            value: 'none',
                            child: Text('No Auth', overflow: TextOverflow.ellipsis),
                          ),
                        ],
                        onChanged: (v) {
                          if (v != null) setState(() => _smtpAuth = v);
                        },
                      ),
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 10),
              _LabeledField(
                palette: palette,
                label: 'SMTP Username',
                child: TextField(
                  controller: _outUserCtrl,
                  style: TextStyle(color: palette.text, fontSize: 13),
                  decoration: _inputDecoration(palette, hint: 'Username'),
                ),
              ),
              const SizedBox(height: 10),
              _LabeledField(
                palette: palette,
                label: 'Separate SMTP Password (optional — leave blank to reuse incoming)',
                child: TextField(
                  controller: _outPasswordCtrl,
                  obscureText: _obscurePassword,
                  style: TextStyle(color: palette.text, fontSize: 13),
                  decoration: _inputDecoration(
                    palette,
                    hint: 'Only needed if SMTP uses a different credential',
                  ),
                ),
              ),
              if (_incomingProtocol == 'pop3') ...[
                const SizedBox(height: 4),
                SwitchListTile.adaptive(
                  contentPadding: EdgeInsets.zero,
                  title: Text(
                    'Leave messages on server',
                    style: TextStyle(color: palette.text, fontSize: 12.5),
                  ),
                  value: _leaveOnServer,
                  onChanged: (v) => setState(() => _leaveOnServer = v),
                ),
              ],
              const Divider(height: 24),
              Text(
                'ADVANCED SYNC SETTINGS',
                style: TextStyle(
                  color: palette.muted,
                  fontSize: 10.5,
                  fontWeight: FontWeight.w700,
                  letterSpacing: 0.8,
                ),
              ),
              const SizedBox(height: 8),
              Row(
                children: [
                  Expanded(
                    child: _LabeledField(
                      palette: palette,
                      label: 'Timeout (sec)',
                      child: TextField(
                        controller: _timeoutCtrl,
                        keyboardType: TextInputType.number,
                        style: TextStyle(color: palette.text, fontSize: 13),
                        decoration: _inputDecoration(palette, hint: '30'),
                      ),
                    ),
                  ),
                  const SizedBox(width: 8),
                  Expanded(
                    child: _LabeledField(
                      palette: palette,
                      label: 'Batch size (50–2000)',
                      child: TextField(
                        controller: _batchCtrl,
                        keyboardType: TextInputType.number,
                        style: TextStyle(color: palette.text, fontSize: 13),
                        decoration: _inputDecoration(palette, hint: '400'),
                      ),
                    ),
                  ),
                  const SizedBox(width: 8),
                  Expanded(
                    child: _LabeledField(
                      palette: palette,
                      label: 'Max concurrency',
                      child: TextField(
                        controller: _concurrencyCtrl,
                        keyboardType: TextInputType.number,
                        style: TextStyle(color: palette.text, fontSize: 13),
                        decoration: _inputDecoration(palette, hint: '2'),
                      ),
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 8),
              Row(
                children: [
                  Expanded(
                    child: _LabeledField(
                      palette: palette,
                      label: 'Sync interval',
                      child: DropdownButtonFormField<int>(
                        isExpanded: true,
                        initialValue: _syncIntervalMinutes,
                        decoration: _inputDecoration(palette, hint: ''),
                        items: const [
                          DropdownMenuItem(value: 0, child: Text('Manual')),
                          DropdownMenuItem(value: 1, child: Text('Every 1 min')),
                          DropdownMenuItem(value: 5, child: Text('Every 5 min')),
                          DropdownMenuItem(value: 10, child: Text('Every 10 min')),
                          DropdownMenuItem(value: 15, child: Text('Every 15 min')),
                          DropdownMenuItem(value: 30, child: Text('Every 30 min')),
                        ],
                        onChanged: (v) {
                          if (v != null) {
                            setState(() => _syncIntervalMinutes = v);
                          }
                        },
                      ),
                    ),
                  ),
                  const SizedBox(width: 12),
                  Expanded(
                    child: SwitchListTile.adaptive(
                      contentPadding: EdgeInsets.zero,
                      title: Text(
                        'Auto sync',
                        style: TextStyle(color: palette.text, fontSize: 12.5),
                      ),
                      value: _autoSyncEnabled,
                      onChanged: (v) => setState(() => _autoSyncEnabled = v),
                    ),
                  ),
                ],
              ),
              if (_statusMessage != null) ...[
                const SizedBox(height: 12),
                _statusIsError
                    ? _ErrorBanner(message: _statusMessage!)
                    : _SuccessBanner(message: _statusMessage!),
              ],
              if (_report != null) ...[
                const SizedBox(height: 8),
                if (_report!['incoming'] != null)
                  _VerificationSideTile(
                    palette: palette,
                    side: Map<String, dynamic>.from(_report!['incoming'] as Map),
                  ),
                const SizedBox(height: 6),
                if (_report!['outgoing'] != null)
                  _VerificationSideTile(
                    palette: palette,
                    side: Map<String, dynamic>.from(_report!['outgoing'] as Map),
                  ),
              ],
              const SizedBox(height: 18),
              Row(
                children: [
                  OutlinedButton(
                    onPressed: _isTesting || _isSaving ? null : _test,
                    child: Text(_isTesting ? 'Testing…' : 'Test Connection'),
                  ),
                  const Spacer(),
                  TextButton(
                    onPressed: () => Navigator.of(context).pop(),
                    child: const Text('Cancel'),
                  ),
                  const SizedBox(width: 8),
                  FilledButton(
                    style: FilledButton.styleFrom(
                      backgroundColor: palette.accent,
                      foregroundColor: palette.actionText,
                    ),
                    onPressed: _isSaving ? null : _save,
                    child: Text(_isSaving ? 'Saving…' : 'Save'),
                  ),
                ],
              ),
            ],
          ),
          ),
        ),
      ),
    );
  }
}

class _FeatureBullet extends StatelessWidget {
  final CelestialThemePalette palette;
  final IconData icon;
  final String title;
  final String subtitle;

  const _FeatureBullet({
    required this.palette,
    required this.icon,
    required this.title,
    required this.subtitle,
  });

  @override
  Widget build(BuildContext context) {
    return Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Container(
          width: 32,
          height: 32,
          decoration: BoxDecoration(
            color: palette.accent.withValues(alpha: 0.12),
            borderRadius: BorderRadius.circular(9),
          ),
          child: Icon(icon, size: 17, color: palette.accent),
        ),
        const SizedBox(width: 12),
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                title,
                style: TextStyle(
                  color: palette.text,
                  fontSize: 13,
                  fontWeight: FontWeight.w600,
                ),
              ),
              const SizedBox(height: 2),
              Text(
                subtitle,
                style: TextStyle(
                  color: palette.muted,
                  fontSize: 12,
                  height: 1.35,
                ),
              ),
            ],
          ),
        ),
      ],
    );
  }
}

class _LabeledField extends StatelessWidget {
  final CelestialThemePalette palette;
  final String label;
  final Widget child;

  const _LabeledField({
    required this.palette,
    required this.label,
    required this.child,
  });

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          label,
          style: TextStyle(
            color: palette.textSecondary,
            fontSize: 12,
            fontWeight: FontWeight.w500,
          ),
        ),
        const SizedBox(height: 6),
        child,
      ],
    );
  }
}

class _SummaryCard extends StatelessWidget {
  final CelestialThemePalette palette;
  final String title;
  final List<(String, String)> rows;

  const _SummaryCard({
    required this.palette,
    required this.title,
    required this.rows,
  });

  @override
  Widget build(BuildContext context) {
    return Container(
      width: double.infinity,
      padding: const EdgeInsets.all(14),
      decoration: BoxDecoration(
        color: palette.soft,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: palette.border),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            title,
            style: TextStyle(
              color: palette.muted,
              fontSize: 10.5,
              fontWeight: FontWeight.w700,
              letterSpacing: 0.7,
            ),
          ),
          const SizedBox(height: 8),
          for (final (k, v) in rows)
            Padding(
              padding: const EdgeInsets.symmetric(vertical: 2.5),
              child: Row(
                children: [
                  SizedBox(
                    width: 120,
                    child: Text(
                      k,
                      style: TextStyle(color: palette.muted, fontSize: 12),
                    ),
                  ),
                  Expanded(
                    child: Text(
                      v,
                      style: TextStyle(
                        color: palette.text,
                        fontSize: 12.5,
                        fontWeight: FontWeight.w500,
                      ),
                    ),
                  ),
                ],
              ),
            ),
        ],
      ),
    );
  }
}

class _VerificationSideTile extends StatelessWidget {
  final CelestialThemePalette palette;
  final Map<String, dynamic> side;

  const _VerificationSideTile({required this.palette, required this.side});

  @override
  Widget build(BuildContext context) {
    final ok = side['ok'] == true;
    final color = ok ? palette.statusOnline : Colors.redAccent;
    final directionRaw = (side['direction'] as String? ?? '').toLowerCase();
    final protocol = (side['protocol'] as String? ?? '').toUpperCase();
    final host = side['host'] as String? ?? '';
    final port = side['port'];
    final directionLabel = directionRaw == 'outgoing'
        ? 'Outgoing Mail ($protocol)'
        : directionRaw == 'incoming'
        ? 'Incoming Mail ($protocol)'
        : protocol.isNotEmpty
        ? protocol
        : 'Connection';
    final endpoint = host.isNotEmpty
        ? (port != null ? '$host:$port' : host)
        : '';
    final likelyCause = side['likely_cause'] as String?;
    final suggestion = side['suggestion'] as String?;
    final summary = side['summary'] as String? ?? '';
    final usernameUsed = side['username_used'] as String?;
    final credNote = side['credential_note'] as String?;

    return Container(
      width: double.infinity,
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: color.withValues(alpha: 0.08),
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: color.withValues(alpha: 0.35)),
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Icon(
            ok ? Icons.check_circle_outline_rounded : Icons.error_outline_rounded,
            size: 17,
            color: color,
          ),
          const SizedBox(width: 9),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  endpoint.isNotEmpty
                      ? '$directionLabel · $endpoint'
                      : directionLabel,
                  style: TextStyle(
                    color: palette.text,
                    fontSize: 12.2,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                const SizedBox(height: 2),
                Text(
                  summary,
                  style: TextStyle(
                    color: ok ? palette.textSecondary : Colors.redAccent,
                    fontSize: 11.8,
                    height: 1.35,
                  ),
                ),
                if (usernameUsed != null && usernameUsed.isNotEmpty) ...[
                  const SizedBox(height: 4),
                  Text(
                    'Username: $usernameUsed${credNote != null && credNote.isNotEmpty ? ' · $credNote' : ''}',
                    style: TextStyle(
                      color: palette.muted,
                      fontSize: 11,
                      height: 1.3,
                    ),
                  ),
                ],
                if (!ok && likelyCause != null && likelyCause.trim().isNotEmpty) ...[
                  const SizedBox(height: 5),
                  Text(
                    'Likely cause: $likelyCause',
                    style: TextStyle(
                      color: palette.textSecondary,
                      fontSize: 11.5,
                      height: 1.35,
                    ),
                  ),
                ],
                if (!ok && suggestion != null && suggestion.trim().isNotEmpty) ...[
                  const SizedBox(height: 4),
                  Text(
                    'Suggested fix: $suggestion',
                    style: TextStyle(
                      color: palette.muted,
                      fontSize: 11.5,
                      height: 1.35,
                    ),
                  ),
                ],
              ],
            ),
          ),
        ],
      ),
    );
  }
}

class _ErrorBanner extends StatelessWidget {
  final String message;
  const _ErrorBanner({required this.message});

  @override
  Widget build(BuildContext context) {
    return Container(
      width: double.infinity,
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: Colors.redAccent.withValues(alpha: 0.1),
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: Colors.redAccent.withValues(alpha: 0.35)),
      ),
      child: Text(
        message,
        style: const TextStyle(color: Colors.redAccent, fontSize: 12.5, height: 1.4),
      ),
    );
  }
}

class _SuccessBanner extends StatelessWidget {
  final String message;
  const _SuccessBanner({required this.message});

  @override
  Widget build(BuildContext context) {
    return Container(
      width: double.infinity,
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: Colors.green.withValues(alpha: 0.1),
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: Colors.green.withValues(alpha: 0.35)),
      ),
      child: Text(
        message,
        style: const TextStyle(color: Colors.green, fontSize: 12.5, height: 1.4),
      ),
    );
  }
}

InputDecoration _inputDecoration(
  CelestialThemePalette palette, {
  required String hint,
  Widget? suffix,
}) {
  return InputDecoration(
    hintText: hint,
    hintStyle: TextStyle(color: palette.muted, fontSize: 12.5),
    filled: true,
    fillColor: palette.soft,
    isDense: true,
    contentPadding: const EdgeInsets.symmetric(horizontal: 12, vertical: 11),
    border: OutlineInputBorder(
      borderRadius: BorderRadius.circular(10),
      borderSide: BorderSide(color: palette.border),
    ),
    enabledBorder: OutlineInputBorder(
      borderRadius: BorderRadius.circular(10),
      borderSide: BorderSide(color: palette.border),
    ),
    focusedBorder: OutlineInputBorder(
      borderRadius: BorderRadius.circular(10),
      borderSide: BorderSide(color: palette.accent, width: 1.4),
    ),
    suffixIcon: suffix,
  );
}
