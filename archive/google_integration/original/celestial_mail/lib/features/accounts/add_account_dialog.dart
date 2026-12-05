import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:url_launcher/url_launcher.dart';

import '../../core/auth/oauth_service.dart';
import '../../core/auth/server_autodiscovery.dart';
import '../../core/models/email_account.dart';
import '../../core/theme/celestial_colors.dart';
import '../mail/mail_provider.dart';
import '../../core/rust/native_mail_service.dart';

/// Interactive Add Account Dialog matching Page 1, Page 14, and Page 15
/// of the CELESTIAL Mail 96-page design PDF specification.
class AddAccountDialog extends ConsumerStatefulWidget {
  const AddAccountDialog({super.key});

  @override
  ConsumerState<AddAccountDialog> createState() => _AddAccountDialogState();
}

class _AddAccountDialogState extends ConsumerState<AddAccountDialog> {
  ProviderType _selectedProvider = ProviderType.gmail;
  final _emailController = TextEditingController();
  final _nameController = TextEditingController();
  final _passwordController = TextEditingController();
  final _imapHostController = TextEditingController(text: 'imap.gmail.com');
  final _imapPortController = TextEditingController(text: '993');
  final _smtpHostController = TextEditingController(text: 'smtp.gmail.com');
  final _smtpPortController = TextEditingController(text: '465');

  bool _useOAuth = true;
  bool _isSigningInOAuth = false;
  bool _isLoadingOAuthConfig = true;
  int _oauthConfigLoadGeneration = 0;
  OAuthCancellationToken? _oauthCancelToken;
  String _oauthClientId = '';
  String _oauthClientSecret = '';
  String? _oauthCredentialJson;
  String? _oauthAuthorizedEmail;

  bool _obscurePassword = true;
  bool _showAdvanced = false;
  bool _imapSsl = true;
  bool _smtpSsl = true;
  bool _isConnecting = false;
  bool _isTesting = false;
  bool _isDetectingServers = false;
  String? _errorMessage;
  String? _testSuccessMessage;
  String? _autoDetectMessage;
  String _incomingProtocol = 'imap';

  bool get _supportsOAuth => OAuthService.supportsOAuth(_selectedProvider);
  bool get _isOAuthActive => _supportsOAuth && _useOAuth;

  @override
  void initState() {
    super.initState();
    _loadSavedOAuthClientId();
  }

  Future<void> _loadSavedOAuthClientId() async {
    final generation = ++_oauthConfigLoadGeneration;
    final provider = _selectedProvider;
    final desc = OAuthService.descriptorFor(provider);
    if (desc == null) {
      if (mounted && generation == _oauthConfigLoadGeneration) {
        setState(() => _isLoadingOAuthConfig = false);
      }
      return;
    }
    if (!NativeMailService.instance.isReady) {
      if (mounted && generation == _oauthConfigLoadGeneration) {
        setState(() {
          _oauthClientId = desc.defaultClientId;
          _oauthClientSecret = desc.defaultClientSecret;
          _isLoadingOAuthConfig = false;
        });
      }
      return;
    }
    try {
      final settings = await ref.read(mailRepositoryProvider).getSettings();
      final effectiveId = OAuthService.resolveClientId(desc, settings);
      String? vaultSecret;
      if (desc.supportsOptionalClientSecret &&
          desc.clientSecretVaultKey != null) {
        vaultSecret = await ref
            .read(mailRepositoryProvider)
            .getOAuthClientSecret(desc.clientSecretVaultKey!);
      }
      final savedSecret = OAuthService.resolveClientSecret(desc, vaultSecret);
      if (mounted && generation == _oauthConfigLoadGeneration) {
        setState(() {
          _oauthClientId = effectiveId;
          _oauthClientSecret = savedSecret;
          _isLoadingOAuthConfig = false;
        });
      }
    } catch (_) {
      if (mounted && generation == _oauthConfigLoadGeneration) {
        setState(() {
          _oauthClientId = desc.defaultClientId;
          _oauthClientSecret = desc.defaultClientSecret;
          _isLoadingOAuthConfig = false;
        });
      }
    }
  }

  @override
  void dispose() {
    _oauthCancelToken?.cancel();
    _emailController.dispose();
    _nameController.dispose();
    _passwordController.dispose();
    _imapHostController.dispose();
    _imapPortController.dispose();
    _smtpHostController.dispose();
    _smtpPortController.dispose();
    super.dispose();
  }

  void _onProviderChanged(ProviderType type) {
    setState(() {
      _selectedProvider = type;
      _oauthClientId = '';
      _oauthClientSecret = '';
      _isLoadingOAuthConfig = true;
      // Yahoo defaults to App Password unless the user explicitly switches to OAuth 2.0
      _useOAuth =
          OAuthService.supportsOAuth(type) && type != ProviderType.yahoo;
      _oauthCredentialJson = null;
      _oauthAuthorizedEmail = null;
      _testSuccessMessage = null;
      _autoDetectMessage = null;
      _errorMessage = null;
      _showAdvanced =
          type == ProviderType.genericImap || type == ProviderType.genericPop3;
      switch (type) {
        case ProviderType.gmail:
          _incomingProtocol = 'imap';
          _imapHostController.text = 'imap.gmail.com';
          _imapPortController.text = '993';
          _imapSsl = true;
          _smtpHostController.text = 'smtp.gmail.com';
          _smtpPortController.text = '465';
          _smtpSsl = true;
          break;
        case ProviderType.microsoft365:
        case ProviderType.outlook:
          _incomingProtocol = 'imap';
          _imapHostController.text = 'outlook.office365.com';
          _imapPortController.text = '993';
          _imapSsl = true;
          _smtpHostController.text = 'smtp.office365.com';
          _smtpPortController.text = '587';
          _smtpSsl = false;
          break;
        case ProviderType.icloud:
          _incomingProtocol = 'imap';
          _imapHostController.text = 'imap.mail.me.com';
          _imapPortController.text = '993';
          _imapSsl = true;
          _smtpHostController.text = 'smtp.mail.me.com';
          _smtpPortController.text = '587';
          _smtpSsl = false;
          break;
        case ProviderType.yahoo:
          _incomingProtocol = 'imap';
          _imapHostController.text = 'imap.mail.yahoo.com';
          _imapPortController.text = '993';
          _imapSsl = true;
          _smtpHostController.text = 'smtp.mail.yahoo.com';
          _smtpPortController.text = '465';
          _smtpSsl = true;
          break;
        case ProviderType.genericPop3:
          _incomingProtocol = 'pop3';
          _imapHostController.text = 'pop.domain.com';
          _imapPortController.text = '995';
          _imapSsl = true;
          _smtpHostController.text = 'smtp.domain.com';
          _smtpPortController.text = '465';
          _smtpSsl = true;
          break;
        default:
          _incomingProtocol = 'imap';
          _imapHostController.text = 'mail.domain.com';
          _imapPortController.text = '993';
          _imapSsl = true;
          _smtpHostController.text = 'mail.domain.com';
          _smtpPortController.text = '465';
          _smtpSsl = true;
      }
    });
    _loadSavedOAuthClientId();
  }

