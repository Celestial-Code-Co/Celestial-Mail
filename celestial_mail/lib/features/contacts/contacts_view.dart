import 'dart:io';

import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../../core/contacts/contacts_sync_service.dart';
import '../../core/models/contact.dart';
import '../../core/models/email_account.dart';
import '../../core/rust/native_mail_service.dart';
import '../../core/theme/celestial_colors.dart';
import '../mail/mail_provider.dart';

class ContactsView extends ConsumerStatefulWidget {
  const ContactsView({super.key});

  @override
  ConsumerState<ContactsView> createState() => _ContactsViewState();
}

class _ContactsViewState extends ConsumerState<ContactsView> {
  final _searchController = TextEditingController();
  final _nameController = TextEditingController();
  final _emailController = TextEditingController();
  final _phoneController = TextEditingController();
  final _companyController = TextEditingController();
  final _notesController = TextEditingController();

  List<ContactRecord> _contacts = [];
  String? _selectedId;
  String? _selectedAccountId;
  String? _selectedRemoteId;
  String? _selectedEtag;
  String? _selectedPhotoPath;
  int? _createdAt;
  bool _isLoading = true;
  bool _isSaving = false;
  bool _isSyncing = false;
  String? _error;

  @override
  void initState() {
    super.initState();
    _searchController.addListener(_refreshSearch);
    _loadContacts();
  }

  @override
  void dispose() {
    _searchController
      ..removeListener(_refreshSearch)
      ..dispose();
    _nameController.dispose();
    _emailController.dispose();
    _phoneController.dispose();
    _companyController.dispose();
    _notesController.dispose();
    super.dispose();
  }

  void _refreshSearch() {
    if (mounted) setState(() {});
  }

  Future<void> _loadContacts({String? selectId}) async {
    setState(() {
      _isLoading = true;
      _error = null;
    });
    try {
      final contacts = await NativeMailService.instance.getContacts();
      if (!mounted) return;
      setState(() {
        _contacts = contacts;
        _isLoading = false;
      });
      final selected =
          contacts.where((contact) => contact.id == selectId).firstOrNull ??
          contacts.where((contact) => contact.id == _selectedId).firstOrNull ??
          (_selectedId == null ? contacts.firstOrNull : null);
      if (selected != null) {
        _selectContact(selected);
      } else if (_selectedId != null) {
        _clearEditor();
      }
    } catch (error) {
      if (!mounted) return;
      setState(() {
        _isLoading = false;
        _error = error.toString();
      });
    }
  }

  void _selectContact(ContactRecord contact) {
    setState(() {
      _selectedId = contact.id;
      _selectedAccountId = contact.accountId;
      _selectedRemoteId = contact.remoteId;
      _selectedEtag = contact.etag;
      _selectedPhotoPath = contact.photoPath;
      _createdAt = contact.createdAt;
      _nameController.text = contact.displayName;
      _emailController.text = contact.email;
      _phoneController.text = contact.phone ?? '';
      _companyController.text = contact.company ?? '';
      _notesController.text = contact.notes ?? '';
    });
  }

  void _newContact() {
    setState(_clearEditor);
  }

  void _clearEditor() {
    _selectedId = null;
    _selectedAccountId = null;
    _selectedRemoteId = null;
    _selectedEtag = null;
    _selectedPhotoPath = null;
    _createdAt = DateTime.now().millisecondsSinceEpoch;
    _nameController.clear();
    _emailController.clear();
    _phoneController.clear();
    _companyController.clear();
    _notesController.clear();
  }

  EmailAccount? _findAccount(String? accountId) {
    if (accountId == null || accountId.isEmpty) return null;
    final accounts = ref.read(mailProvider).accounts;
    return accounts.where((a) => a.id == accountId).firstOrNull;
  }

