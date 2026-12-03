import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../../core/theme/celestial_colors.dart';
import 'mail_provider.dart';

/// Advanced Search View preserving the approved layout, wired to real SQLite search queries.
class AdvancedSearchView extends ConsumerStatefulWidget {
  const AdvancedSearchView({super.key});

  @override
  ConsumerState<AdvancedSearchView> createState() => _AdvancedSearchViewState();
}

class _AdvancedSearchViewState extends ConsumerState<AdvancedSearchView> {
  final TextEditingController _senderCtrl = TextEditingController();
  final TextEditingController _recipientCtrl = TextEditingController();
  final TextEditingController _subjectCtrl = TextEditingController();
  final TextEditingController _bodyCtrl = TextEditingController();
  final TextEditingController _dateFromCtrl = TextEditingController();
  final TextEditingController _dateToCtrl = TextEditingController();

  String _selectedAccountId = 'ALL';
  String _selectedTagId = 'ALL';
  String _selectedAttachment = 'Any attachments';
  String _selectedReadStatus = 'Any status';
  bool _isSearching = false;

  @override
  void dispose() {
    _senderCtrl.dispose();
    _recipientCtrl.dispose();
    _subjectCtrl.dispose();
    _bodyCtrl.dispose();
    _dateFromCtrl.dispose();
    _dateToCtrl.dispose();
    super.dispose();
  }

  DateTime? _tryParseDate(String input, {bool endOfDay = false}) {
    final trimmed = input.trim();
    if (trimmed.isEmpty) return null;
    final parsed = DateTime.tryParse(trimmed);
    if (parsed == null) return null;
    if (endOfDay && trimmed.length <= 10) {
      return DateTime(parsed.year, parsed.month, parsed.day, 23, 59, 59, 999);
    }
    return parsed;
  }

