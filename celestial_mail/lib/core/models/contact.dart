class ContactRecord {
  final String id;
  final String? accountId;
  final String? remoteId;
  final String? etag;
  final String displayName;
  final String email;
  final String? phone;
  final String? company;
  final String? notes;
  final String? photoPath;
  final int createdAt;
  final int updatedAt;

  const ContactRecord({
    required this.id,
    this.accountId,
    this.remoteId,
    this.etag,
    required this.displayName,
    required this.email,
    this.phone,
    this.company,
    this.notes,
    this.photoPath,
    required this.createdAt,
    this.updatedAt = 0,
  });

  ContactRecord copyWith({
    String? id,
    String? Function()? accountId,
    String? Function()? remoteId,
    String? Function()? etag,
    String? displayName,
    String? email,
    String? Function()? phone,
    String? Function()? company,
    String? Function()? notes,
    String? Function()? photoPath,
    int? createdAt,
    int? updatedAt,
  }) {
    return ContactRecord(
      id: id ?? this.id,
      accountId: accountId != null ? accountId() : this.accountId,
      remoteId: remoteId != null ? remoteId() : this.remoteId,
      etag: etag != null ? etag() : this.etag,
      displayName: displayName ?? this.displayName,
      email: email ?? this.email,
      phone: phone != null ? phone() : this.phone,
      company: company != null ? company() : this.company,
      notes: notes != null ? notes() : this.notes,
      photoPath: photoPath != null ? photoPath() : this.photoPath,
      createdAt: createdAt ?? this.createdAt,
      updatedAt: updatedAt ?? this.updatedAt,
    );
  }

  factory ContactRecord.fromJson(Map<String, dynamic> json) => ContactRecord(
    id: json['id'] as String? ?? '',
    accountId: json['account_id'] as String?,
    remoteId: json['remote_id'] as String?,
    etag: json['etag'] as String?,
    displayName: json['display_name'] as String? ?? '',
    email: json['email'] as String? ?? '',
    phone: json['phone'] as String?,
    company: json['company'] as String?,
    notes: json['notes'] as String?,
    photoPath: json['photo_path'] as String?,
    createdAt: (json['created_at'] as num?)?.toInt() ?? 0,
    updatedAt: (json['updated_at'] as num?)?.toInt() ?? 0,
  );

  Map<String, dynamic> toJson() => {
    'id': id,
    if (accountId != null) 'account_id': accountId,
    if (remoteId != null) 'remote_id': remoteId,
    if (etag != null) 'etag': etag,
    'display_name': displayName,
    'email': email,
    'phone': phone,
    'company': company,
    'notes': notes,
    if (photoPath != null) 'photo_path': photoPath,
    'created_at': createdAt,
    'updated_at': updatedAt > 0 ? updatedAt : createdAt,
  };
}
