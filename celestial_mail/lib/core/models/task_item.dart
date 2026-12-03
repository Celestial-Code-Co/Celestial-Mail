enum TaskPriority { low, medium, high, urgent }

class TaskItem {
  final String id;
  final String listId;
  final String title;
  final String? notes;
  final DateTime? dueDate;
  final TaskPriority priority;
  final bool isCompleted;
  final DateTime? completedAt;
  final List<String> subtasks;

  const TaskItem({
    required this.id,
    required this.listId,
    required this.title,
    this.notes,
    this.dueDate,
    this.priority = TaskPriority.medium,
    this.isCompleted = false,
    this.completedAt,
    this.subtasks = const [],
  });

  TaskItem copyWith({
    String? title,
    String? notes,
    DateTime? dueDate,
    TaskPriority? priority,
    bool? isCompleted,
    DateTime? completedAt,
    List<String>? subtasks,
  }) {
    return TaskItem(
      id: id,
      listId: listId,
      title: title ?? this.title,
      notes: notes ?? this.notes,
      dueDate: dueDate ?? this.dueDate,
      priority: priority ?? this.priority,
      isCompleted: isCompleted ?? this.isCompleted,
      completedAt: completedAt ?? this.completedAt,
      subtasks: subtasks ?? this.subtasks,
    );
  }
}