  Future<void> _handleSearch() async {
    if (_isSearching) return;
    setState(() => _isSearching = true);

    try {
      bool? hasAtt;
      if (_selectedAttachment == 'Has attachments') hasAtt = true;
      if (_selectedAttachment == 'No attachments') hasAtt = false;

      bool? isRead;
      if (_selectedReadStatus == 'Unread only') isRead = false;
      if (_selectedReadStatus == 'Read only') isRead = true;

      final count = await ref
          .read(mailProvider.notifier)
          .performAdvancedSearch(
            sender: _senderCtrl.text.trim(),
            recipient: _recipientCtrl.text.trim(),
            subject: _subjectCtrl.text.trim(),
            body: _bodyCtrl.text.trim(),
            accountId: _selectedAccountId == 'ALL' ? null : _selectedAccountId,
            tagId: _selectedTagId == 'ALL' ? null : _selectedTagId,
            hasAttachments: hasAtt,
            isRead: isRead,
            dateFrom: _tryParseDate(_dateFromCtrl.text),
            dateTo: _tryParseDate(_dateToCtrl.text, endOfDay: true),
          );

      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text(
              'Found $count matching message(s) in local database.',
            ),
            duration: const Duration(seconds: 2),
          ),
        );
      }
    } catch (e) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text('Search failed: $e'),
            backgroundColor: Colors.redAccent,
            duration: const Duration(seconds: 3),
          ),
        );
      }
    } finally {
      if (mounted) setState(() => _isSearching = false);
    }
  }

  void _handleReset() {
    setState(() {
      _senderCtrl.clear();
      _recipientCtrl.clear();
      _subjectCtrl.clear();
      _bodyCtrl.clear();
      _dateFromCtrl.clear();
      _dateToCtrl.clear();
      _selectedAccountId = 'ALL';
      _selectedTagId = 'ALL';
      _selectedAttachment = 'Any attachments';
      _selectedReadStatus = 'Any status';
    });
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final mailState = ref.watch(mailProvider);

    final accountItems = <DropdownMenuItem<String>>[
      const DropdownMenuItem(value: 'ALL', child: Text('All accounts')),
      ...mailState.accounts.map(
        (a) => DropdownMenuItem(
          value: a.id,
          child: Text('${a.displayName} (${a.emailAddress})'),
        ),
      ),
    ];
    final validAccountValue =
        accountItems.any((i) => i.value == _selectedAccountId)
        ? _selectedAccountId
        : 'ALL';

    final tagItems = <DropdownMenuItem<String>>[
      const DropdownMenuItem(value: 'ALL', child: Text('All tags')),
      ...mailState.tags.map(
        (t) => DropdownMenuItem(value: t.id, child: Text(t.name)),
      ),
    ];
    final validTagValue = tagItems.any((i) => i.value == _selectedTagId)
        ? _selectedTagId
        : 'ALL';

    return Container(
      color: palette.content,
      padding: const EdgeInsets.fromLTRB(36, 28, 36, 28),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    'Find exactly what matters.',
                    style: TextStyle(
                      color: palette.text,
                      fontSize: 24,
                      fontWeight: FontWeight.w700,
                      letterSpacing: -0.4,
                    ),
                  ),
                  const SizedBox(height: 6),
                  Text(
                    'Search your local mail across every connected account.',
                    style: TextStyle(color: palette.muted, fontSize: 13),
                  ),
                ],
              ),
              const Spacer(),
              TextButton(
                onPressed: () =>
                    ref.read(mailProvider.notifier).closeAdvancedSearch(),
                child: Text('Close', style: TextStyle(color: palette.muted)),
              ),
            ],
          ),

          const SizedBox(height: 24),

          Expanded(
            child: Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                // Form Fields Container (Left 70%)
                Expanded(
                  flex: 7,
                  child: Container(
                    padding: const EdgeInsets.all(24),
                    decoration: BoxDecoration(
                      color: palette.content,
                      borderRadius: BorderRadius.circular(14),
                      border: Border.all(color: palette.border, width: 1.0),
                    ),
                    child: SingleChildScrollView(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Row(
                            children: [
                              Expanded(
                                child: _SearchField(
                                  label: 'Sender',
                                  hint: 'sender@example.com or name',
                                  controller: _senderCtrl,
                                  palette: palette,
                                ),
                              ),
                              const SizedBox(width: 20),
                              Expanded(
                                child: _SearchField(
                                  label: 'Recipient',
                                  hint: 'recipient@example.com',
                                  controller: _recipientCtrl,
                                  palette: palette,
                                ),
                              ),
                            ],
                          ),
                          const SizedBox(height: 18),

                          Row(
                            children: [
                              Expanded(
                                child: _SearchField(
                                  label: 'Subject contains',
                                  hint: 'Keywords in subject',
                                  controller: _subjectCtrl,
                                  palette: palette,
                                ),
                              ),
                              const SizedBox(width: 20),
                              Expanded(
                                child: _SearchField(
                                  label: 'Message contains',
                                  hint: 'Keywords in message body',
                                  controller: _bodyCtrl,
                                  palette: palette,
                                ),
                              ),
                            ],
                          ),
                          const SizedBox(height: 18),

                          Row(
                            children: [
                              Expanded(
                                child: _SearchField(
                                  label: 'Date from',
                                  hint: 'YYYY-MM-DD',
                                  controller: _dateFromCtrl,
                                  icon: Icons.calendar_today_outlined,
                                  palette: palette,
                                ),
                              ),
                              const SizedBox(width: 20),
                              Expanded(
                                child: _SearchField(
                                  label: 'Date to',
                                  hint: 'YYYY-MM-DD',
                                  controller: _dateToCtrl,
                                  icon: Icons.calendar_today_outlined,
                                  palette: palette,
                                ),
                              ),
                            ],
                          ),
                          const SizedBox(height: 18),

                          Row(
                            children: [
                              Expanded(
                                child: _SearchDropdownItems(
                                  label: 'Account',
                                  value: validAccountValue,
                                  items: accountItems,
                                  onChanged: (val) => setState(
                                    () => _selectedAccountId = val ?? 'ALL',
                                  ),
                                  palette: palette,
                                ),
                              ),
                              const SizedBox(width: 20),
                              Expanded(
                                child: _SearchDropdownItems(
                                  label: 'Tags',
                                  value: validTagValue,
                                  items: tagItems,
                                  onChanged: (val) => setState(
                                    () => _selectedTagId = val ?? 'ALL',
                                  ),
                                  palette: palette,
                                ),
                              ),
                            ],
                          ),
                          const SizedBox(height: 18),

                          Row(
                            children: [
                              Expanded(
                                child: _SearchDropdown(
                                  label: 'Attachments',
                                  value: _selectedAttachment,
                                  items: const [
                                    'Any attachments',
                                    'Has attachments',
                                    'No attachments',
                                  ],
                                  onChanged: (val) => setState(
                                    () => _selectedAttachment = val!,
                                  ),
                                  palette: palette,
                                ),
                              ),
                              const SizedBox(width: 20),
                              Expanded(
                                child: _SearchDropdown(
                                  label: 'Read status',
                                  value: _selectedReadStatus,
                                  items: const [
                                    'Any status',
                                    'Unread only',
                                    'Read only',
                                  ],
                                  onChanged: (val) => setState(
                                    () => _selectedReadStatus = val!,
                                  ),
                                  palette: palette,
                                ),
                              ),
                            ],
                          ),

                          const SizedBox(height: 28),

                          Row(
                            children: [
                              MouseRegion(
                                cursor: SystemMouseCursors.click,
                                child: GestureDetector(
                                  onTap: _handleSearch,
                                  child: Container(
                                    padding: const EdgeInsets.symmetric(
                                      horizontal: 22,
                                      vertical: 10,
                                    ),
                                    decoration: BoxDecoration(
                                      color: palette.accent,
                                      borderRadius: BorderRadius.circular(16),
                                    ),
                                    child: Text(
                                      _isSearching
                                          ? 'Searching…'
                                          : 'Search mail',
                                      style: TextStyle(
                                        color: palette.actionText,
                                        fontSize: 13,
                                        fontWeight: FontWeight.w600,
                                      ),
                                    ),
                                  ),
                                ),
                              ),
                              const SizedBox(width: 12),
                              MouseRegion(
                                cursor: SystemMouseCursors.click,
                                child: GestureDetector(
                                  onTap: _handleReset,
                                  child: Container(
                                    padding: const EdgeInsets.symmetric(
                                      horizontal: 16,
                                      vertical: 10,
                                    ),
                                    decoration: BoxDecoration(
                                      color: palette.soft,
                                      borderRadius: BorderRadius.circular(16),
                                    ),
                                    child: Text(
                                      'Reset',
                                      style: TextStyle(
                                        color: palette.text,
                                        fontSize: 12.5,
                                        fontWeight: FontWeight.w500,
                                      ),
                                    ),
                                  ),
                                ),
                              ),
                            ],
                          ),
                        ],
                      ),
                    ),
                  ),
                ),

                const SizedBox(width: 20),

                Expanded(
                  flex: 3,
                  child: Column(
                    children: [
                      _SidePanelCard(
                        title: 'Quick filters',
                        items: const [
                          'Unread messages',
                          'Messages with attachments',
                        ],
                        onSelect: (item) {
                          if (item == 'Unread messages') {
                            setState(() => _selectedReadStatus = 'Unread only');
                          } else {
                            setState(
                              () => _selectedAttachment = 'Has attachments',
                            );
                          }
                          _handleSearch();
                        },
                        palette: palette,
                      ),

                      const Spacer(),

                      Text(
                        'Your searches stay on this device.',
                        style: TextStyle(color: palette.muted, fontSize: 11),
                      ),
                      const SizedBox(height: 8),
                    ],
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

class _SearchField extends StatelessWidget {
  final String label;
  final String hint;
  final TextEditingController controller;
  final IconData? icon;
  final CelestialThemePalette palette;

  const _SearchField({
    required this.label,
    required this.hint,
    required this.controller,
    this.icon,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(label, style: TextStyle(color: palette.muted, fontSize: 12)),
        const SizedBox(height: 6),
        Container(
          height: 38,
          padding: const EdgeInsets.symmetric(horizontal: 12),
          decoration: BoxDecoration(
            color: palette.soft,
            borderRadius: BorderRadius.circular(8),
            border: Border.all(color: palette.border, width: 0.8),
          ),
          child: Row(
            children: [
              Expanded(
                child: TextField(
                  controller: controller,
                  style: TextStyle(color: palette.text, fontSize: 13),
                  decoration: InputDecoration(
                    hintText: hint,
                    hintStyle: TextStyle(
                      color: palette.muted.withValues(alpha: 0.55),
                      fontSize: 12.5,
                    ),
                    border: InputBorder.none,
                    isDense: true,
                    contentPadding: const EdgeInsets.symmetric(vertical: 10),
                  ),
                ),
              ),
              if (icon != null) Icon(icon, size: 15, color: palette.muted),
            ],
          ),
        ),
      ],
    );
  }
}

class _SearchDropdown extends StatelessWidget {
  final String label;
  final String value;
  final List<String> items;
  final ValueChanged<String?> onChanged;
  final CelestialThemePalette palette;

  const _SearchDropdown({
    required this.label,
    required this.value,
    required this.items,
    required this.onChanged,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return _SearchDropdownItems(
      label: label,
      value: value,
      items: items
          .map((i) => DropdownMenuItem(value: i, child: Text(i)))
          .toList(),
      onChanged: onChanged,
      palette: palette,
    );
  }
}

class _SearchDropdownItems extends StatelessWidget {
  final String label;
  final String value;
  final List<DropdownMenuItem<String>> items;
  final ValueChanged<String?> onChanged;
  final CelestialThemePalette palette;

  const _SearchDropdownItems({
    required this.label,
    required this.value,
    required this.items,
    required this.onChanged,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(label, style: TextStyle(color: palette.muted, fontSize: 12)),
        const SizedBox(height: 6),
        Container(
          height: 38,
          padding: const EdgeInsets.symmetric(horizontal: 12),
          decoration: BoxDecoration(
            color: palette.soft,
            borderRadius: BorderRadius.circular(8),
            border: Border.all(color: palette.border, width: 0.8),
          ),
          child: DropdownButtonHideUnderline(
            child: DropdownButton<String>(
              value: value,
              isExpanded: true,
              dropdownColor: palette.surface,
              icon: Icon(
                Icons.keyboard_arrow_down_rounded,
                size: 16,
                color: palette.muted,
              ),
              style: TextStyle(color: palette.text, fontSize: 13),
              onChanged: onChanged,
              items: items,
            ),
          ),
        ),
      ],
    );
  }
}

class _SidePanelCard extends StatelessWidget {
  final String title;
  final List<String> items;
  final ValueChanged<String> onSelect;
  final CelestialThemePalette palette;

  const _SidePanelCard({
    required this.title,
    required this.items,
    required this.onSelect,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return Container(
      width: double.infinity,
      padding: const EdgeInsets.all(16),
      decoration: BoxDecoration(
        color: palette.content,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: palette.border, width: 1.0),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            title,
            style: TextStyle(
              color: palette.text,
              fontSize: 14,
              fontWeight: FontWeight.w600,
            ),
          ),
          const SizedBox(height: 12),
          ...items.map((item) {
            return MouseRegion(
              cursor: SystemMouseCursors.click,
              child: GestureDetector(
                onTap: () => onSelect(item),
                child: Container(
                  width: double.infinity,
                  margin: const EdgeInsets.only(bottom: 8),
                  padding: const EdgeInsets.symmetric(
                    horizontal: 12,
                    vertical: 8,
                  ),
                  decoration: BoxDecoration(
                    color: palette.hover,
                    borderRadius: BorderRadius.circular(8),
                  ),
                  child: Text(
                    item,
                    style: TextStyle(
                      color: palette.isDark
                          ? const Color(0xFFBAC7FF)
                          : palette.accent,
                      fontSize: 12,
                      fontWeight: FontWeight.w500,
                    ),
                  ),
                ),
              ),
            );
          }),
        ],
      ),
    );
  }
}