  String _connectButtonLabel(ProviderType provider) {
    switch (provider) {
      case ProviderType.gmail:
        return 'Connect Google';
      case ProviderType.microsoft365:
      case ProviderType.outlook:
        return 'Connect Microsoft';
      default:
        return 'Connect ${OAuthService.descriptorFor(provider)?.displayName ?? provider.name}';
    }
  }

  bool _isDuplicateAccount(String email) {
    final normalized = email.trim().toLowerCase();
    if (normalized.isEmpty) return false;
    return ref
        .read(mailProvider)
        .accounts
        .any((a) => a.emailAddress.trim().toLowerCase() == normalized);
  }

  void _cancelOAuthSignIn() {
    _oauthCancelToken?.cancel();
    if (mounted) {
      setState(() {
        _isSigningInOAuth = false;
        _oauthCancelToken = null;
        _errorMessage = 'Browser authorization was cancelled.';
      });
    }
  }

  Future<void> _handleOAuthSignIn() async {
    final desc = OAuthService.descriptorFor(_selectedProvider);
    if (desc == null || _isLoadingOAuthConfig) return;

    final clientId = _oauthClientId.trim();
    if (clientId.isEmpty) {
      setState(() {
        _errorMessage =
            '${desc.displayName} OAuth sign-in is unavailable because this app build has no public client ID configured. Use a supported app-password or IMAP/SMTP connection instead.';
      });
      return;
    }

    final enteredEmail = _emailController.text.trim();
    if (enteredEmail.isNotEmpty && _isDuplicateAccount(enteredEmail)) {
      setState(() {
        _errorMessage =
            'An account for $enteredEmail is already connected. Use Reconnect in Settings > Accounts to re-authorize it.';
      });
      return;
    }

    final cancelToken = OAuthCancellationToken();
    setState(() {
      _isSigningInOAuth = true;
      _oauthCancelToken = cancelToken;
      _errorMessage = null;
      _testSuccessMessage = null;
    });

    try {
      final clientSecret = desc.supportsOptionalClientSecret
          ? _oauthClientSecret.trim()
          : '';
      final result = await OAuthService.instance.authenticate(
        provider: _selectedProvider,
        clientId: clientId,
        clientSecret: clientSecret.isNotEmpty ? clientSecret : null,
        loginHint: enteredEmail,
        scopeOverride: OAuthService.scopesForProvider(_selectedProvider),
        cancellationToken: cancelToken,
      );

      if (!mounted) return;

      final resolvedEmail =
          (result.email != null && result.email!.trim().contains('@'))
          ? result.email!.trim()
          : enteredEmail;
      final resolvedName = _nameController.text.trim().isNotEmpty
          ? _nameController.text.trim()
          : (result.displayName != null && result.displayName!.trim().isNotEmpty
                ? result.displayName!.trim()
                : (resolvedEmail.contains('@')
                      ? resolvedEmail.split('@').first
                      : desc.displayName));

      setState(() {
        _isSigningInOAuth = false;
        _oauthCancelToken = null;
        _oauthCredentialJson = result.toCredentialJson();
        _oauthAuthorizedEmail = resolvedEmail;
        if (_emailController.text.trim().isEmpty && resolvedEmail.isNotEmpty) {
          _emailController.text = resolvedEmail;
        }
        if (_nameController.text.trim().isEmpty && resolvedName.isNotEmpty) {
          _nameController.text = resolvedName;
        }
      });

      if (resolvedEmail.contains('@')) {
        if (_isDuplicateAccount(resolvedEmail)) {
          setState(() {
            _errorMessage =
                'An account for $resolvedEmail is already connected. Use Reconnect in Settings > Accounts to re-authorize it.';
          });
          return;
        }
        await _handleConnect();
      } else {
        setState(() {
          _testSuccessMessage =
              'Authorized via ${desc.displayName} OAuth 2.0. Enter your email address and click Connect Account to finish.';
        });
      }
    } on OAuthCancelledException {
      if (mounted) {
        setState(() {
          _isSigningInOAuth = false;
          _oauthCancelToken = null;
          _errorMessage = 'Browser authorization was cancelled.';
        });
      }
    } catch (e) {
      if (mounted) {
        setState(() {
          _isSigningInOAuth = false;
          _oauthCancelToken = null;
          _errorMessage = e.toString().replaceFirst('Exception: ', '');
        });
      }
    }
  }

  void _onEmailChanged(String email) {
    if (_oauthCredentialJson != null || _oauthAuthorizedEmail != null) {
      return;
    }
    final domain = email.split('@').last.trim().toLowerCase();
    ProviderType? detected;
    if (domain == 'gmail.com' || domain == 'googlemail.com') {
      detected = ProviderType.gmail;
    } else if (domain == 'outlook.com' ||
        domain == 'hotmail.com' ||
        domain == 'live.com') {
      detected = ProviderType.outlook;
    } else if (domain == 'icloud.com' ||
        domain == 'me.com' ||
        domain == 'mac.com') {
      detected = ProviderType.icloud;
    } else if (domain == 'yahoo.com' || domain == 'ymail.com') {
      detected = ProviderType.yahoo;
    }
    if (detected != null && detected != _selectedProvider) {
      _onProviderChanged(detected);
    }
  }

