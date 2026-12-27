//! 更新服务端到端测试：Atom 选版、验签、流式下载摘要、安全解压与暂存。

use std::collections::HashMap;
use std::io::{Cursor, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};

use augit_infrastructure::updates::{
    release_asset_url, ExecutableVersionProbe, HttpError, HttpResponse, HttpTransport,
    SemanticVersion, StagedUpdate, UpdateCheckResult, UpdateError, UpdateManifest, UpdateService,
    UpdateServiceOptions, UpdateSignature, WinHttpTransport, MANIFEST_ASSET_NAME,
    RELEASES_FEED_URL, SIGNATURE_ASSET_NAME,
};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::pkcs8::EncodePublicKey;
use sha2::{Digest, Sha256};

#[derive(Clone)]
struct Reply {
    status: u16,
    body: Vec<u8>,
    content_length: Option<u64>,
    chunk_size: Option<usize>,
}

impl Reply {
    fn ok(body: impl Into<Vec<u8>>) -> Self {
        let body = body.into();
        let length = body.len() as u64;
        Self {
            status: 200,
            body,
            content_length: Some(length),
            chunk_size: None,
        }
    }
}

struct ChunkReader {
    data: Vec<u8>,
    position: usize,
    chunk_size: usize,
}

impl Read for ChunkReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.position >= self.data.len() || buffer.is_empty() {
            return Ok(0);
        }
        let count = buffer
            .len()
            .min(self.chunk_size.max(1))
            .min(self.data.len() - self.position);
        buffer[..count].copy_from_slice(&self.data[self.position..self.position + count]);
        self.position += count;
        Ok(count)
    }
}

#[derive(Clone, Default)]
struct MemoryTransport {
    routes: Arc<Mutex<HashMap<String, Result<Reply, HttpError>>>>,
    requests: Arc<Mutex<Vec<String>>>,
}

impl MemoryTransport {
    fn new() -> Self {
        Self::default()
    }

    fn set_ok(&self, url: &str, body: impl Into<Vec<u8>>) {
        self.routes
            .lock()
            .unwrap()
            .insert(url.to_owned(), Ok(Reply::ok(body)));
    }

    fn set_reply(&self, url: &str, reply: Reply) {
        self.routes
            .lock()
            .unwrap()
            .insert(url.to_owned(), Ok(reply));
    }

    fn set_status(&self, url: &str, status: u16) {
        self.set_reply(
            url,
            Reply {
                status,
                body: Vec::new(),
                content_length: Some(0),
                chunk_size: None,
            },
        );
    }

