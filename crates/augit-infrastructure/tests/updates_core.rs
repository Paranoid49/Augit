//! 语义版本、签名、清单解析与 Windows 版本资源测试。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use augit_infrastructure::updates::{
    read_file_product_version, SemanticVersion, UpdateManifest, UpdateSignature, UpdateTrust,
};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey, VerifyingKey};
use p256::pkcs8::{DecodePublicKey, EncodePublicKey};

fn parse(value: &str) -> SemanticVersion {
    SemanticVersion::try_parse(value).unwrap_or_else(|| panic!("应可解析：{value}"))
}

fn hash_of(version: &SemanticVersion) -> u64 {
    let mut hasher = DefaultHasher::new();
    version.hash(&mut hasher);
    hasher.finish()
}

#[test]
fn updates_semver_parses_core_and_normalizes_build_metadata() {
    let version = parse(" 1.2.3+build.55+extra ");
    assert_eq!(
        (version.major(), version.minor(), version.patch()),
        (1, 2, 3)
    );
    assert!(!version.is_prerelease());
    assert_eq!(version.to_string(), "1.2.3");
    assert_eq!(parse("1.2.3+one"), parse("1.2.3+two"));
    assert_eq!(parse("1.2.3+one"), parse("1.2.3"));
    assert!(SemanticVersion::try_parse("v1.2.3").is_none());
    assert!(SemanticVersion::try_parse("+1.2.3").is_none());
}

#[test]
fn updates_semver_orders_prerelease_identifiers_like_semver_two() {
    let ordered = [
        "1.0.0-alpha",
        "1.0.0-alpha.1",
        "1.0.0-alpha.beta",
        "1.0.0-beta",
        "1.0.0-beta.2",
        "1.0.0-beta.11",
        "1.0.0-rc.1",
        "1.0.0",
    ];
    let versions: Vec<SemanticVersion> = ordered.iter().map(|value| parse(value)).collect();
    for pair in versions.windows(2) {
        assert!(pair[0] < pair[1], "{} 应低于 {}", pair[0], pair[1]);
    }
    assert!(parse("2.0.0-alpha") > parse("1.999.999"));
    assert!(parse("1.10.0") > parse("1.2.0"));
    assert!(parse("1.0.0-rc.1").is_prerelease());
    assert!(parse("1.0.0-1") < parse("1.0.0-alpha"));
    assert!(parse("1.0.0-alpha.2") < parse("1.0.0-alpha.10"));
    assert!(parse("1.0.0-alpha.999999999999999999999") > parse("1.0.0-alpha.2"));
    // 旧实现接受的数字前导零按数值相等处理。
    assert_eq!(parse("1.0.0-0"), parse("1.0.0-00"));
}

#[test]
fn updates_semver_accepts_legacy_numeric_forms_and_rejects_invalid() {
    assert_eq!(parse("01.002.0003").to_string(), "1.2.3");
    assert_eq!(parse("1.0.0-01"), parse("1.0.0-1"));
    assert_eq!(hash_of(&parse("1.0.0-01")), hash_of(&parse("1.0.0-1")));
    assert_eq!(parse("1.0.0--").to_string(), "1.0.0--");
    assert_eq!(parse("1.0.0-a-b").to_string(), "1.0.0-a-b");
    for invalid in [
        "",
        "   ",
        "1",
        "1.2",
        "1.2.3.4",
        "1.2.-3",
        "1.2.3-",
        "1.2.3-alpha..1",
        "1.2.3-alpha_1",
        "1.2.x",
        "2147483648.0.0",
        "1.0.-2147483649",
        "1.0.0-α",
    ] {
        assert!(
            invalid.parse::<SemanticVersion>().is_err(),
            "非法版本不应解析成功：{invalid:?}"
        );
    }
    // 旧实现把 "-1" 这类允许字符组成的标识按整数比较。
    assert!(parse("1.2.3--1") > parse("1.2.3--2"));
}