  AuthMode get _effectiveAuthMode {
    if (_isOAuthActive) return AuthMode.oauth2;
    if (_selectedProvider == ProviderType.gmail ||
        _selectedProvider == ProviderType.icloud ||
        _selectedProvider == ProviderType.yahoo) {
      return AuthMode.appPassword;
    }
    return AuthMode.plainPassword;
  }

  String get _effectiveAuthModeString {
    if (_isOAuthActive) return 'oauth2';
    if (_selectedProvider == ProviderType.gmail ||
        _selectedProvider == ProviderType.icloud ||
        _selectedProvider == ProviderType.yahoo) {
      return 'app_password';
    }
    return 'password';
  }

  Future<void> _handleAutoDetectServers() async {
    final email = _emailController.text.trim();
    if (!email.contains('@')) {
      setState(() {
        _errorMessage = 'Enter your email address first so server settings can be auto-detected.';
      });
      return;
    }

    setState(() {
      _isDetectingServers = true;
      _autoDetectMessage = null;
      _errorMessage = null;
    });

    try {
      final result = await ServerAutodiscovery.discover(
        email,
        preferredProtocol: _incomingProtocol,
      );
      if (!mounted) return;
      if (result != null) {
        setState(() {
          _isDetectingServers = false;
          _incomingProtocol = result.incomingProtocol;
          _imapHostController.text = result.incomingHost;
          _imapPortController.text = result.incomingPort.toString();
          _imapSsl = result.incomingSsl;
          _smtpHostController.text = result.smtpHost;
          _smtpPortController.text = result.smtpPort.toString();
          _smtpSsl = result.smtpSsl;
          _showAdvanced = true;
          _autoDetectMessage =
              'Detected ${result.incomingProtocol.toUpperCase()} & SMTP via ${result.source}.';
        });
      } else {
        setState(() {
          _isDetectingServers = false;
          _showAdvanced = true;
          _autoDetectMessage = 'Could not auto-detect server settings. Enter host and port manually.';
        });
      }
    } catch (e) {
      if (mounted) {
        setState(() {
          _isDetectingServers = false;
          _autoDetectMessage = 'Auto-detection failed: $e';
        });
      }
    }
  }

  Future<void> _handleTestConnection() async {
    final email = _emailController.text.trim();
    final secret = _isOAuthActive
        ? (_oauthCredentialJson ?? '')
        : _passwordController.text;

    if (email.isEmpty || !email.contains('@')) {
      setState(() => _errorMessage = 'Please enter a valid email address');
      return;
    }
    if (secret.isEmpty) {
      setState(
        () => _errorMessage = _isOAuthActive
            ? 'Complete browser OAuth sign-in before testing the connection'
            : 'Please enter your password or app password to test',
      );
      return;
    }
    if (!NativeMailService.instance.isReady) {
      setState(
        () => _errorMessage = 'The native mail engine and local database must be available before the connection can be tested. Your existing mail storage will not be modified.',
      );
      return;
    }

    setState(() {
      _isTesting = true;
      _errorMessage = null;
      _testSuccessMessage = null;
    });

    try {
      final result = await NativeMailService.instance.testConnection(
        email: email,
        password: secret,
        incomingProtocol: _incomingProtocol,
        authMode: _effectiveAuthModeString,
        imapHost: _imapHostController.text.trim(),
        imapPort:
            int.tryParse(_imapPortController.text.trim()) ??
            (_incomingProtocol == 'pop3' ? 995 : 993),
        imapSsl: _imapSsl,
        smtpHost: _smtpHostController.text.trim(),
        smtpPort: int.tryParse(_smtpPortController.text.trim()) ?? 465,
        smtpSsl: _smtpSsl,
      );

      if (mounted) {
        setState(() {
          _isTesting = false;
          _testSuccessMessage = result;
        });
      }
    } catch (e) {
      if (mounted) {
        setState(() {
          _isTesting = false;
          _errorMessage = e.toString().replaceFirst('Exception: ', '');
        });
      }
    }
  }