    fn set_error(&self, url: &str, error: HttpError) {
        self.routes
            .lock()
            .unwrap()
            .insert(url.to_owned(), Err(error));
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl HttpTransport for MemoryTransport {
    fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
        self.requests.lock().unwrap().push(url.to_owned());
        let entry = self
            .routes
            .lock()
            .unwrap()
            .get(url)
            .cloned()
            .ok_or_else(|| HttpError::Network {
                operation: format!("GET {url}"),
                code: 404,
            })?;
        let reply = entry?;
        let body: Box<dyn Read + Send> = match reply.chunk_size {
            Some(chunk_size) => Box::new(ChunkReader {
                data: reply.body,
                position: 0,
                chunk_size,
            }),
            None => Box::new(Cursor::new(reply.body)),
        };
        Ok(HttpResponse {
            status: reply.status,
            content_length: reply.content_length,
            body,
        })
    }
}

struct FakeVersionProbe {
    version: Option<String>,
}

impl ExecutableVersionProbe for FakeVersionProbe {
    fn product_version(&self, _executable: &Path) -> Option<String> {
        self.version.clone()
    }
}

struct Fixture {
    signing: SigningKey,
    public_key_base64: String,
    transport: MemoryTransport,
    manifest: UpdateManifest,
    manifest_url: String,
    signature_url: String,
    asset_url: String,
}

fn signing_key() -> SigningKey {
    SigningKey::from_slice(&[11u8; 32]).unwrap()
}

fn feed(tags: &[&str]) -> String {
    let entries: String = tags
        .iter()
        .map(|tag| {
            format!(
                "<entry><id>tag:github.com,2008:Repository/1/{tag}</id><link rel=\"alternate\" type=\"text/html\" href=\"https://github.com/Paranoid49/Augit/releases/tag/{tag}\"/></entry>"
            )
        })
        .collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><feed xmlns=\"http://www.w3.org/2005/Atom\" xmlns:media=\"http://search.yahoo.com/mrss/\"><title>Release notes</title>{entries}</feed>"
    )
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn make_fixture(version: &str, zip: Vec<u8>, feed_tags: &[&str]) -> Fixture {
    let signing = signing_key();
    let public_key_base64 = STANDARD.encode(
        signing
            .verifying_key()
            .to_public_key_der()
            .unwrap()
            .as_bytes(),
    );
    let tag = format!("v{version}");
    let asset = format!("Augit-{version}-win-x64-portable.zip");
    let asset_url = format!("https://github.com/Paranoid49/Augit/releases/download/{tag}/{asset}");
    let manifest = UpdateManifest {
        schema: 1,
        version: version.to_owned(),
        tag: tag.clone(),
        asset,
        url: asset_url.clone(),
        size: zip.len() as i64,
        sha256: sha256_hex(&zip),
        notes_url: Some(format!(
            "https://github.com/Paranoid49/Augit/releases/tag/{tag}"
        )),
        published_at: Some("2026-10-17T00:00:00Z".to_owned()),
    };
    let manifest_url = release_asset_url(&tag, MANIFEST_ASSET_NAME);
    let signature_url = release_asset_url(&tag, SIGNATURE_ASSET_NAME);
    let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
    let signature: Signature = signing.sign(&manifest_bytes);
    let signature_base64 = STANDARD.encode(signature.to_bytes());
    let transport = MemoryTransport::new();
    transport.set_ok(RELEASES_FEED_URL, feed(feed_tags));
    transport.set_ok(&manifest_url, manifest_bytes);
    transport.set_ok(&signature_url, format!("{signature_base64}\n"));
    transport.set_ok(&asset_url, zip.clone());
    Fixture {
        signing,
        public_key_base64,
        transport,
        manifest,
        manifest_url,
        signature_url,
        asset_url,
    }
}

fn install_signed_manifest(fixture: &Fixture, manifest: &UpdateManifest) {
    let bytes = serde_json::to_vec(manifest).unwrap();
    let signature: Signature = fixture.signing.sign(&bytes);
    fixture.transport.set_ok(&fixture.manifest_url, bytes);
    fixture.transport.set_ok(
        &fixture.signature_url,
        format!("{}\n", STANDARD.encode(signature.to_bytes())),
    );
}

fn make_service(
    fixture: &Fixture,
    staging_root: &Path,
    current_version: &str,
    probe_version: Option<&str>,
) -> UpdateService {
    UpdateService::with_options(
        current_version,
        UpdateServiceOptions {
            staging_root: Some(staging_root.to_path_buf()),
            public_key_base64: Some(fixture.public_key_base64.clone()),
            transport: Some(Arc::new(fixture.transport.clone())),
            version_probe: Some(Arc::new(FakeVersionProbe {
                version: probe_version.map(ToOwned::to_owned),
            })),
        },
    )
    .unwrap()
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for byte in data {
        crc ^= *byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn push_u16(bytes: &mut Vec<u8>, value: u16) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn stored_zip_with_modes(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
    let mut archive = Vec::new();
    let mut central = Vec::new();
    for (name, data, mode) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        let local_offset = archive.len() as u32;
        push_u32(&mut archive, 0x0403_4b50);
        push_u16(&mut archive, 20);
        push_u16(&mut archive, 0x0800);
        push_u16(&mut archive, 0);
        push_u16(&mut archive, 0);
        push_u16(&mut archive, 0);
        push_u32(&mut archive, crc);
        push_u32(&mut archive, data.len() as u32);
        push_u32(&mut archive, data.len() as u32);
        push_u16(&mut archive, name_bytes.len() as u16);
        push_u16(&mut archive, 0);
        archive.extend_from_slice(name_bytes);
        archive.extend_from_slice(data);

        push_u32(&mut central, 0x0201_4b50);
        push_u16(&mut central, 0x0314);
        push_u16(&mut central, 20);
        push_u16(&mut central, 0x0800);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u32(&mut central, crc);
        push_u32(&mut central, data.len() as u32);
        push_u32(&mut central, data.len() as u32);
        push_u16(&mut central, name_bytes.len() as u16);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u32(&mut central, mode << 16);
        push_u32(&mut central, local_offset);
        central.extend_from_slice(name_bytes);
    }
    let central_offset = archive.len() as u32;
    let central_size = central.len() as u32;
    archive.extend_from_slice(&central);
    push_u32(&mut archive, 0x0605_4b50);
    push_u16(&mut archive, 0);
    push_u16(&mut archive, 0);
    push_u16(&mut archive, entries.len() as u16);
    push_u16(&mut archive, entries.len() as u16);
    push_u32(&mut archive, central_size);
    push_u32(&mut archive, central_offset);
    push_u16(&mut archive, 0);
    archive
}

fn stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let modes: Vec<(&str, &[u8], u32)> = entries
        .iter()
        .map(|(name, data)| (*name, *data, 0o100644))
        .collect();
    stored_zip_with_modes(&modes)
}

fn portable_zip() -> Vec<u8> {
    stored_zip(&[("Augit/Augit.exe", b"MZ synthetic Augit executable fixture")])
}

fn error_text(result: Result<StagedUpdate, UpdateError>) -> String {
    match result {
        Ok(_) => panic!("预期失败，但暂存成功"),
        Err(error) => error.to_string(),
    }
}

#[test]
fn updates_service_checks_highest_semver_then_downloads_digests_and_stages() {
    let temporary = tempfile::tempdir().unwrap();
    let staging_root = temporary.path().join("updates");
    let zip = portable_zip();
    let fixture = make_fixture(
        "9.9.9",
        zip.clone(),
        &["v9.9.9-rc.1", "v0.8.0", "v9.9.9", "v1.2.3"],
    );
    let service = make_service(&fixture, &staging_root, "0.9.0+local", Some("9.9.9+commit"));
    assert_eq!(service.current_version(), "0.9.0");
    assert_eq!(service.staging_root(), staging_root.as_path());
    assert!(matches!(
        service.download_last(),
        Err(UpdateError::NoVerifiedUpdate)
    ));

    let checked: UpdateCheckResult = service.check();
    assert_eq!(checked.error, None);
    assert!(checked.available);
    assert_eq!(checked.current_version, "0.9.0");
    assert_eq!(checked.version.as_deref(), Some("9.9.9"));
    assert_eq!(checked.manifest.as_ref(), Some(&fixture.manifest));
    let requests = fixture.transport.requests();
    assert_eq!(
        &requests[..3],
        [
            RELEASES_FEED_URL.to_owned(),
            fixture.manifest_url.clone(),
            fixture.signature_url.clone()
        ]
    );

    let staged: StagedUpdate = service.download_last().expect("已验签更新应可暂存");
    assert_eq!(staged.manifest, fixture.manifest);
    assert_eq!(
        staged.package_path,
        staging_root.join("9.9.9").join(&fixture.manifest.asset)
    );
    assert_eq!(
        staged.app_directory,
        staging_root.join("9.9.9").join("app").join("Augit")
    );
    assert_eq!(std::fs::read(&staged.package_path).unwrap(), zip);
    assert_eq!(
        std::fs::read(staged.app_directory.join("Augit.exe")).unwrap(),
        b"MZ synthetic Augit executable fixture"
    );
    assert!(fixture.transport.requests().contains(&fixture.asset_url));

    // 同一份已验签清单可重复暂存，旧的 app 目录会被清理后重建。
    let again = service.stage().expect("stage 别名应可重新暂存");
    assert_eq!(again.app_directory, staged.app_directory);
    assert!(again.package_path.is_file());
    assert_eq!(service.stage_last().unwrap().manifest.version, "9.9.9");
}

#[test]
fn updates_service_rejects_tampered_signature_before_parsing_or_downloading() {
    let temporary = tempfile::tempdir().unwrap();
    let staging_root = temporary.path().join("updates");
    let fixture = make_fixture("1.0.0", portable_zip(), &["v0.9.0", "v1.0.0"]);
    fixture
        .transport
        .set_ok(&fixture.signature_url, STANDARD.encode([0u8; 64]));
    let service = make_service(&fixture, &staging_root, "0.9.0", Some("1.0.0"));
    let checked = service.check();
    assert!(!checked.available);
    assert!(checked.error.as_deref().unwrap().contains("签名"));
    assert!(checked.manifest.is_none());
    assert!(matches!(
        service.download_last(),
        Err(UpdateError::NoVerifiedUpdate)
    ));
    assert!(!fixture.transport.requests().contains(&fixture.asset_url));

    // 已经签名但内容不是 JSON：验签通过后才在解析阶段被拒绝。
    let invalid_json = b"not-json".to_vec();
    let signature: Signature = fixture.signing.sign(&invalid_json);
    fixture
        .transport
        .set_ok(&fixture.manifest_url, invalid_json);
    fixture.transport.set_ok(
        &fixture.signature_url,
        STANDARD.encode(signature.to_bytes()),
    );
    let checked = service.check();
    assert!(!checked.available);
    assert!(checked.error.as_deref().unwrap().contains("更新清单无效"));

    // 签名有效但 tag 与所选发布不一致：内容校验拒绝。
    let mut wrong_tag = fixture.manifest.clone();
    wrong_tag.tag = "v2.0.0".to_owned();
    install_signed_manifest(&fixture, &wrong_tag);
    let checked = service.check();
    assert!(!checked.available);
    assert!(checked.error.as_deref().unwrap().contains("内容无效"));
    assert!(!fixture.transport.requests().contains(&fixture.asset_url));
}

#[test]
fn updates_service_does_not_offer_same_or_older_version() {
    let temporary = tempfile::tempdir().unwrap();
    let staging_root = temporary.path().join("updates");
    let fixture = make_fixture("1.0.0", portable_zip(), &["v1.0.0"]);
    let equal = make_service(&fixture, &staging_root, "1.0.0+local-build", Some("1.0.0"));
    let checked = equal.check();
    assert_eq!(checked.error, None);
    assert!(!checked.available);
    assert_eq!(checked.version.as_deref(), Some("1.0.0"));
    assert!(checked.manifest.is_some());
    assert!(matches!(
        equal.download_last(),
        Err(UpdateError::NoVerifiedUpdate)
    ));

    let older = make_service(&fixture, &staging_root, "1.0.0-rc.1", Some("1.0.0"));
    let checked = older.check();
    assert!(checked.available);
    assert_eq!(checked.current_version, "1.0.0-rc.1");

    let newer = make_service(&fixture, &staging_root, "2.0.0", Some("1.0.0"));
    let checked = newer.check();
    assert!(!checked.available);
    assert_eq!(checked.error, None);
}

#[test]
fn updates_service_maps_rate_limit_network_and_feed_errors_to_readable_messages() {
    let temporary = tempfile::tempdir().unwrap();
    let staging_root = temporary.path().join("updates");
    let fixture = make_fixture("1.0.0", portable_zip(), &["v1.0.0"]);
    let service = make_service(&fixture, &staging_root, "0.9.0", Some("1.0.0"));
    for status in [403, 429] {
        fixture.transport.set_status(RELEASES_FEED_URL, status);
        let checked = service.check();
        assert!(!checked.available);
        let error = checked.error.unwrap();
        assert!(error.contains("限制"), "{error}");
        assert!(!error.contains("403") && !error.contains("406"), "{error}");
    }
    fixture.transport.set_status(RELEASES_FEED_URL, 500);
    assert!(service
        .check()
        .error
        .unwrap()
        .contains("无法连接 GitHub 更新服务"));
    fixture.transport.set_error(
        RELEASES_FEED_URL,
        HttpError::Timeout("接收 HTTP 响应".to_owned()),
    );
    assert!(service.check().error.unwrap().contains("超时"));
    fixture.transport.set_error(
        RELEASES_FEED_URL,
        HttpError::Network {
            operation: "连接更新服务器".to_owned(),
            code: 12029,
        },
    );
    assert!(service
        .check()
        .error
        .unwrap()
        .contains("无法连接 GitHub 更新服务"));
    fixture
        .transport
        .set_ok(RELEASES_FEED_URL, "<feed>truncated");
    assert!(service.check().error.unwrap().contains("无效的发布信息"));

    let oversized = fixture.clone_transport();
    oversized.set_ok(RELEASES_FEED_URL, vec![b'x'; 512 * 1024 + 1]);
    let oversized_service = UpdateService::with_options(
        "0.9.0",
        UpdateServiceOptions {
            staging_root: Some(staging_root.clone()),
            public_key_base64: Some(fixture.public_key_base64.clone()),
            transport: Some(Arc::new(oversized)),
            version_probe: Some(Arc::new(FakeVersionProbe {
                version: Some("1.0.0".to_owned()),
            })),
        },
    )
    .unwrap();
    assert!(oversized_service
        .check()
        .error
        .unwrap()
        .contains("无效的发布信息"));
}

impl Fixture {
    // 克隆路由表而保留同一份签名私钥，便于派生单个失败场景。
    fn clone_transport(&self) -> MemoryTransport {
        let cloned = MemoryTransport::new();
        *cloned.routes.lock().unwrap() = self.transport.routes.lock().unwrap().clone();
        cloned
    }
}

#[test]
fn updates_service_rejects_hash_length_http_and_cancelled_downloads_without_partial_files() {
    let temporary = tempfile::tempdir().unwrap();
    let staging_root = temporary.path().join("updates");
    let zip = portable_zip();
    let fixture = make_fixture("1.0.0", zip.clone(), &["v1.0.0"]);
    let service = make_service(&fixture, &staging_root, "0.9.0", Some("1.0.0"));

    assert!(service
        .check_with_cancel(|| true)
        .error
        .unwrap()
        .contains("已取消"));
    assert!(fixture.transport.requests().is_empty());
    assert!(service.check().available);
    assert!(matches!(
        service.download_last_with_cancel(|| true),
        Err(UpdateError::Cancelled)
    ));
    let package = staging_root.join("1.0.0").join(&fixture.manifest.asset);
    assert!(!package.exists());

    let mut wrong_hash = fixture.manifest.clone();
    wrong_hash.sha256 = "0".repeat(64);
    install_signed_manifest(&fixture, &wrong_hash);
    assert!(service.check().available);
    let error = error_text(service.download_last());
    assert!(error.contains("SHA-256 校验失败"), "{error}");
    assert!(!package.exists(), "摘要失败必须删除下载文件");
    assert!(!staging_root.join("1.0.0").join("app").exists());

    let mut wrong_size = fixture.manifest.clone();
    wrong_size.size -= 1;
    install_signed_manifest(&fixture, &wrong_size);
    assert!(service.check().available);
    let error = error_text(service.download_last());
    assert!(error.contains("响应大小超过清单大小"), "{error}");
    assert!(!package.exists());

    let mut truncated = fixture.manifest.clone();
    truncated.sha256 = sha256_hex(&zip);
    install_signed_manifest(&fixture, &truncated);
    fixture.transport.set_reply(
        &fixture.asset_url,
        Reply {
            status: 200,
            body: zip[..zip.len() - 5].to_vec(),
            content_length: None,
            chunk_size: Some(7),
        },
    );
    assert!(service.check().available);
    let error = error_text(service.download_last());
    assert!(error.contains("更新包大小为"), "{error}");
    assert!(!package.exists(), "长度不符必须删除下载文件");

    fixture.transport.set_status(&fixture.asset_url, 404);
    assert!(matches!(
        service.download_last(),
        Err(UpdateError::HttpStatus(404))
    ));
    fixture.transport.set_status(&fixture.asset_url, 429);
    assert!(matches!(
        service.download_last(),
        Err(UpdateError::RateLimited)
    ));

    // 分块读取到与清单完全一致的内容时仍应成功。
    let fixture = make_fixture("1.0.0", zip.clone(), &["v1.0.0"]);
    fixture.transport.set_reply(
        &fixture.asset_url,
        Reply {
            status: 200,
            body: zip,
            content_length: None,
            chunk_size: Some(11),
        },
    );
    let chunked = make_service(&fixture, &staging_root, "0.9.0", Some("1.0.0"));
    assert!(chunked.check().available);
    assert!(chunked.download_last().is_ok());
}

#[test]
fn updates_service_blocks_zip_slip_symlink_and_bad_executable_payloads() {
    let temporary = tempfile::tempdir().unwrap();
    let staging_root = temporary.path().join("updates");

    // 1. 路径穿越：在调用 tar.exe 前就必须拒绝。
    let traversal = stored_zip(&[
        ("Augit/Augit.exe", b"MZ fake"),
        ("../escaped.txt", b"must not escape"),
    ]);
    let fixture = make_fixture("1.0.0", traversal, &["v1.0.0"]);
    let service = make_service(&fixture, &staging_root, "0.9.0", Some("1.0.0"));
    assert!(service.check().available);
    let error = error_text(service.download_last());
    assert!(error.contains("越界路径"), "{error}");
    assert!(!temporary.path().join("escaped.txt").exists());
    assert!(!staging_root.join("1.0.0").join("escaped.txt").exists());
    assert!(!staging_root.join("1.0.0").join("app").exists());

    // 2. Unix 符号链接条目。
    let symlink = stored_zip_with_modes(&[
        ("Augit/Augit.exe", b"MZ fake", 0o100644),
        ("link.txt", b"target", 0o120777),
    ]);
    let fixture = make_fixture("1.0.0", symlink, &["v1.0.0"]);
    let service = make_service(&fixture, &staging_root, "0.9.0", Some("1.0.0"));
    assert!(service.check().available);
    let error = error_text(service.download_last());
    assert!(error.contains("符号链接"), "{error}");
    assert!(!staging_root.join("1.0.0").join("app").exists());

    // 3. 缺少 Augit.exe。
    let missing = stored_zip(&[("readme.txt", b"no executable")]);
    let fixture = make_fixture("1.0.0", missing, &["v1.0.0"]);
    let service = make_service(&fixture, &staging_root, "0.9.0", Some("1.0.0"));
    assert!(service.check().available);
    let error = error_text(service.download_last());
    assert!(error.contains("唯一的 Augit.exe"), "{error}");
    assert!(!staging_root.join("1.0.0").join("app").exists());

    // 4. 并非 ZIP，虽摘要正确也不能暂存。
    let fixture = make_fixture("1.0.0", b"not a zip archive".to_vec(), &["v1.0.0"]);
    let service = make_service(&fixture, &staging_root, "0.9.0", Some("1.0.0"));
    assert!(service.check().available);
    let error = error_text(service.download_last());
    assert!(error.contains("ZIP"), "{error}");
    assert!(!staging_root.join("1.0.0").join("app").exists());
}

#[test]
fn updates_service_requires_unique_executable_and_matching_product_version() {
    let temporary = tempfile::tempdir().unwrap();
    let staging_root = temporary.path().join("updates");

    let duplicate = stored_zip(&[
        ("Augit/Augit.exe", b"MZ first"),
        ("Other/Augit.exe", b"MZ second"),
    ]);
    let fixture = make_fixture("1.0.0", duplicate, &["v1.0.0"]);
    let service = make_service(&fixture, &staging_root, "0.9.0", Some("1.0.0"));
    assert!(service.check().available);
    assert!(error_text(service.download_last()).contains("唯一的 Augit.exe"));
    assert!(!staging_root.join("1.0.0").join("app").exists());

    let fixture = make_fixture("1.0.0", portable_zip(), &["v1.0.0"]);
    let mismatch = make_service(&fixture, &staging_root, "0.9.0", Some("0.9.9+commit"));
    assert!(mismatch.check().available);
    let error = error_text(mismatch.download_last());
    assert!(error.contains("版本为 0.9.9"), "{error}");
    assert!(error.contains("不一致"), "{error}");
    assert!(!staging_root.join("1.0.0").join("app").exists());

    let unknown = make_service(&fixture, &staging_root, "0.9.0", None);
    assert!(unknown.check().available);
    let error = error_text(unknown.download_last());
    assert!(error.contains("unknown"), "{error}");
    assert!(!staging_root.join("1.0.0").join("app").exists());
}

#[test]
fn updates_service_constructor_rejects_blank_version_and_bad_public_key() {
    assert!(matches!(
        UpdateService::new("   "),
        Err(UpdateError::InvalidArgument(_))
    ));
    let temporary = tempfile::tempdir().unwrap();
    let fixture = make_fixture("1.0.0", portable_zip(), &["v1.0.0"]);
    let invalid_key = UpdateService::with_transport(
        "0.9.0",
        temporary.path(),
        Arc::new(fixture.transport.clone()),
        "not-a-public-key",
    )
    .unwrap();
    let checked = invalid_key.check();
    assert!(!checked.available);
    assert!(checked.error.unwrap().contains("签名"));
}

#[test]
fn updates_service_public_signature_helper_matches_fixture_bytes() {
    let fixture = make_fixture("1.0.0", portable_zip(), &["v1.0.0"]);
    let bytes = serde_json::to_vec(&fixture.manifest).unwrap();
    let signature: Signature = fixture.signing.sign(&bytes);
    let encoded = STANDARD.encode(signature.to_bytes());
    assert!(UpdateSignature::verify(
        &bytes,
        &encoded,
        &fixture.public_key_base64
    ));
    assert!(SemanticVersion::try_parse(&fixture.manifest.version).is_some());
}

#[test]
fn updates_winhttp_transport_reads_streamed_loopback_response() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("绑定本机回环测试端口");
    let address = listener.local_addr().unwrap();
    let payload: Vec<u8> = (0..70_000u32)
        .map(|index| b'a' + (index % 26) as u8)
        .collect();
    let expected = payload.clone();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("接受 WinHTTP 连接");
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut request = Vec::new();
        let mut chunk = [0u8; 1024];
        loop {
            let read = stream.read(&mut chunk).expect("读取 WinHTTP 请求");
            if read == 0 {
                break;
            }
            request.extend_from_slice(&chunk[..read]);
            if request.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        let request_text = String::from_utf8_lossy(&request);
        assert!(
            request_text.starts_with("GET /fixture?x=1 HTTP/"),
            "{request_text}"
        );
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        )
        .unwrap();
        stream.write_all(&payload).unwrap();
        stream.flush().unwrap();
    });

    let transport =
        WinHttpTransport::with_timeouts("Augit/update-test", 2_000, 2_000, 2_000, 5_000);
    let mut response = transport
        .get(&format!("http://{address}/fixture?x=1"))
        .expect("本机 HTTP 请求应成功");
    assert_eq!(response.status, 200);
    assert_eq!(response.content_length, Some(expected.len() as u64));
    let mut body = Vec::new();
    response.body.read_to_end(&mut body).unwrap();
    assert_eq!(body, expected);
    server.join().unwrap();
}

#[test]
#[ignore = "手动联网冒烟：验证真实 GitHub Atom、WinHTTP TLS 与发布签名兼容性"]
fn updates_live_release_check_manual_smoke() {
    let temporary = tempfile::tempdir().unwrap();
    let service = UpdateService::with_options(
        "0.0.0",
        UpdateServiceOptions {
            staging_root: Some(temporary.path().join("staging")),
            ..UpdateServiceOptions::default()
        },
    )
    .unwrap();
    let checked = service.check_with_cancel(|| false);
    eprintln!("live check: {checked:?}");
    assert_eq!(checked.error, None);
    assert!(checked.available);
    assert!(checked.manifest.is_some());
    let staged = service
        .download_last()
        .expect("真实发布包应完成摘要、解压与版本校验");
    eprintln!("live staged: {:?}", staged);
    assert!(staged.package_path.is_file());
    assert!(staged.app_directory.join("Augit.exe").is_file());
    assert!(
        staged
            .app_directory
            .join("Augit.exe")
            .metadata()
            .unwrap()
            .len()
            > 0
    );
}