#[test]
fn updates_signature_verifies_p1363_and_rejects_tampering_or_bad_formats() {
    let signing = SigningKey::from_slice(&[7u8; 32]).unwrap();
    let payload = br#"{"schema":1,"version":"1.0.0"}"#;
    let signature: Signature = signing.sign(payload);
    let signature_base64 = STANDARD.encode(signature.to_bytes());
    let public_key_base64 = STANDARD.encode(
        signing
            .verifying_key()
            .to_public_key_der()
            .unwrap()
            .as_bytes(),
    );

    assert!(UpdateSignature::verify(
        payload,
        &signature_base64,
        &public_key_base64
    ));
    // 签名文件末尾换行/空白与 .NET Convert.FromBase64String 的容忍范围一致。
    assert!(UpdateSignature::verify(
        payload,
        &format!(" \r\n{signature_base64}\n"),
        &public_key_base64
    ));

    let mut tampered = payload.to_vec();
    tampered[0] ^= 1;
    assert!(!UpdateSignature::verify(
        &tampered,
        &signature_base64,
        &public_key_base64
    ));
    let other_key = SigningKey::from_slice(&[9u8; 32]).unwrap();
    let other_public = STANDARD.encode(
        other_key
            .verifying_key()
            .to_public_key_der()
            .unwrap()
            .as_bytes(),
    );
    assert!(!UpdateSignature::verify(
        payload,
        &signature_base64,
        &other_public
    ));
    assert!(!UpdateSignature::verify(
        payload,
        &STANDARD.encode([0u8; 64]),
        &public_key_base64
    ));
    assert!(!UpdateSignature::verify(
        payload,
        &STANDARD.encode([0u8; 63]),
        &public_key_base64
    ));
    assert!(!UpdateSignature::verify(
        payload,
        "not base64",
        &public_key_base64
    ));
    assert!(!UpdateSignature::verify(
        payload,
        &signature_base64,
        "not a key"
    ));
    assert!(!UpdateSignature::verify(
        payload,
        &signature_base64,
        &STANDARD.encode([1u8; 33])
    ));
}

#[test]
fn updates_signature_default_trust_key_is_valid_p256_spki() {
    let der = STANDARD.decode(UpdateTrust::PUBLIC_KEY_BASE64).unwrap();
    let key = VerifyingKey::from_public_key_der(&der).expect("内置公钥应为 P-256 SPKI");
    let encoded = key.to_public_key_der().unwrap();
    assert_eq!(encoded.as_bytes(), der.as_slice());
}

#[test]
fn updates_manifest_parses_metadata_case_insensitively_and_defaults_missing_fields() {
    let json = r#"{
        "SCHEMA": 1,
        "Version": "1.0.0",
        "tag": "v1.0.0",
        "asset": "a.zip",
        "URL": "https://github.com/Paranoid49/Augit/releases/download/v1.0.0/a.zip",
        "size": 12,
        "Sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "notesUrl": "https://github.com/Paranoid49/Augit/releases/tag/v1.0.0",
        "publishedAt": "2026-10-17T00:00:00Z",
        "futureField": {"ignored": true}
    }"#;
    let manifest = UpdateManifest::try_parse(json.as_bytes()).unwrap();
    assert_eq!(manifest.schema, 1);
    assert_eq!(manifest.version, "1.0.0");
    assert_eq!(manifest.size, 12);
    assert_eq!(
        manifest.notes_url.as_deref(),
        Some("https://github.com/Paranoid49/Augit/releases/tag/v1.0.0")
    );
    assert_eq!(
        manifest.published_at.as_deref(),
        Some("2026-10-17T00:00:00Z")
    );
    assert_eq!(
        UpdateManifest::try_parse(json.as_bytes()).unwrap(),
        manifest
    );

    let defaults = UpdateManifest::try_parse(b"{}").unwrap();
    assert_eq!(defaults, UpdateManifest::default());
    let with_null_notes =
        UpdateManifest::try_parse(br#"{"schema":1,"notesUrl":null,"publishedAt":null}"#).unwrap();
    assert!(with_null_notes.notes_url.is_none());
    assert!(with_null_notes.published_at.is_none());
}

