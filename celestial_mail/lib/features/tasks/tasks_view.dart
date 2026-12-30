import 'dart:convert';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:intl/intl.dart';

import '../../core/rust/native_mail_service.dart';
import '../../core/theme/celestial_colors.dart';

/// Tasks View backed by local SQLite storage with zero hardcoded demo data.
class TasksView extends ConsumerStatefulWidget {
  const TasksView({super.key});

  @override
  ConsumerState<TasksView> createState() => _TasksViewState();
}

class _TasksViewState extends ConsumerState<TasksView> {
  final TextEditingController _taskNameCtrl = TextEditingController();
  final TextEditingController _notesCtrl = TextEditingController();

  List<Map<String, dynamic>> _tasks = [];
  String? _selectedTaskId;
  bool _isLoading = true;
  bool _isCompleted = false;
  String _priority = 'Medium';
  String _list = 'General tasks';
  String _reminder = 'None';
  DateTime? _dueDate;
  DateTime? _createdAt;
  DateTime? _updatedAt;
  List<Map<String, dynamic>> _subtasks = [];

  @override
  void initState() {
    super.initState();
    _loadTasks();
  }

  @override
  void dispose() {
    _taskNameCtrl.dispose();
    _notesCtrl.dispose();
    super.dispose();
  }

  Future<void> _loadTasks() async {
    try {
      final rows = await NativeMailService.instance.getTasks();
      if (!mounted) return;
      setState(() {
        _tasks = rows;
        _isLoading = false;
        if (rows.isNotEmpty) {
          _selectTask(rows.first);
        } else {
          _clearEditor();
        }
      });
    } catch (_) {
      if (mounted) setState(() => _isLoading = false);
    }
  }

  void _selectTask(Map<String, dynamic> t) {
    _selectedTaskId = t['id'] as String?;
    _taskNameCtrl.text = t['title'] as String? ?? '';
    _notesCtrl.text = t['notes'] as String? ?? '';
    _isCompleted = t['is_completed'] as bool? ?? false;
    _priority = t['priority'] as String? ?? 'Medium';
    _list = t['list_name'] as String? ?? 'General tasks';
    _reminder = t['reminder'] as String? ?? 'None';
    final dueMs = t['due_date'] as int?;
    _dueDate = dueMs != null
        ? DateTime.fromMillisecondsSinceEpoch(dueMs)
        : null;
    final createdMs = t['created_at'] as int?;
    _createdAt = createdMs != null
        ? DateTime.fromMillisecondsSinceEpoch(createdMs)
        : null;
    final updatedMs = t['updated_at'] as int?;
    _updatedAt = updatedMs != null
        ? DateTime.fromMillisecondsSinceEpoch(updatedMs)
        : null;
    try {
      final rawSub =
          jsonDecode(t['subtasks_json'] as String? ?? '[]') as List<dynamic>;
      _subtasks = rawSub
          .map((e) => Map<String, dynamic>.from(e as Map))
          .toList();
    } catch (_) {
      _subtasks = [];
    }
  }

  void _clearEditor() {
    _selectedTaskId = null;
    _taskNameCtrl.clear();
    _notesCtrl.clear();
    _isCompleted = false;
    _priority = 'Medium';
    _list = 'General tasks';
    _reminder = 'None';
    _dueDate = null;
    _createdAt = null;
    _updatedAt = null;
    _subtasks = [];
  }

