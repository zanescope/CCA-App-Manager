//! Audit-field projection. Text policies are shared with the network verifier.
use privacy_redact::{mask_nonstandard_verify_url_path, mask_verify_urls_in_prose};
pub use privacy_redact::{
    mask_sensitive, redact_url_or_path_field, sanitize_endpoint_url_for_audit,
    sanitize_endpoint_url_for_audit_with_secrets, scrub_known_secrets_in_text,
};
use tx_engine::AuditRecord;

/// Apply the unified field-level privacy redaction policy to an [`AuditRecord`].
/// Dedicated path/URL fields (`target_path`, `backup_path`, `files[*].target_path`) are first
/// inspected structurally as standalone URLs or OS local paths via [`redact_url_or_path_field`]
/// (using WHATWG `url::Url` whole-component masking and component-level OS home directory masking),
/// while free-form prose (`note`) uses [`mask_sensitive`].
/// For verification records (`action == "verify-models"` or `app == "verifier"`), arbitrary
/// non-standard endpoint URL path segments are also masked in privacy mode so legacy on-disk
/// records with custom secret/tenant path components never leak.
/// Both `AuditStore::list_with_privacy(true)` and `AuditStore::export_json(true)` MUST route
/// through this single function so preview, table view, and clipboard export never drift.
pub fn redact_audit_record(record: &mut AuditRecord) {
    let is_url_sensitive = matches!(
        record.action.as_str(),
        "verify-models" | "verify-evidence" | "i18n-pack-sync"
    ) || record.app == "verifier";
    record.target_path = redact_url_or_path_field(&record.target_path);
    record.backup_path = record.backup_path.as_deref().map(redact_url_or_path_field);
    record.note = mask_sensitive(&record.note);
    if is_url_sensitive {
        record.target_path = mask_nonstandard_verify_url_path(&record.target_path);
        record.backup_path = record
            .backup_path
            .as_deref()
            .map(mask_nonstandard_verify_url_path);
        record.note = mask_verify_urls_in_prose(&record.note);
    }
    for file in &mut record.files {
        file.target_path = redact_url_or_path_field(&file.target_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_verification_fields_mask_nonstandard_paths() {
        let mut legacy_verify = AuditRecord {
            timestamp: "2026-11-27T00:00:00Z".into(),
            app: "verifier".into(),
            action: "verify-models".into(),
            root_id: None,
            tx_id: None,
            target_path: "https://relay.example/tenant/LEGACY_OPAQUE_CRED/v1/models".into(),
            before_sha256: None,
            after_sha256: None,
            backup_path: None,
            files: vec![],
            note: "最终地址=https://relay.example/tenant/LEGACY_OPAQUE_CRED/v1/models（10 ms）"
                .into(),
        };
        redact_audit_record(&mut legacy_verify);
        assert!(!legacy_verify.target_path.contains("LEGACY_OPAQUE_CRED"));
        assert!(!legacy_verify.target_path.contains("tenant"));
        assert!(!legacy_verify.note.contains("LEGACY_OPAQUE_CRED"));
        assert!(legacy_verify.target_path.ends_with("/v1/models"));

        // Historical verify-models URLs whose path segments contain straight apostrophe,
        // curly apostrophe, percent-encoded space, or hyphen must mask the full non-standard path.
        for (raw_seg, forbidden_sub) in [
            ("Example%20O'Connor", "Connor"),
            ("Example%20O\u{2019}Connor", "Connor"),
            ("Example%20O-Connor", "Connor"),
            ("Example%20O'Connor", "Example"),
        ] {
            let mut rec = AuditRecord {
                timestamp: "2026-11-27T00:00:00Z".into(),
                app: "verifier".into(),
                action: "verify-models".into(),
                root_id: None,
                tx_id: None,
                target_path: format!("https://relay.example/tenant/{raw_seg}/v1/models"),
                before_sha256: None,
                after_sha256: None,
                backup_path: None,
                files: vec![],
                note: format!("最终地址=https://relay.example/tenant/{raw_seg}/v1/models（15 ms）"),
            };
            redact_audit_record(&mut rec);
            assert_eq!(rec.target_path, "https://***/***/***/v1/models");
            assert_eq!(rec.note, "最终地址=https://***/***/***/v1/models（15 ms）");
            assert!(!rec.target_path.contains(forbidden_sub));
            assert!(!rec.note.contains(forbidden_sub));
        }
    }
}
