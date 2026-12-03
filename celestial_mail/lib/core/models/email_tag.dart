import 'package:flutter/material.dart';

class EmailTag {
  final String id;
  final String name;
  final Color color;
  final bool isSystem;

  const EmailTag({
    required this.id,
    required this.name,
    required this.color,
    this.isSystem = false,
  });
}