#[test]
fn updates_manifest_rejects_malformed_json_and_wrong_field_types() {
    assert!(UpdateManifest::try_parse(br#"null"#)
        .unwrap_err()
        .contains("为空"));
    for invalid in [
        &b"{"[..],
        b"",
        b"[]",
        b"42",
        br#"{"schema":"1"}"#,
        br#"{"schema":1.5}"#,
        br#"{"schema":2147483648}"#,
        br#"{"size":"12"}"#,
        br#"{"size":12.5}"#,
        br#"{"version":1}"#,
        br#"{"version":null}"#,
        br#"{"notesUrl":12}"#,
    ] {
        assert!(
            UpdateManifest::try_parse(invalid).is_err(),
            "无效清单应被拒绝：{:?}",
            String::from_utf8_lossy(invalid)
        );
    }
}

#[test]
fn updates_manifest_validates_tag_size_hash_asset_and_release_url() {
    let manifest = UpdateManifest {
        schema: 1,
        version: "1.0.0-rc.1".to_owned(),
        tag: "v1.0.0-rc.1".to_owned(),
        asset: "Augit-1.0.0-rc.1-win-x64-portable.ZIP".to_owned(),
        url: "https://GITHUB.com/Paranoid49/Augit/releases/download/v1.0.0-rc.1/Augit-1.0.0-rc.1-win-x64-portable.ZIP?download=1".to_owned(),
        size: 123,
        sha256: "aBcD".repeat(16),
        notes_url: None,
        published_at: None,
    };
    manifest.validate("v1.0.0-rc.1").unwrap();
    let mut changed = manifest.clone();
    changed.schema = 2;
    assert!(changed
        .validate("v1.0.0-rc.1")
        .unwrap_err()
        .contains("不支持的更新清单版本"));
    let mut changed = manifest.clone();
    changed.version = "not-version".to_owned();
    assert!(changed
        .validate("v1.0.0-rc.1")
        .unwrap_err()
        .contains("版本号无效"));
    assert!(manifest
        .validate("v1.0.1")
        .unwrap_err()
        .contains("发布 tag 不一致"));
    let mut changed = manifest.clone();
    changed.tag = "v1.0.0".to_owned();
    assert!(changed
        .validate("v1.0.0")
        .unwrap_err()
        .contains("tag 与版本号不一致"));
    for size in [0, -1, 200 * 1024 * 1024 + 1] {
        let mut changed = manifest.clone();
        changed.size = size;
        assert!(changed
            .validate(&manifest.tag)
            .unwrap_err()
            .contains("大小超出允许范围"));
    }
    for sha in ["xyz", &"a".repeat(63), &"g".repeat(64)] {
        let mut changed = manifest.clone();
        changed.sha256 = sha.to_owned();
        assert!(changed
            .validate(&manifest.tag)
            .unwrap_err()
            .contains("SHA-256"));
    }
    for asset in ["", "   ", "dir/a.zip", "dir\\a.zip", "a.tar.gz"] {
        let mut changed = manifest.clone();
        changed.asset = asset.to_owned();
        assert!(changed
            .validate(&manifest.tag)
            .unwrap_err()
            .contains("文件名无效"));
    }
    for url in [
        "https://evil.example/Augit.zip".to_owned(),
        "http://github.com/Paranoid49/Augit/releases/download/v1.0.0-rc.1/Augit-1.0.0-rc.1-win-x64-portable.ZIP".to_owned(),
        "https://github.com.evil.example/Paranoid49/Augit/releases/download/v1.0.0-rc.1/Augit-1.0.0-rc.1-win-x64-portable.ZIP".to_owned(),
        "https://evil@github.com/Paranoid49/Augit/releases/download/v1.0.0-rc.1/Augit-1.0.0-rc.1-win-x64-portable.ZIP".to_owned(),
        "https://github.com:8443/Paranoid49/Augit/releases/download/v1.0.0-rc.1/Augit-1.0.0-rc.1-win-x64-portable.ZIP".to_owned(),
        "https://github.com/other/repo/releases/download/v1.0.0-rc.1/Augit-1.0.0-rc.1-win-x64-portable.ZIP".to_owned(),
        "https://github.com/Paranoid49/Augit/releases/download/v1.0.0-rc.1/Other.ZIP".to_owned(),
        format!(
            "https://github.com/Paranoid49/Augit/releases/download/v1.0.0-rc.1/{}",
            manifest.asset
        ) + "\\evil",
    ] {
        let mut changed = manifest.clone();
        changed.url = url;
        assert!(
            changed.validate(&manifest.tag).is_err(),
            "越界或非 Release 地址不应通过：{}",
            changed.url
        );
    }
    let lower = "https://github.com/Paranoid49/Augit/releases/download/v1.0.0-rc.1/Augit-1.0.0-rc.1-win-x64-portable.ZIP";
    let mut changed = manifest.clone();
    changed.url = lower.to_owned();
    changed.validate(&manifest.tag).unwrap();
    assert_eq!(manifest.asset.ends_with("ZIP"), true);
}

#[test]
fn updates_file_version_probe_reads_real_windows_pe_product_version() {
    let powershell = std::path::PathBuf::from(
        std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()),
    )
    .join("System32")
    .join("WindowsPowerShell")
    .join("v1.0")
    .join("powershell.exe");
    let product = read_file_product_version(&powershell).expect("PowerShell PE 应有版本资源");
    assert!(!product.trim().is_empty(), "ProductVersion 不应为空");
    assert!(product.chars().next().is_some_and(|ch| ch.is_ascii_digit()));
    assert!(
        read_file_product_version(std::path::Path::new("Z:\\definitely-missing\\file.exe"))
            .is_none()
    );
}