  Future<void> _syncContacts() async {
    if (_isSyncing) return;
    final accounts = ref
        .read(mailProvider)
        .accounts
        .where(ContactsSyncService.supportsAccount)
        .toList();
    if (accounts.isEmpty) {
      _showMessage('Connect a Microsoft or iCloud account to sync contacts.');
      return;
    }

    setState(() => _isSyncing = true);
    int totalPulled = 0;
    int totalDeleted = 0;
    int totalPhotos = 0;
    final errors = <String>[];

    for (final acc in accounts) {
      try {
        final report = await ContactsSyncService.instance.syncAccount(acc);
        totalPulled += report.pulled;
        totalDeleted += report.deleted;
        totalPhotos += report.photosSynced;
        errors.addAll(report.errors);
      } catch (e) {
        errors.add('${acc.displayName}: $e');
      }
    }

    if (!mounted) return;
    await _loadContacts();
    if (!mounted) return;
    setState(() => _isSyncing = false);

    if (errors.isEmpty) {
      _showMessage(
        'Contacts synced ($totalPulled updated, $totalDeleted removed, $totalPhotos photos).',
      );
    } else {
      _showMessage('Contacts sync finished with errors: ${errors.first}');
    }
  }

  Future<void> _saveContact() async {
    final name = _nameController.text.trim();
    if (name.isEmpty) {
      _showMessage('Enter a contact name to save.');
      return;
    }
    setState(() => _isSaving = true);
    try {
      final now = DateTime.now().millisecondsSinceEpoch;
      var record = ContactRecord(
        id: _selectedId ?? 'contact_${DateTime.now().microsecondsSinceEpoch}',
        accountId: _selectedAccountId,
        remoteId: _selectedRemoteId,
        etag: _selectedEtag,
        displayName: name,
        email: _emailController.text.trim(),
        phone: _optionalValue(_phoneController.text),
        company: _optionalValue(_companyController.text),
        notes: _optionalValue(_notesController.text),
        photoPath: _selectedPhotoPath,
        createdAt: _createdAt ?? now,
        updatedAt: now,
      );
      final contact = await NativeMailService.instance.saveContact(record);
      final acc = _findAccount(contact.accountId);
      String statusMsg = 'Contact saved locally.';
      if (acc != null && ContactsSyncService.supportsAccount(acc)) {
        try {
          await ContactsSyncService.instance.pushLocalUpsert(acc, contact);
          statusMsg = 'Contact saved and synced to ${acc.providerLabel}.';
        } catch (e) {
          statusMsg = 'Saved locally; remote sync failed: $e';
        }
      }
      if (!mounted) return;
      await _loadContacts(selectId: contact.id);
      if (mounted) _showMessage(statusMsg);
    } catch (error) {
      if (mounted) _showMessage('Could not save contact: $error');
    } finally {
      if (mounted) setState(() => _isSaving = false);
    }
  }