  Future<void> _handleConnect() async {
    final email = _emailController.text.trim();
    final name = _nameController.text.trim();
    final secret = _isOAuthActive
        ? (_oauthCredentialJson ?? '')
        : _passwordController.text;

    if (email.isEmpty || !email.contains('@')) {
      setState(() => _errorMessage = 'Please enter a valid email address');
      return;
    }
    if (_isDuplicateAccount(email)) {
      setState(
        () => _errorMessage =
            'An account for $email is already connected. Use Reconnect in Settings > Accounts to re-authorize it.',
      );
      return;
    }
    if (name.isEmpty) {
      setState(() => _errorMessage = 'Please enter your display name');
      return;
    }
    if (secret.isEmpty) {
      setState(
        () => _errorMessage = _isOAuthActive
            ? 'Click ${_connectButtonLabel(_selectedProvider)} first to authorize in your browser'
            : 'Please enter a password or app password',
      );
      return;
    }
    if (!NativeMailService.instance.isReady) {
      setState(
        () => _errorMessage = 'The native mail engine and a valid local database must be available before this account can be saved. Browser sign-in can be completed first; existing mail storage will not be modified.',
      );
      return;
    }

    setState(() {
      _isConnecting = true;
      _errorMessage = null;
      _testSuccessMessage = null;
    });

    try {
      await ref
          .read(mailProvider.notifier)
          .addAccount(
            displayName: name,
            emailAddress: email,
            password: secret,
            providerType: _selectedProvider,
            authMode: _effectiveAuthMode,
            incomingProtocol: _incomingProtocol,
            imapHost: _imapHostController.text.trim(),
            imapPort:
                int.tryParse(_imapPortController.text.trim()) ??
                (_incomingProtocol == 'pop3' ? 995 : 993),
            imapSsl: _imapSsl,
            smtpHost: _smtpHostController.text.trim(),
            smtpPort: int.tryParse(_smtpPortController.text.trim()) ?? 465,
            smtpSsl: _smtpSsl,
          );

      if (mounted) {
        Navigator.of(context).pop();
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text(
              'Account $email saved to SQLite and credentials stored in Windows Credential Manager. Starting initial connection and sync…',
            ),
            backgroundColor: const Color(0xFF1E3A8A),
          ),
        );
      }
    } catch (e) {
      if (mounted) {
        setState(() {
          _isConnecting = false;
          _errorMessage = e.toString().replaceFirst('Exception: ', '');
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    return Dialog(
      backgroundColor: Colors.transparent,
      insetPadding: const EdgeInsets.symmetric(horizontal: 40, vertical: 24),
      child: Container(
        width: 680,
        decoration: BoxDecoration(
          color: palette.content,
          borderRadius: BorderRadius.circular(16),
          border: Border.all(color: palette.border, width: 1.0),
          boxShadow: [
            BoxShadow(
              color: Colors.black.withValues(alpha: 0.35),
              blurRadius: 32,
              offset: const Offset(0, 12),
            ),
          ],
        ),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            // 1. Header with Close Button
            Padding(
              padding: const EdgeInsets.fromLTRB(24, 20, 16, 12),
              child: Row(
                children: [
                  Container(
                    width: 36,
                    height: 36,
                    decoration: BoxDecoration(
                      color: palette.accent.withValues(alpha: 0.12),
                      borderRadius: BorderRadius.circular(8),
                    ),
                    child: Icon(
                      Icons.mail_lock_rounded,
                      size: 20,
                      color: palette.accent,
                    ),
                  ),
                  const SizedBox(width: 14),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          'Connect Email Account',
                          style: TextStyle(
                            color: palette.text,
                            fontSize: 17,
                            fontWeight: FontWeight.w700,
                          ),
                        ),
                        const SizedBox(height: 2),
                        Text(
                          'Direct local-first connection · Protected by Windows DPAPI',
                          style: TextStyle(color: palette.muted, fontSize: 12),
                        ),
                      ],
                    ),
                  ),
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
            ),

            const Divider(height: 1),

            // 2. Scrollable Body
            Flexible(
              child: SingleChildScrollView(
                padding: const EdgeInsets.symmetric(
                  horizontal: 24,
                  vertical: 16,
                ),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    // Provider Selector
                    Text(
                      'SELECT SERVICE PROVIDER',
                      style: TextStyle(
                        color: palette.muted,
                        fontSize: 10.5,
                        fontWeight: FontWeight.w700,
                        letterSpacing: 1.0,
                      ),
                    ),
                    const SizedBox(height: 8),

                    Row(
                      children: [
                        Expanded(
                          child: _ProviderCard(
                            title: 'Google / Gmail',
                            subtitle: 'OAuth 2.0 PKCE',
                            icon: Icons.g_mobiledata_rounded,
                            isSelected: _selectedProvider == ProviderType.gmail,
                            onTap: () => _onProviderChanged(ProviderType.gmail),
                            palette: palette,
                          ),
                        ),
                        const SizedBox(width: 10),
                        Expanded(
                          child: _ProviderCard(
                            title: 'Outlook / Microsoft 365',
                            subtitle: 'OAuth 2.0 Website Login',
                            icon: Icons.window_rounded,
                            isSelected:
                                _selectedProvider ==
                                    ProviderType.microsoft365 ||
                                _selectedProvider == ProviderType.outlook,
                            onTap: () =>
                                _onProviderChanged(ProviderType.microsoft365),
                            palette: palette,
                          ),
                        ),
                      ],
                    ),
                    const SizedBox(height: 8),
                    Row(
                      children: [
                        Expanded(
                          child: _ProviderCard(
                            title: 'Apple iCloud',
                            subtitle: 'App-Specific Password',
                            icon: Icons.cloud_outlined,
                            isSelected:
                                _selectedProvider == ProviderType.icloud,
                            onTap: () =>
                                _onProviderChanged(ProviderType.icloud),
                            palette: palette,
                          ),
                        ),
                        const SizedBox(width: 10),
                        Expanded(
                          child: _ProviderCard(
                            title: 'Yahoo Mail',
                            subtitle: 'OAuth 2.0 / App Password',
                            icon: Icons.mail_outline_rounded,
                            isSelected: _selectedProvider == ProviderType.yahoo,
                            onTap: () => _onProviderChanged(ProviderType.yahoo),
                            palette: palette,
                          ),
                        ),
                      ],
                    ),
                    const SizedBox(height: 8),
                    Row(
                      children: [
                        Expanded(
                          child: _ProviderCard(
                            title: 'Generic IMAP / SMTP',
                            subtitle: 'SSL/TLS 993 / 465',
                            icon: Icons.dns_outlined,
                            isSelected:
                                _selectedProvider == ProviderType.genericImap &&
                                _incomingProtocol == 'imap',
                            onTap: () =>
                                _onProviderChanged(ProviderType.genericImap),
                            palette: palette,
                          ),
                        ),
                        const SizedBox(width: 10),
                        Expanded(
                          child: _ProviderCard(
                            title: 'Generic POP3 / SMTP',
                            subtitle: 'SSL/TLS 995 / 465',
                            icon: Icons.inbox_outlined,
                            isSelected: _incomingProtocol == 'pop3',
                            onTap: () =>
                                _onProviderChanged(ProviderType.genericPop3),
                            palette: palette,
                          ),
                        ),
                      ],
                    ),

                    const SizedBox(height: 16),

                    // Success Verification Message Banner
                    if (_testSuccessMessage != null) ...[
                      Container(
                        padding: const EdgeInsets.all(10),
                        decoration: BoxDecoration(
                          color: Colors.green.withValues(alpha: 0.12),
                          borderRadius: BorderRadius.circular(8),
                          border: Border.all(
                            color: Colors.green.withValues(alpha: 0.35),
                          ),
                        ),
                        child: Row(
                          children: [
                            const Icon(
                              Icons.check_circle_outline_rounded,
                              color: Colors.greenAccent,
                              size: 16,
                            ),
                            const SizedBox(width: 8),
                            Expanded(
                              child: Text(
                                _testSuccessMessage!,
                                style: const TextStyle(
                                  color: Colors.greenAccent,
                                  fontSize: 12,
                                  fontWeight: FontWeight.w500,
                                ),
                              ),
                            ),
                          ],
                        ),
                      ),
                      const SizedBox(height: 14),
                    ],

                    const SizedBox(height: 20),

                    // Error Message Banner
                    if (_errorMessage != null) ...[
                      Container(
                        padding: const EdgeInsets.all(10),
                        decoration: BoxDecoration(
                          color: Colors.red.withValues(alpha: 0.1),
                          borderRadius: BorderRadius.circular(8),
                          border: Border.all(
                            color: Colors.red.withValues(alpha: 0.3),
                          ),
                        ),
                        child: Row(
                          children: [
                            const Icon(
                              Icons.error_outline_rounded,
                              color: Colors.redAccent,
                              size: 16,
                            ),
                            const SizedBox(width: 8),
                            Expanded(
                              child: Text(
                                _errorMessage!,
                                style: const TextStyle(
                                  color: Colors.redAccent,
                                  fontSize: 12,
                                ),
                              ),
                            ),
                          ],
                        ),
                      ),
                      const SizedBox(height: 14),
                    ],

                    if (_supportsOAuth) ...[
                      Text(
                        'AUTHENTICATION METHOD',
                        style: TextStyle(
                          color: palette.muted,
                          fontSize: 10.5,
                          fontWeight: FontWeight.w700,
                          letterSpacing: 1.0,
                        ),
                      ),
                      const SizedBox(height: 8),
                      Row(
                        children: [
                          Expanded(
                            child: _AuthMethodTab(
                              title: _selectedProvider == ProviderType.gmail
                                  ? 'Google OAuth 2.0 (Browser)'
                                  : 'OAuth 2.0 (Browser)',
                              icon: Icons.open_in_browser_rounded,
                              isSelected: _useOAuth,
                              onTap: () => setState(() {
                                _useOAuth = true;
                                _errorMessage = null;
                              }),
                              palette: palette,
                            ),
                          ),
                          const SizedBox(width: 10),
                          Expanded(
                            child: _AuthMethodTab(
                              title: _selectedProvider == ProviderType.gmail
                                  ? 'App Password (Manual)'
                                  : 'Password (Manual)',
                              icon: Icons.key_rounded,
                              isSelected: !_useOAuth,
                              onTap: () => setState(() {
                                _useOAuth = false;
                                _errorMessage = null;
                              }),
                              palette: palette,
                            ),
                          ),
                        ],
                      ),
                      const SizedBox(height: 16),
                    ],

                    // Input: Display Name
                    _InputField(
                      label: 'YOUR NAME',
                      hintText: 'e.g., Sarah Connor',
                      controller: _nameController,
                      palette: palette,
                    ),

                    const SizedBox(height: 14),

                    // Input: Email Address
                    _InputField(
                      label: 'EMAIL ADDRESS',
                      hintText: 'name@example.com',
                      controller: _emailController,
                      onChanged: _onEmailChanged,
                      palette: palette,
                    ),

                    const SizedBox(height: 14),

                    // Authentication Credentials: OAuth 2.0 Browser Flow OR Password/App Password
                    if (_isOAuthActive) ...[
                      Container(
                        padding: const EdgeInsets.all(14),
                        decoration: BoxDecoration(
                          color: palette.accent.withValues(alpha: 0.08),
                          borderRadius: BorderRadius.circular(10),
                          border: Border.all(
                            color: palette.accent.withValues(alpha: 0.28),
                          ),
                        ),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Row(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Icon(
                                  Icons.verified_user_outlined,
                                  size: 17,
                                  color: palette.accent,
                                ),
                                const SizedBox(width: 8),
                                Expanded(
                                  child: Text(
                                    'Sign in securely with your ${OAuthService.descriptorFor(_selectedProvider)?.displayName ?? ''} account in your browser.',
                                    style: TextStyle(
                                      color: palette.text,
                                      fontSize: 11.5,
                                      height: 1.4,
                                    ),
                                  ),
                                ),
                              ],
                            ),
                            const SizedBox(height: 12),
                            Row(
                              children: [
                                ElevatedButton.icon(
                                  onPressed:
                                      _isSigningInOAuth || _isLoadingOAuthConfig
                                      ? null
                                      : _handleOAuthSignIn,
                                  icon: _isSigningInOAuth
                                      ? const SizedBox(
                                          width: 14,
                                          height: 14,
                                          child: CircularProgressIndicator(
                                            strokeWidth: 2,
                                            color: Colors.white,
                                          ),
                                        )
                                      : const Icon(
                                          Icons.login_rounded,
                                          size: 16,
                                        ),
                                  label: Text(
                                    _isLoadingOAuthConfig
                                        ? 'Loading saved OAuth settings…'
                                        : _isSigningInOAuth
                                        ? 'Waiting for browser authorization…'
                                        : (_oauthCredentialJson != null
                                              ? 'Reconnect ${OAuthService.descriptorFor(_selectedProvider)?.displayName}'
                                              : _connectButtonLabel(
                                                  _selectedProvider,
                                                )),
                                    style: const TextStyle(
                                      fontSize: 12.5,
                                      fontWeight: FontWeight.w600,
                                    ),
                                  ),
                                  style: ElevatedButton.styleFrom(
                                    backgroundColor: palette.accent,
                                    foregroundColor: palette.actionText,
                                    padding: const EdgeInsets.symmetric(
                                      horizontal: 16,
                                      vertical: 11,
                                    ),
                                    shape: RoundedRectangleBorder(
                                      borderRadius: BorderRadius.circular(8),
                                    ),
                                    elevation: 0,
                                  ),
                                ),
                                if (_isSigningInOAuth) ...[
                                  const SizedBox(width: 10),
                                  OutlinedButton(
                                    onPressed: _cancelOAuthSignIn,
                                    style: OutlinedButton.styleFrom(
                                      foregroundColor: palette.text,
                                      side: BorderSide(color: palette.border),
                                      padding: const EdgeInsets.symmetric(
                                        horizontal: 12,
                                        vertical: 11,
                                      ),
                                      shape: RoundedRectangleBorder(
                                        borderRadius: BorderRadius.circular(8),
                                      ),
                                    ),
                                    child: const Text(
                                      'Cancel',
                                      style: TextStyle(fontSize: 12),
                                    ),
                                  ),
                                ],
                                if (!_isSigningInOAuth &&
                                    _oauthCredentialJson != null) ...[
                                  const SizedBox(width: 12),
                                  Expanded(
                                    child: Text(
                                      'Token ready${_oauthAuthorizedEmail != null && _oauthAuthorizedEmail!.isNotEmpty ? ' ($_oauthAuthorizedEmail)' : ''}',
                                      maxLines: 1,
                                      overflow: TextOverflow.ellipsis,
                                      style: const TextStyle(
                                        color: Colors.greenAccent,
                                        fontSize: 12,
                                        fontWeight: FontWeight.w600,
                                      ),
                                    ),
                                  ),
                                ],
                              ],
                            ),
                          ],
                        ),
                      ),
                    ] else ...[
                      Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          if (_selectedProvider == ProviderType.gmail)
                            Container(
                              margin: const EdgeInsets.only(bottom: 10),
                              padding: const EdgeInsets.all(10),
                              decoration: BoxDecoration(
                                color: palette.accent.withValues(alpha: 0.1),
                                borderRadius: BorderRadius.circular(8),
                                border: Border.all(
                                  color: palette.accent.withValues(alpha: 0.3),
                                ),
                              ),
                              child: Row(
                                crossAxisAlignment: CrossAxisAlignment.start,
                                children: [
                                  Icon(
                                    Icons.info_outline_rounded,
                                    size: 16,
                                    color: palette.accent,
                                  ),
                                  const SizedBox(width: 8),
                                  Expanded(
                                    child: Text(
                                      'Manual App Password mode: Google requires a 16-character App Password (with 2-Step Verification turned on at myaccount.google.com/apppasswords). Or switch to Google OAuth 2.0 above.',
                                      style: TextStyle(
                                        color: palette.text,
                                        fontSize: 11.5,
                                        height: 1.35,
                                      ),
                                    ),
                                  ),
                                ],
                              ),
                            ),
                          if (_selectedProvider == ProviderType.icloud)
                            Container(
                              margin: const EdgeInsets.only(bottom: 10),
                              padding: const EdgeInsets.all(10),
                              decoration: BoxDecoration(
                                color: palette.accent.withValues(alpha: 0.1),
                                borderRadius: BorderRadius.circular(8),
                                border: Border.all(
                                  color: palette.accent.withValues(alpha: 0.3),
                                ),
                              ),
                              child: Column(
                                crossAxisAlignment: CrossAxisAlignment.start,
                                children: [
                                  Row(
                                    crossAxisAlignment:
                                        CrossAxisAlignment.start,
                                    children: [
                                      Icon(
                                        Icons.info_outline_rounded,
                                        size: 16,
                                        color: palette.accent,
                                      ),
                                      const SizedBox(width: 8),
                                      Expanded(
                                        child: Text(
                                          'CELESTIAL connects to iCloud Mail over IMAP/SMTP using an app-specific password. Apple Account browser authorization is not implemented in CELESTIAL; never enter your primary Apple Account password here. Generate an app-specific password:\n'
                                          '1. Sign in at account.apple.com with Two-Factor Authentication enabled.\n'
                                          '2. Go to Sign-In and Security → App-Specific Passwords → Generate.\n'
                                          '3. Copy the 16-character password (xxxx-xxxx-xxxx-xxxx) and paste it below.',
                                          style: TextStyle(
                                            color: palette.text,
                                            fontSize: 11.5,
                                            height: 1.4,
                                          ),
                                        ),
                                      ),
                                    ],
                                  ),
                                  const SizedBox(height: 6),
                                  Align(
                                    alignment: Alignment.centerRight,
                                    child: TextButton.icon(
                                      onPressed: () => launchUrl(
                                        Uri.parse('https://account.apple.com'),
                                        mode: LaunchMode.externalApplication,
                                      ),
                                      icon: const Icon(
                                        Icons.open_in_new_rounded,
                                        size: 14,
                                      ),
                                      label: const Text(
                                        'Open account.apple.com',
                                        style: TextStyle(fontSize: 11.5),
                                      ),
                                    ),
                                  ),
                                ],
                              ),
                            ),
                          if (_selectedProvider == ProviderType.yahoo)
                            Container(
                              margin: const EdgeInsets.only(bottom: 10),
                              padding: const EdgeInsets.all(10),
                              decoration: BoxDecoration(
                                color: palette.accent.withValues(alpha: 0.1),
                                borderRadius: BorderRadius.circular(8),
                                border: Border.all(
                                  color: palette.accent.withValues(alpha: 0.3),
                                ),
                              ),
                              child: Row(
                                crossAxisAlignment: CrossAxisAlignment.start,
                                children: [
                                  Icon(
                                    Icons.info_outline_rounded,
                                    size: 16,
                                    color: palette.accent,
                                  ),
                                  const SizedBox(width: 8),
                                  Expanded(
                                    child: Text(
                                      'Yahoo Mail requires an App Password generated in your Yahoo Account Security settings.',
                                      style: TextStyle(
                                        color: palette.text,
                                        fontSize: 11.5,
                                        height: 1.35,
                                      ),
                                    ),
                                  ),
                                ],
                              ),
                            ),
                          Text(
                            _selectedProvider == ProviderType.gmail
                                ? 'GOOGLE APP PASSWORD (16 CHARACTERS)'
                                : _selectedProvider == ProviderType.icloud
                                ? 'APPLE APP-SPECIFIC PASSWORD'
                                : _selectedProvider == ProviderType.yahoo
                                ? 'YAHOO APP PASSWORD'
                                : 'PASSWORD / APP PASSWORD',
                            style: TextStyle(
                              color: palette.muted,
                              fontSize: 10.5,
                              fontWeight: FontWeight.w700,
                              letterSpacing: 0.8,
                            ),
                          ),
                          const SizedBox(height: 6),
                          TextField(
                            controller: _passwordController,
                            obscureText: _obscurePassword,
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 13.5,
                            ),
                            decoration: InputDecoration(
                              hintText: '••••••••••••',
                              hintStyle: TextStyle(
                                color: palette.muted.withValues(alpha: 0.6),
                                fontSize: 13.5,
                              ),
                              filled: true,
                              fillColor: palette.soft,
                              contentPadding: const EdgeInsets.symmetric(
                                horizontal: 14,
                                vertical: 12,
                              ),
                              border: OutlineInputBorder(
                                borderRadius: BorderRadius.circular(8),
                                borderSide: BorderSide(color: palette.border),
                              ),
                              enabledBorder: OutlineInputBorder(
                                borderRadius: BorderRadius.circular(8),
                                borderSide: BorderSide(color: palette.border),
                              ),
                              focusedBorder: OutlineInputBorder(
                                borderRadius: BorderRadius.circular(8),
                                borderSide: BorderSide(color: palette.accent),
                              ),
                              suffixIcon: IconButton(
                                icon: Icon(
                                  _obscurePassword
                                      ? Icons.visibility_off_outlined
                                      : Icons.visibility_outlined,
                                  size: 18,
                                  color: palette.muted,
                                ),
                                onPressed: () => setState(
                                  () => _obscurePassword = !_obscurePassword,
                                ),
                              ),
                            ),
                          ),
                        ],
                      ),
                    ],

                    const SizedBox(height: 12),

                    // Advanced Server Settings Toggle
                    GestureDetector(
                      onTap: () =>
                          setState(() => _showAdvanced = !_showAdvanced),
                      child: Row(
                        children: [
                          Icon(
                            _showAdvanced
                                ? Icons.keyboard_arrow_up_rounded
                                : Icons.keyboard_arrow_down_rounded,
                            size: 18,
                            color: palette.accent,
                          ),
                          const SizedBox(width: 4),
                          Text(
                            _showAdvanced
                                ? 'Hide advanced server configuration'
                                : 'Show advanced server configuration',
                            style: TextStyle(
                              color: palette.accent,
                              fontSize: 12,
                              fontWeight: FontWeight.w500,
                            ),
                          ),
                        ],
                      ),
                    ),

                    if (_showAdvanced) ...[
                      const SizedBox(height: 12),
                      Row(
                        children: [
                          OutlinedButton.icon(
                            onPressed: _isDetectingServers
                                ? null
                                : _handleAutoDetectServers,
                            icon: _isDetectingServers
                                ? const SizedBox(
                                    width: 13,
                                    height: 13,
                                    child: CircularProgressIndicator(
                                      strokeWidth: 2,
                                    ),
                                  )
                                : Icon(
                                    Icons.auto_fix_high_rounded,
                                    size: 15,
                                    color: palette.accent,
                                  ),
                            label: Text(
                              _isDetectingServers
                                  ? 'Detecting…'
                                  : 'Auto-detect server settings',
                              style: TextStyle(
                                fontSize: 12,
                                color: palette.text,
                              ),
                            ),
                            style: OutlinedButton.styleFrom(
                              side: BorderSide(color: palette.border),
                              padding: const EdgeInsets.symmetric(
                                horizontal: 12,
                                vertical: 8,
                              ),
                              shape: RoundedRectangleBorder(
                                borderRadius: BorderRadius.circular(8),
                              ),
                            ),
                          ),
                          if (_autoDetectMessage != null) ...[
                            const SizedBox(width: 10),
                            Expanded(
                              child: Text(
                                _autoDetectMessage!,
                                style: TextStyle(
                                  color: palette.muted,
                                  fontSize: 11.5,
                                ),
                                overflow: TextOverflow.ellipsis,
                                maxLines: 2,
                              ),
                            ),
                          ],
                        ],
                      ),
                      const SizedBox(height: 12),
                      Row(
                        children: [
                          Expanded(
                            flex: 3,
                            child: _InputField(
                              label: _incomingProtocol == 'pop3'
                                  ? 'POP3 HOST'
                                  : 'IMAP HOST',
                              hintText: _incomingProtocol == 'pop3'
                                  ? 'pop.domain.com'
                                  : 'imap.domain.com',
                              controller: _imapHostController,
                              palette: palette,
                            ),
                          ),
                          const SizedBox(width: 10),
                          Expanded(
                            flex: 1,
                            child: _InputField(
                              label: 'PORT',
                              hintText: _incomingProtocol == 'pop3'
                                  ? '995'
                                  : '993',
                              controller: _imapPortController,
                              palette: palette,
                            ),
                          ),
                        ],
                      ),
                      const SizedBox(height: 10),
                      Row(
                        children: [
                          Expanded(
                            flex: 3,
                            child: _InputField(
                              label: 'SMTP HOST',
                              hintText: 'smtp.domain.com',
                              controller: _smtpHostController,
                              palette: palette,
                            ),
                          ),
                          const SizedBox(width: 10),
                          Expanded(
                            flex: 1,
                            child: _InputField(
                              label: 'PORT',
                              hintText: '465',
                              controller: _smtpPortController,
                              palette: palette,
                            ),
                          ),
                        ],
                      ),
                      const SizedBox(height: 10),
                      Row(
                        children: [
                          Checkbox(
                            value: _imapSsl,
                            onChanged: (v) =>
                                setState(() => _imapSsl = v ?? true),
                          ),
                          Text(
                            'Incoming SSL/TLS (off = STARTTLS)',
                            style: TextStyle(color: palette.text, fontSize: 12),
                          ),
                          const SizedBox(width: 16),
                          Checkbox(
                            value: _smtpSsl,
                            onChanged: (v) =>
                                setState(() => _smtpSsl = v ?? true),
                          ),
                          Text(
                            'SMTP SSL/TLS (off = STARTTLS)',
                            style: TextStyle(color: palette.text, fontSize: 12),
                          ),
                        ],
                      ),
                    ],
                  ],
                ),
              ),
            ),

            const Divider(height: 1),

            // 3. Actions Row
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 24, vertical: 16),
              child: Row(
                children: [
                  Icon(Icons.shield_outlined, size: 14, color: palette.muted),
                  const SizedBox(width: 6),
                  Expanded(
                    child: Text(
                      'Stored locally only · Never sent to cloud',
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(color: palette.muted, fontSize: 11),
                    ),
                  ),
                  const SizedBox(width: 12),
                  OutlinedButton(
                    onPressed: (_isConnecting || _isTesting)
                        ? null
                        : _handleTestConnection,
                    style: OutlinedButton.styleFrom(
                      foregroundColor: palette.text,
                      side: BorderSide(color: palette.border),
                      padding: const EdgeInsets.symmetric(
                        horizontal: 14,
                        vertical: 12,
                      ),
                      shape: RoundedRectangleBorder(
                        borderRadius: BorderRadius.circular(8),
                      ),
                    ),
                    child: _isTesting
                        ? const SizedBox(
                            width: 14,
                            height: 14,
                            child: CircularProgressIndicator(strokeWidth: 2),
                          )
                        : const Text(
                            'Test Connection',
                            style: TextStyle(
                              fontWeight: FontWeight.w500,
                              fontSize: 12.5,
                            ),
                          ),
                  ),
                  const SizedBox(width: 8),
                  TextButton(
                    onPressed: (_isConnecting || _isTesting)
                        ? null
                        : () => Navigator.of(context).pop(),
                    child: Text(
                      'Cancel',
                      style: TextStyle(color: palette.muted),
                    ),
                  ),
                  const SizedBox(width: 8),
                  ElevatedButton(
                    onPressed: (_isConnecting || _isTesting)
                        ? null
                        : _handleConnect,
                    style: ElevatedButton.styleFrom(
                      backgroundColor: palette.accent,
                      foregroundColor: palette.actionText,
                      padding: const EdgeInsets.symmetric(
                        horizontal: 18,
                        vertical: 12,
                      ),
                      shape: RoundedRectangleBorder(
                        borderRadius: BorderRadius.circular(8),
                      ),
                      elevation: 0,
                    ),
                    child: _isConnecting
                        ? const SizedBox(
                            width: 16,
                            height: 16,
                            child: CircularProgressIndicator(
                              strokeWidth: 2,
                              color: Colors.white,
                            ),
                          )
                        : const Text(
                            'Connect Account',
                            style: TextStyle(
                              fontWeight: FontWeight.w600,
                              fontSize: 13,
                            ),
                          ),
                  ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _AuthMethodTab extends StatelessWidget {
  final String title;
  final IconData icon;
  final bool isSelected;
  final VoidCallback onTap;
  final CelestialThemePalette palette;

  const _AuthMethodTab({
    required this.title,
    required this.icon,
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
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
          decoration: BoxDecoration(
            color: isSelected ? palette.selectedNav : (palette.page),
            borderRadius: BorderRadius.circular(8),
            border: Border.all(
              color: isSelected ? palette.accent : palette.border,
              width: isSelected ? 1.4 : 1.0,
            ),
          ),
          child: Row(
            children: [
              Icon(
                icon,
                size: 16,
                color: isSelected ? palette.accent : palette.muted,
              ),
              const SizedBox(width: 8),
              Expanded(
                child: Text(
                  title,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                    color: isSelected ? Colors.white : palette.text,
                    fontSize: 12,
                    fontWeight: isSelected ? FontWeight.w600 : FontWeight.w500,
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class _ProviderCard extends StatelessWidget {
  final String title;
  final String subtitle;
  final IconData icon;
  final bool isSelected;
  final VoidCallback onTap;
  final CelestialThemePalette palette;

  const _ProviderCard({
    required this.title,
    required this.subtitle,
    required this.icon,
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
          padding: const EdgeInsets.all(12),
          decoration: BoxDecoration(
            color: isSelected ? palette.selectedNav : (palette.page),
            borderRadius: BorderRadius.circular(10),
            border: Border.all(
              color: isSelected ? palette.accent : palette.border,
              width: isSelected ? 1.5 : 1.0,
            ),
          ),
          child: Row(
            children: [
              Icon(
                icon,
                size: 22,
                color: isSelected ? palette.accent : palette.muted,
              ),
              const SizedBox(width: 10),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      title,
                      style: TextStyle(
                        color: isSelected ? Colors.white : palette.text,
                        fontSize: 12.5,
                        fontWeight: FontWeight.w600,
                      ),
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                    ),
                    Text(
                      subtitle,
                      style: TextStyle(
                        color: isSelected ? palette.accent : palette.muted,
                        fontSize: 10.5,
                      ),
                    ),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class _InputField extends StatelessWidget {
  final String label;
  final String hintText;
  final TextEditingController controller;
  final ValueChanged<String>? onChanged;
  final CelestialThemePalette palette;

  const _InputField({
    required this.label,
    required this.hintText,
    required this.controller,
    this.onChanged,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          label,
          style: TextStyle(
            color: palette.muted,
            fontSize: 10.5,
            fontWeight: FontWeight.w700,
            letterSpacing: 0.8,
          ),
        ),
        const SizedBox(height: 6),
        TextField(
          controller: controller,
          onChanged: onChanged,
          obscureText: false,
          style: TextStyle(color: palette.text, fontSize: 13.5),
          decoration: InputDecoration(
            hintText: hintText,
            hintStyle: TextStyle(
              color: palette.muted.withValues(alpha: 0.6),
              fontSize: 13.5,
            ),
            filled: true,
            fillColor: palette.soft,
            contentPadding: const EdgeInsets.symmetric(
              horizontal: 14,
              vertical: 12,
            ),
            border: OutlineInputBorder(
              borderRadius: BorderRadius.circular(8),
              borderSide: BorderSide(color: palette.border),
            ),
            enabledBorder: OutlineInputBorder(
              borderRadius: BorderRadius.circular(8),
              borderSide: BorderSide(color: palette.border),
            ),
            focusedBorder: OutlineInputBorder(
              borderRadius: BorderRadius.circular(8),
              borderSide: BorderSide(color: palette.accent),
            ),
          ),
        ),
      ],
    );
  }
}