  Future<void> _saveCurrentTask() async {
    final title = _taskNameCtrl.text.trim();
    if (title.isEmpty) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(content: Text('Please enter a task name.')),
      );
      return;
    }

    try {
      final saved = await NativeMailService.instance.saveTask({
        'id': _selectedTaskId,
        'list_name': _list,
        'title': title,
        'notes': _notesCtrl.text,
        'due_date': _dueDate?.millisecondsSinceEpoch,
        'priority': _priority,
        'reminder': _reminder,
        'is_completed': _isCompleted,
        'subtasks_json': jsonEncode(_subtasks),
        'created_at': _createdAt?.millisecondsSinceEpoch,
      });

      await _loadTasks();
      if (mounted) {
        setState(() {
          final match = _tasks.where((t) => t['id'] == saved['id']).firstOrNull;
          if (match != null) _selectTask(match);
        });
        ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(
            content: Text('Task saved to local database.'),
            duration: Duration(seconds: 2),
          ),
        );
      }
    } catch (e) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text('Failed to save task: $e'),
            backgroundColor: Colors.redAccent,
          ),
        );
      }
    }
  }

  Future<void> _deleteCurrentTask() async {
    final id = _selectedTaskId;
    if (id == null) {
      setState(_clearEditor);
      return;
    }
    try {
      await NativeMailService.instance.deleteTask(id);
      await _loadTasks();
    } catch (e) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text('Failed to delete task: $e'),
            backgroundColor: Colors.redAccent,
          ),
        );
      }
    }
  }

  void _showAddSubtaskDialog() {
    final ctrl = TextEditingController();
    showDialog(
      context: context,
      builder: (ctx) {
        final palette = CelestialThemePalette.of(ctx);
        return AlertDialog(
          backgroundColor: palette.content,
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(12),
            side: BorderSide(color: palette.border),
          ),
          title: Text(
            'New Subtask',
            style: TextStyle(
              color: palette.text,
              fontSize: 16,
              fontWeight: FontWeight.bold,
            ),
          ),
          content: TextField(
            controller: ctrl,
            autofocus: true,
            style: TextStyle(color: palette.text, fontSize: 13),
            decoration: InputDecoration(
              hintText: 'Subtask description',
              hintStyle: TextStyle(color: palette.muted),
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(ctx),
              child: Text('Cancel', style: TextStyle(color: palette.muted)),
            ),
            ElevatedButton(
              style: ElevatedButton.styleFrom(
                backgroundColor: palette.accent,
                foregroundColor: palette.actionText,
              ),
              onPressed: () {
                if (ctrl.text.trim().isNotEmpty) {
                  setState(
                    () => _subtasks.add({
                      'title': ctrl.text.trim(),
                      'done': false,
                    }),
                  );
                  Navigator.pop(ctx);
                }
              },
              child: const Text('Add'),
            ),
          ],
        );
      },
    );
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final completedCount = _subtasks.where((s) => s['done'] == true).length;

    return Container(
      color: palette.content,
      padding: const EdgeInsets.fromLTRB(36, 28, 36, 28),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Text(
                'Tasks',
                style: TextStyle(
                  color: palette.text,
                  fontSize: 24,
                  fontWeight: FontWeight.w700,
                  letterSpacing: -0.3,
                ),
              ),
              const SizedBox(width: 16),
              OutlinedButton.icon(
                onPressed: () => setState(_clearEditor),
                icon: const Icon(Icons.add_rounded, size: 16),
                label: const Text('New task'),
                style: OutlinedButton.styleFrom(
                  foregroundColor: palette.text,
                  side: BorderSide(color: palette.border),
                ),
              ),
              const Spacer(),
              MouseRegion(
                cursor: SystemMouseCursors.click,
                child: GestureDetector(
                  onTap: _deleteCurrentTask,
                  child: Container(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 16,
                      vertical: 8,
                    ),
                    decoration: BoxDecoration(
                      color: palette.soft,
                      borderRadius: BorderRadius.circular(8),
                    ),
                    child: Text(
                      'Delete task',
                      style: TextStyle(
                        color: palette.text,
                        fontSize: 12.5,
                        fontWeight: FontWeight.w500,
                      ),
                    ),
                  ),
                ),
              ),
              const SizedBox(width: 12),
              MouseRegion(
                cursor: SystemMouseCursors.click,
                child: GestureDetector(
                  onTap: _saveCurrentTask,
                  child: Container(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 20,
                      vertical: 8,
                    ),
                    decoration: BoxDecoration(
                      color: palette.accent,
                      borderRadius: BorderRadius.circular(8),
                    ),
                    child: Text(
                      'Save task',
                      style: TextStyle(
                        color: palette.actionText,
                        fontSize: 12.5,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                  ),
                ),
              ),
            ],
          ),

          const SizedBox(height: 20),

          if (_isLoading)
            const Expanded(child: Center(child: CircularProgressIndicator()))
          else
            Expanded(
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  // Saved tasks list (220px)
                  Container(
                    width: 220,
                    margin: const EdgeInsets.only(right: 20),
                    padding: const EdgeInsets.all(12),
                    decoration: BoxDecoration(
                      color: palette.content,
                      borderRadius: BorderRadius.circular(14),
                      border: Border.all(color: palette.border, width: 1.0),
                    ),
                    child: _tasks.isEmpty
                        ? Center(
                            child: Text(
                              'No saved tasks yet.\nCreate one on the right.',
                              textAlign: TextAlign.center,
                              style: TextStyle(
                                color: palette.muted,
                                fontSize: 12,
                              ),
                            ),
                          )
                        : ListView.builder(
                            itemCount: _tasks.length,
                            itemBuilder: (ctx, idx) {
                              final t = _tasks[idx];
                              final isSel = t['id'] == _selectedTaskId;
                              final done = t['is_completed'] as bool? ?? false;
                              return InkWell(
                                borderRadius: BorderRadius.circular(8),
                                onTap: () => setState(() => _selectTask(t)),
                                child: Container(
                                  padding: const EdgeInsets.symmetric(
                                    horizontal: 10,
                                    vertical: 8,
                                  ),
                                  margin: const EdgeInsets.only(bottom: 4),
                                  decoration: BoxDecoration(
                                    color: isSel
                                        ? palette.selectedNav
                                        : Colors.transparent,
                                    borderRadius: BorderRadius.circular(8),
                                  ),
                                  child: Row(
                                    children: [
                                      Icon(
                                        done
                                            ? Icons.check_circle_rounded
                                            : Icons
                                                  .radio_button_unchecked_rounded,
                                        size: 14,
                                        color: done
                                            ? palette.accent
                                            : palette.muted,
                                      ),
                                      const SizedBox(width: 8),
                                      Expanded(
                                        child: Text(
                                          t['title'] as String? ?? 'Untitled',
                                          style: TextStyle(
                                            color: isSel
                                                ? Colors.white
                                                : palette.text,
                                            fontSize: 12.5,
                                            decoration: done
                                                ? TextDecoration.lineThrough
                                                : null,
                                          ),
                                          maxLines: 1,
                                          overflow: TextOverflow.ellipsis,
                                        ),
                                      ),
                                    ],
                                  ),
                                ),
                              );
                            },
                          ),
                  ),

                  // Left Form
                  Expanded(
                    flex: 55,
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
                            Text(
                              'Task name',
                              style: TextStyle(
                                color: palette.muted,
                                fontSize: 12,
                              ),
                            ),
                            const SizedBox(height: 6),
                            Container(
                              padding: const EdgeInsets.symmetric(
                                horizontal: 14,
                              ),
                              decoration: BoxDecoration(
                                color: palette.soft,
                                borderRadius: BorderRadius.circular(8),
                                border: Border.all(
                                  color: palette.border,
                                  width: 0.8,
                                ),
                              ),
                              child: TextField(
                                controller: _taskNameCtrl,
                                style: TextStyle(
                                  color: palette.text,
                                  fontSize: 13.5,
                                  fontWeight: FontWeight.w500,
                                ),
                                decoration: InputDecoration(
                                  hintText: 'Enter task title',
                                  hintStyle: TextStyle(
                                    color: palette.muted.withValues(
                                      alpha: 0.55,
                                    ),
                                    fontSize: 13,
                                  ),
                                  border: InputBorder.none,
                                ),
                              ),
                            ),

                            const SizedBox(height: 16),

                            MouseRegion(
                              cursor: SystemMouseCursors.click,
                              child: GestureDetector(
                                onTap: () => setState(
                                  () => _isCompleted = !_isCompleted,
                                ),
                                child: Row(
                                  children: [
                                    Container(
                                      width: 16,
                                      height: 16,
                                      decoration: BoxDecoration(
                                        shape: BoxShape.circle,
                                        border: Border.all(
                                          color: palette.muted,
                                          width: 1.5,
                                        ),
                                        color: _isCompleted
                                            ? palette.accent
                                            : Colors.transparent,
                                      ),
                                      child: _isCompleted
                                          ? const Icon(
                                              Icons.check,
                                              size: 12,
                                              color: Colors.white,
                                            )
                                          : null,
                                    ),
                                    const SizedBox(width: 8),
                                    Text(
                                      'Mark as completed',
                                      style: TextStyle(
                                        color: palette.text,
                                        fontSize: 13,
                                        fontWeight: FontWeight.w500,
                                        decoration: _isCompleted
                                            ? TextDecoration.lineThrough
                                            : null,
                                      ),
                                    ),
                                  ],
                                ),
                              ),
                            ),

                            const SizedBox(height: 18),

                            Row(
                              children: [
                                Expanded(
                                  flex: 6,
                                  child: Column(
                                    crossAxisAlignment:
                                        CrossAxisAlignment.start,
                                    children: [
                                      Text(
                                        'Due date',
                                        style: TextStyle(
                                          color: palette.muted,
                                          fontSize: 12,
                                        ),
                                      ),
                                      const SizedBox(height: 6),
                                      InkWell(
                                        onTap: () async {
                                          final picked = await showDatePicker(
                                            context: context,
                                            initialDate:
                                                _dueDate ?? DateTime.now(),
                                            firstDate: DateTime(2020),
                                            lastDate: DateTime(2035),
                                          );
                                          if (picked != null) {
                                            setState(() => _dueDate = picked);
                                          }
                                        },
                                        child: Container(
                                          height: 38,
                                          padding: const EdgeInsets.symmetric(
                                            horizontal: 12,
                                          ),
                                          decoration: BoxDecoration(
                                            color: palette.soft,
                                            borderRadius: BorderRadius.circular(
                                              8,
                                            ),
                                            border: Border.all(
                                              color: palette.border,
                                              width: 0.8,
                                            ),
                                          ),
                                          alignment: Alignment.centerLeft,
                                          child: Text(
                                            _dueDate != null
                                                ? DateFormat('MMM d, y')
                                                      .format(_dueDate!)
                                                : 'No due date',
                                            style: TextStyle(
                                              color: _dueDate != null
                                                  ? palette.text
                                                  : palette.muted,
                                              fontSize: 13,
                                            ),
                                          ),
                                        ),
                                      ),
                                    ],
                                  ),
                                ),
                                const SizedBox(width: 16),
                                Expanded(
                                  flex: 4,
                                  child: Column(
                                    crossAxisAlignment:
                                        CrossAxisAlignment.start,
                                    children: [
                                      Text(
                                        'Priority',
                                        style: TextStyle(
                                          color: palette.muted,
                                          fontSize: 12,
                                        ),
                                      ),
                                      const SizedBox(height: 6),
                                      Container(
                                        height: 38,
                                        padding: const EdgeInsets.symmetric(
                                          horizontal: 12,
                                        ),
                                        decoration: BoxDecoration(
                                          color: palette.soft,
                                          borderRadius: BorderRadius.circular(
                                            8,
                                          ),
                                          border: Border.all(
                                            color: palette.border,
                                            width: 0.8,
                                          ),
                                        ),
                                        child: DropdownButtonHideUnderline(
                                          child: DropdownButton<String>(
                                            value: _priority,
                                            isExpanded: true,
                                            dropdownColor: palette.surface,
                                            icon: Icon(
                                              Icons.keyboard_arrow_down_rounded,
                                              size: 16,
                                              color: palette.muted,
                                            ),
                                            style: TextStyle(
                                              color: palette.text,
                                              fontSize: 13,
                                            ),
                                            onChanged: (val) => setState(
                                              () => _priority = val!,
                                            ),
                                            items: const [
                                              DropdownMenuItem(
                                                value: 'High',
                                                child: Text('High'),
                                              ),
                                              DropdownMenuItem(
                                                value: 'Medium',
                                                child: Text('Medium'),
                                              ),
                                              DropdownMenuItem(
                                                value: 'Low',
                                                child: Text('Low'),
                                              ),
                                            ],
                                          ),
                                        ),
                                      ),
                                    ],
                                  ),
                                ),
                              ],
                            ),

                            const SizedBox(height: 18),

                            Text(
                              'List',
                              style: TextStyle(
                                color: palette.muted,
                                fontSize: 12,
                              ),
                            ),
                            const SizedBox(height: 6),
                            Container(
                              height: 38,
                              padding: const EdgeInsets.symmetric(
                                horizontal: 12,
                              ),
                              decoration: BoxDecoration(
                                color: palette.soft,
                                borderRadius: BorderRadius.circular(8),
                                border: Border.all(
                                  color: palette.border,
                                  width: 0.8,
                                ),
                              ),
                              child: DropdownButtonHideUnderline(
                                child: DropdownButton<String>(
                                  value: _list,
                                  isExpanded: true,
                                  dropdownColor: palette.surface,
                                  icon: Icon(
                                    Icons.keyboard_arrow_down_rounded,
                                    size: 16,
                                    color: palette.muted,
                                  ),
                                  style: TextStyle(
                                    color: palette.text,
                                    fontSize: 13,
                                  ),
                                  onChanged: (val) =>
                                      setState(() => _list = val!),
                                  items: const [
                                    DropdownMenuItem(
                                      value: 'General tasks',
                                      child: Text('General tasks'),
                                    ),
                                    DropdownMenuItem(
                                      value: 'Work',
                                      child: Text('Work'),
                                    ),
                                    DropdownMenuItem(
                                      value: 'Personal',
                                      child: Text('Personal'),
                                    ),
                                  ],
                                ),
                              ),
                            ),

                            const SizedBox(height: 18),

                            Text(
                              'Reminder',
                              style: TextStyle(
                                color: palette.muted,
                                fontSize: 12,
                              ),
                            ),
                            const SizedBox(height: 6),
                            Container(
                              height: 38,
                              padding: const EdgeInsets.symmetric(
                                horizontal: 12,
                              ),
                              decoration: BoxDecoration(
                                color: palette.soft,
                                borderRadius: BorderRadius.circular(8),
                                border: Border.all(
                                  color: palette.border,
                                  width: 0.8,
                                ),
                              ),
                              child: DropdownButtonHideUnderline(
                                child: DropdownButton<String>(
                                  value: _reminder,
                                  isExpanded: true,
                                  dropdownColor: palette.surface,
                                  icon: Icon(
                                    Icons.keyboard_arrow_down_rounded,
                                    size: 16,
                                    color: palette.muted,
                                  ),
                                  style: TextStyle(
                                    color: palette.text,
                                    fontSize: 13,
                                  ),
                                  onChanged: (val) =>
                                      setState(() => _reminder = val!),
                                  items: const [
                                    DropdownMenuItem(
                                      value: 'None',
                                      child: Text('None'),
                                    ),
                                    DropdownMenuItem(
                                      value: '1 hour before',
                                      child: Text('1 hour before'),
                                    ),
                                    DropdownMenuItem(
                                      value: '1 day before',
                                      child: Text('1 day before'),
                                    ),
                                  ],
                                ),
                              ),
                            ),

                            const SizedBox(height: 24),

                            Text(
                              'SUBTASKS · $completedCount OF ${_subtasks.length} COMPLETE',
                              style: TextStyle(
                                color: palette.muted,
                                fontSize: 11,
                                fontWeight: FontWeight.w700,
                                letterSpacing: 1.1,
                              ),
                            ),
                            const SizedBox(height: 10),

                            ..._subtasks.map((st) {
                              final isDone = st['done'] as bool? ?? false;
                              return Padding(
                                padding: const EdgeInsets.symmetric(
                                  vertical: 5,
                                ),
                                child: MouseRegion(
                                  cursor: SystemMouseCursors.click,
                                  child: GestureDetector(
                                    onTap: () {
                                      setState(() => st['done'] = !isDone);
                                    },
                                    child: Row(
                                      children: [
                                        Icon(
                                          isDone
                                              ? Icons.check_rounded
                                              : Icons
                                                    .radio_button_unchecked_rounded,
                                          size: 16,
                                          color: isDone
                                              ? palette.accent
                                              : palette.muted,
                                        ),
                                        const SizedBox(width: 10),
                                        Expanded(
                                          child: Text(
                                            st['title']?.toString() ?? '',
                                            style: TextStyle(
                                              color: isDone
                                                  ? palette.muted
                                                  : palette.text,
                                              fontSize: 13,
                                              decoration: isDone
                                                  ? TextDecoration.lineThrough
                                                  : null,
                                            ),
                                          ),
                                        ),
                                      ],
                                    ),
                                  ),
                                ),
                              );
                            }),

                            const SizedBox(height: 12),

                            MouseRegion(
                              cursor: SystemMouseCursors.click,
                              child: GestureDetector(
                                onTap: _showAddSubtaskDialog,
                                child: Container(
                                  padding: const EdgeInsets.symmetric(
                                    horizontal: 14,
                                    vertical: 7,
                                  ),
                                  decoration: BoxDecoration(
                                    color: palette.soft,
                                    borderRadius: BorderRadius.circular(8),
                                  ),
                                  child: Text(
                                    'Add subtask',
                                    style: TextStyle(
                                      color: palette.text,
                                      fontSize: 12,
                                      fontWeight: FontWeight.w500,
                                    ),
                                  ),
                                ),
                              ),
                            ),
                          ],
                        ),
                      ),
                    ),
                  ),

                  const SizedBox(width: 24),

                  // Right Notes Card (35%)
                  Expanded(
                    flex: 35,
                    child: Container(
                      padding: const EdgeInsets.all(22),
                      decoration: BoxDecoration(
                        color: palette.content,
                        borderRadius: BorderRadius.circular(14),
                        border: Border.all(color: palette.border, width: 1.0),
                      ),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(
                            'Notes',
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 16,
                              fontWeight: FontWeight.w600,
                            ),
                          ),
                          const SizedBox(height: 14),
                          Expanded(
                            child: TextField(
                              controller: _notesCtrl,
                              maxLines: null,
                              expands: true,
                              textAlignVertical: TextAlignVertical.top,
                              style: TextStyle(
                                color: palette.textSecondary,
                                fontSize: 13,
                                height: 1.6,
                              ),
                              decoration: InputDecoration(
                                hintText: 'Add task notes…',
                                hintStyle: TextStyle(
                                  color: palette.muted.withValues(alpha: 0.55),
                                  fontSize: 13,
                                ),
                                border: InputBorder.none,
                              ),
                            ),
                          ),
                          const Divider(height: 20),
                          Text(
                            _updatedAt != null
                                ? 'Updated ${DateFormat('MMM d · h:mm a').format(_updatedAt!)}\nStored in local SQLite'
                                : 'Not yet saved\nStored in local SQLite',
                            style: TextStyle(
                              color: palette.muted,
                              fontSize: 11,
                              height: 1.4,
                            ),
                          ),
                        ],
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