  Future<void> _deleteContact() async {
    final id = _selectedId;
    if (id == null) {
      _newContact();
      return;
    }
    final existing = _contacts.where((c) => c.id == id).firstOrNull;
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Delete contact?'),
        content: Text(
          '“${_nameController.text.trim()}” will be removed from this device.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context, false),
            child: const Text('Cancel'),
          ),
          FilledButton.tonal(
            onPressed: () => Navigator.pop(context, true),
            child: const Text('Delete'),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;
    try {
      if (existing != null) {
        final acc = _findAccount(existing.accountId);
        if (acc != null && ContactsSyncService.supportsAccount(acc)) {
          try {
            await ContactsSyncService.instance.pushLocalDelete(acc, existing);
          } catch (_) {}
        }
      }
      await NativeMailService.instance.deleteContact(id);
      if (!mounted) return;
      setState(_clearEditor);
      await _loadContacts();
      if (mounted) _showMessage('Contact deleted.');
    } catch (error) {
      if (mounted) _showMessage('Could not delete contact: $error');
    }
  }

  String? _optionalValue(String value) {
    final trimmed = value.trim();
    return trimmed.isEmpty ? null : trimmed;
  }

  void _showMessage(String message) {
    ScaffoldMessenger.of(context)
      ..hideCurrentSnackBar()
      ..showSnackBar(SnackBar(content: Text(message)));
  }

  List<ContactRecord> get _visibleContacts {
    final query = _searchController.text.trim().toLowerCase();
    if (query.isEmpty) return _contacts;
    return _contacts
        .where((contact) {
          return [
            contact.displayName,
            contact.email,
            contact.phone ?? '',
            contact.company ?? '',
          ].any((value) => value.toLowerCase().contains(query));
        })
        .toList(growable: false);
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final visibleContacts = _visibleContacts;

    return Padding(
      padding: const EdgeInsets.fromLTRB(28, 24, 28, 22),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Container(
                width: 42,
                height: 42,
                decoration: BoxDecoration(
                  color: palette.selectedNav,
                  borderRadius: BorderRadius.circular(12),
                ),
                child: Icon(Icons.contacts_outlined, color: palette.accent),
              ),
              const SizedBox(width: 14),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      'Contacts',
                      style: TextStyle(
                        color: palette.text,
                        fontSize: 22,
                        fontWeight: FontWeight.w700,
                      ),
                    ),
                    Text(
                      '${_contacts.length} contacts',
                      style: TextStyle(color: palette.muted, fontSize: 12.5),
                    ),
                  ],
                ),
              ),
              SizedBox(
                width: 250,
                height: 38,
                child: TextField(
                  controller: _searchController,
                  decoration: InputDecoration(
                    hintText: 'Search contacts',
                    prefixIcon: const Icon(Icons.search, size: 18),
                    isDense: true,
                    filled: true,
                    fillColor: palette.search,
                    border: OutlineInputBorder(
                      borderRadius: BorderRadius.circular(9),
                      borderSide: BorderSide(color: palette.searchBorder),
                    ),
                    enabledBorder: OutlineInputBorder(
                      borderRadius: BorderRadius.circular(9),
                      borderSide: BorderSide(color: palette.searchBorder),
                    ),
                    contentPadding: const EdgeInsets.symmetric(vertical: 8),
                  ),
                ),
              ),
              const SizedBox(width: 10),
              OutlinedButton.icon(
                onPressed: () async {
                  final added = await ref
                      .read(mailRepositoryProvider)
                      .extractContactsFromMail();
                  await _loadContacts();
                  if (mounted) {
                    _showMessage('Extracted $added new contact(s) from mail.');
                  }
                },
                icon: const Icon(Icons.auto_fix_high_outlined, size: 16),
                label: const Text('Extract from Mail'),
              ),
              const SizedBox(width: 8),
              OutlinedButton.icon(
                onPressed: () async {
                  final seen = <String, List<ContactRecord>>{};
                  for (final c in _contacts) {
                    final k = c.email.trim().toLowerCase();
                    seen.putIfAbsent(k, () => []).add(c);
                  }
                  final dups = seen.values.where((g) => g.length > 1).toList();
                  if (dups.isEmpty) {
                    _showMessage('No duplicate contacts found.');
                    return;
                  }
                  int removed = 0;
                  for (final group in dups) {
                    for (final extra in group.skip(1)) {
                      await NativeMailService.instance.deleteContact(extra.id);
                      removed++;
                    }
                  }
                  await _loadContacts();
                  if (mounted) {
                    _showMessage('Merged/removed $removed duplicate contact(s).');
                  }
                },
                icon: const Icon(Icons.merge_type_rounded, size: 16),
                label: const Text('Deduplicate'),
              ),
              const SizedBox(width: 8),
              OutlinedButton.icon(
                onPressed: () async {
                  final lines = [
                    'Name,Email,Phone,Company,Notes',
                    ..._contacts.map(
                      (c) =>
                          '"${c.displayName.replaceAll('"', '""')}","${c.email}","${c.phone ?? ''}","${c.company ?? ''}","${(c.notes ?? '').replaceAll('"', '""')}"',
                    ),
                  ];
                  await Clipboard.setData(
                    ClipboardData(text: lines.join('\n')),
                  );
                  if (mounted) {
                    _showMessage('Copied ${_contacts.length} contacts as CSV.');
                  }
                },
                icon: const Icon(Icons.download_outlined, size: 16),
                label: const Text('Export CSV'),
              ),
              const SizedBox(width: 8),
              OutlinedButton.icon(
                onPressed: _isSyncing ? null : _syncContacts,
                icon: _isSyncing
                    ? const SizedBox.square(
                        dimension: 15,
                        child: CircularProgressIndicator(strokeWidth: 2),
                      )
                    : const Icon(Icons.sync, size: 17),
                label: Text(_isSyncing ? 'Syncing' : 'Sync'),
              ),
              const SizedBox(width: 10),
              FilledButton.icon(
                onPressed: _newContact,
                icon: const Icon(Icons.person_add_alt_1, size: 17),
                label: const Text('New contact'),
              ),
            ],
          ),
          const SizedBox(height: 16),
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 13, vertical: 9),
            decoration: BoxDecoration(
              color: palette.banner,
              borderRadius: BorderRadius.circular(9),
              border: Border.all(color: palette.bannerBorder),
            ),
            child: Row(
              children: [
                Icon(Icons.info_outline, size: 17, color: palette.accent),
                const SizedBox(width: 9),
                Expanded(
                  child: Text(
                    'Contacts are stored locally and can sync with connected Microsoft and iCloud accounts (including profile photos).',
                    style: TextStyle(
                      color: palette.textSecondary,
                      fontSize: 12,
                    ),
                  ),
                ),
              ],
            ),
          ),
          const SizedBox(height: 18),
          Expanded(
            child: _isLoading
                ? const Center(child: CircularProgressIndicator())
                : _error != null
                ? _buildError(palette)
                : Row(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      SizedBox(
                        width: 290,
                        child: _buildContactList(palette, visibleContacts),
                      ),
                      const SizedBox(width: 16),
                      Expanded(child: _buildEditor(palette)),
                    ],
                  ),
          ),
        ],
      ),
    );
  }

  Widget _buildError(CelestialThemePalette palette) => Center(
    child: Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        Icon(Icons.error_outline, size: 32, color: palette.danger),
        const SizedBox(height: 10),
        Text('Could not load contacts', style: TextStyle(color: palette.text)),
        const SizedBox(height: 6),
        Text(
          _error!,
          style: TextStyle(color: palette.muted),
          textAlign: TextAlign.center,
        ),
        const SizedBox(height: 14),
        OutlinedButton.icon(
          onPressed: _loadContacts,
          icon: const Icon(Icons.refresh),
          label: const Text('Retry'),
        ),
      ],
    ),
  );

  Widget _buildContactList(
    CelestialThemePalette palette,
    List<ContactRecord> contacts,
  ) {
    return Container(
      decoration: BoxDecoration(
        color: palette.content,
        borderRadius: BorderRadius.circular(13),
        border: Border.all(color: palette.border),
      ),
      child: contacts.isEmpty
          ? Center(
              child: Padding(
                padding: const EdgeInsets.all(22),
                child: Text(
                  _contacts.isEmpty
                      ? 'No contacts yet.\nCreate one or import contacts from a supported mail client.'
                      : 'No contacts match this search.',
                  textAlign: TextAlign.center,
                  style: TextStyle(color: palette.muted, height: 1.5),
                ),
              ),
            )
          : ListView.separated(
              padding: const EdgeInsets.all(8),
              itemCount: contacts.length,
              separatorBuilder: (_, _) => const SizedBox(height: 3),
              itemBuilder: (context, index) {
                final contact = contacts[index];
                final selected = contact.id == _selectedId;
                return Material(
                  color: selected ? palette.selectedNav : Colors.transparent,
                  borderRadius: BorderRadius.circular(9),
                  child: InkWell(
                    borderRadius: BorderRadius.circular(9),
                    onTap: () => _selectContact(contact),
                    child: Padding(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 9,
                        vertical: 10,
                      ),
                      child: Row(
                        children: [
                          _ContactAvatar(
                            name: contact.displayName,
                            photoPath: contact.photoPath,
                            palette: palette,
                          ),
                          const SizedBox(width: 10),
                          Expanded(
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Text(
                                  contact.displayName,
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                  style: TextStyle(
                                    color: palette.text,
                                    fontWeight: FontWeight.w600,
                                    fontSize: 12.5,
                                  ),
                                ),
                                const SizedBox(height: 3),
                                Text(
                                  contact.email.isEmpty
                                      ? 'No email address'
                                      : contact.email,
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                  style: TextStyle(
                                    color: palette.muted,
                                    fontSize: 11,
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
              },
            ),
    );
  }

  Widget _buildEditor(CelestialThemePalette palette) {
    final isNew = _selectedId == null;
    return Container(
      padding: const EdgeInsets.all(22),
      decoration: BoxDecoration(
        color: palette.content,
        borderRadius: BorderRadius.circular(13),
        border: Border.all(color: palette.border),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              _ContactAvatar(
                name: _nameController.text,
                photoPath: _selectedPhotoPath,
                palette: palette,
                size: 46,
              ),
              const SizedBox(width: 12),
              Expanded(
                child: Text(
                  isNew ? 'New contact' : 'Contact details',
                  style: TextStyle(
                    color: palette.text,
                    fontSize: 16,
                    fontWeight: FontWeight.w700,
                  ),
                ),
              ),
              if (!isNew)
                IconButton(
                  tooltip: 'Delete contact',
                  onPressed: _isSaving ? null : _deleteContact,
                  icon: Icon(Icons.delete_outline, color: palette.danger),
                ),
              FilledButton.icon(
                onPressed: _isSaving ? null : _saveContact,
                icon: _isSaving
                    ? const SizedBox.square(
                        dimension: 15,
                        child: CircularProgressIndicator(strokeWidth: 2),
                      )
                    : const Icon(Icons.save_outlined, size: 17),
                label: Text(_isSaving ? 'Saving' : 'Save'),
              ),
            ],
          ),
          const SizedBox(height: 22),
          Expanded(
            child: SingleChildScrollView(
              child: Column(
                children: [
                  _ContactField(
                    controller: _nameController,
                    label: 'Name',
                    icon: Icons.person_outline,
                    palette: palette,
                    requiredField: true,
                  ),
                  const SizedBox(height: 14),
                  _ContactField(
                    controller: _emailController,
                    label: 'Email address',
                    icon: Icons.mail_outline,
                    palette: palette,
                    keyboardType: TextInputType.emailAddress,
                  ),
                  const SizedBox(height: 14),
                  Row(
                    children: [
                      Expanded(
                        child: _ContactField(
                          controller: _phoneController,
                          label: 'Phone',
                          icon: Icons.phone_outlined,
                          palette: palette,
                          keyboardType: TextInputType.phone,
                        ),
                      ),
                      const SizedBox(width: 14),
                      Expanded(
                        child: _ContactField(
                          controller: _companyController,
                          label: 'Company',
                          icon: Icons.business_outlined,
                          palette: palette,
                        ),
                      ),
                    ],
                  ),
                  const SizedBox(height: 14),
                  _ContactField(
                    controller: _notesController,
                    label: 'Notes',
                    icon: Icons.notes_outlined,
                    palette: palette,
                    maxLines: 5,
                  ),
                ],
              ),
            ),
          ),
        ],
      ),
    );
  }
}

class _ContactField extends StatelessWidget {
  final TextEditingController controller;
  final String label;
  final IconData icon;
  final CelestialThemePalette palette;
  final bool requiredField;
  final TextInputType? keyboardType;
  final int maxLines;

  const _ContactField({
    required this.controller,
    required this.label,
    required this.icon,
    required this.palette,
    this.requiredField = false,
    this.keyboardType,
    this.maxLines = 1,
  });

  @override
  Widget build(BuildContext context) {
    return TextField(
      controller: controller,
      keyboardType: keyboardType,
      maxLines: maxLines,
      style: TextStyle(color: palette.text, fontSize: 13),
      decoration: InputDecoration(
        labelText: requiredField ? '$label *' : label,
        prefixIcon: Icon(icon, size: 18),
        filled: true,
        fillColor: palette.surface,
        border: OutlineInputBorder(
          borderRadius: BorderRadius.circular(9),
          borderSide: BorderSide(color: palette.border),
        ),
        enabledBorder: OutlineInputBorder(
          borderRadius: BorderRadius.circular(9),
          borderSide: BorderSide(color: palette.border),
        ),
        alignLabelWithHint: maxLines > 1,
      ),
    );
  }
}

class _ContactAvatar extends StatelessWidget {
  final String name;
  final String? photoPath;
  final CelestialThemePalette palette;
  final double size;

  const _ContactAvatar({
    required this.name,
    this.photoPath,
    required this.palette,
    this.size = 38,
  });

  @override
  Widget build(BuildContext context) {
    final initials = name
        .trim()
        .split(RegExp(r'\s+'))
        .where((part) => part.isNotEmpty)
        .take(2)
        .map((part) => part.characters.first.toUpperCase())
        .join();
    final fallback = Container(
      width: size,
      height: size,
      alignment: Alignment.center,
      decoration: BoxDecoration(
        color: palette.selectedNav,
        shape: BoxShape.circle,
      ),
      child: Text(
        initials.isEmpty ? '?' : initials,
        style: TextStyle(
          color: palette.accent,
          fontSize: size * 0.34,
          fontWeight: FontWeight.w700,
        ),
      ),
    );

    final path = photoPath;
    if (path == null || path.isEmpty) return fallback;
    final file = File(path);
    if (!file.existsSync()) return fallback;

    return ClipOval(
      child: Image.file(
        file,
        width: size,
        height: size,
        fit: BoxFit.cover,
        errorBuilder: (_, _, _) => fallback,
      ),
    );
  }
}
