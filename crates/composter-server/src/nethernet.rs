//! Offline-provisioned, single-frontend transport. No lookup, generated key or trust fallback.
use crate::config::{BedrockSettings, NethernetSettings};
use anyhow::{Context, Result, ensure};
use composter_bedrock::{
    AuthTrust, StaticKeySource,
    nethernet::{Operator, Options, StandardOptions},
};
use composter_bedrock_protocol::auth::{RsaVerifyingKey, TrustAnchors};
use p384::{SecretKey, elliptic_curve::Generate, pkcs8::EncodePrivateKey};
use rsa::{pkcs8::DecodePublicKey, traits::PublicKeyParts};
use std::{collections::HashSet, fs::File, io::Read, net::Ipv4Addr, path::Path, sync::Arc};
use zeroize::Zeroizing;

pub fn prepare(settings: &NethernetSettings) -> Result<(AuthTrust, Options)> {
    let present = |s: &str| !s.is_empty() && s.trim() == s && !s.chars().any(char::is_control);
    let domain = &settings.idp_domain;
    ensure!(
        domain.len() <= 253
            && domain.split('.').all(|part| {
                (1..=63).contains(&part.len())
                    && !part.starts_with('-')
                    && !part.ends_with('-')
                    && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            }),
        "nethernet: invalid idp_domain"
    );
    ensure!(
        present(&settings.level) && present(&settings.audience),
        "nethernet: missing level or audience"
    );
    let mut allowed = HashSet::new();
    ensure!(
        !settings.allowed_xuids.is_empty(),
        "nethernet: allowed_xuids must not be empty"
    );
    for value in &settings.allowed_xuids {
        let id = value.parse::<u64>().context("nethernet: invalid XUID")?;
        ensure!(
            id != 0 && id.to_string() == *value && allowed.insert(id),
            "nethernet: expected unique nonzero decimal XUIDs"
        );
    }

    ensure!(
        !settings.trusted_keys.is_empty(),
        "nethernet: trusted_keys must not be empty"
    );
    let mut ids = HashSet::new();
    for key in &settings.trusted_keys {
        ensure!(
            present(&key.kid) && present(&key.issuer) && ids.insert(&key.kid),
            "nethernet: expected unique key IDs and nonempty issuers"
        );
    }

    let dir = Path::new("nethernet-keys");
    let _directory =
        private_open(dir, true).context("nethernet: private nethernet-keys directory required")?;
    let operator = Operator::from_pkcs8_der(
        settings.operator_domain.clone(),
        &read_key(dir, &settings.operator_pkcs8_file).context("nethernet: operator_pkcs8_file")?,
    )
    .context("nethernet: invalid operator_domain or P-384 PKCS#8 key")?;
    let mut source = StaticKeySource::new();
    for entry in &settings.trusted_keys {
        let der = read_key(dir, &entry.rsa_spki_file).context("nethernet: rsa_spki_file")?;
        let key =
            rsa::PublicKey::from_public_key_der(&der).context("nethernet: invalid RSA SPKI")?;
        ensure!(
            key.n().bit_width() >= 2048,
            "nethernet: RSA keys must be at least 2048 bits"
        );
        source = source.with_key(
            &entry.kid,
            RsaVerifyingKey::from_public_key(key),
            &entry.issuer,
        );
    }
    let trust = AuthTrust {
        anchors: TrustAnchors::new(vec![]),
        token_keys: Arc::new(source),
        audience: settings.audience.clone(),
    };
    let options = Options {
        operator,
        idp_domain: domain.clone(),
        level: settings.level.clone(),
        authorize: Arc::new(move |identity| allowed.contains(&identity.xuid)),
    };
    Ok((trust, options))
}

pub fn prepare_standard(bedrock: &BedrockSettings, world_dir: &Path) -> Result<StandardOptions> {
    let path = &bedrock.operator_key_file;
    ensure!(
        !path.as_os_str().is_empty(),
        "nethernet: bedrock.operator_key_file must not be empty"
    );
    let der = match File::open(path) {
        Ok(file) => {
            const LIMIT: usize = 16 * 1024;
            let mut buf = Vec::new();
            file.take((LIMIT + 1) as u64)
                .read_to_end(&mut buf)
                .with_context(|| format!("cannot read NetherNet operator key {}", path.display()))?;
            ensure!(
                !buf.is_empty() && buf.len() <= LIMIT,
                "NetherNet operator key {} must be 1..={LIMIT} bytes",
                path.display()
            );
            Zeroizing::new(buf)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let pkcs8 = SecretKey::generate()
                .to_pkcs8_der()
                .context("cannot encode generated NetherNet operator key")?;
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent).with_context(|| {
                    format!(
                        "cannot create directory for NetherNet operator key {}",
                        path.display()
                    )
                })?;
            }
            #[cfg(unix)]
            {
                use std::io::Write as _;
                use std::os::unix::fs::OpenOptionsExt as _;
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(path)
                    .with_context(|| {
                        format!("cannot write NetherNet operator key {}", path.display())
                    })?;
                file.write_all(pkcs8.as_bytes()).with_context(|| {
                    format!("cannot write NetherNet operator key {}", path.display())
                })?;
            }
            #[cfg(not(unix))]
            {
                std::fs::write(path, pkcs8.as_bytes()).with_context(|| {
                    format!("cannot write NetherNet operator key {}", path.display())
                })?;
            }
            tracing::info!(path = %path.display(), "generated NetherNet operator key");
            Zeroizing::new(pkcs8.as_bytes().to_vec())
        }
        Err(e) => {
            return Err(e)
                .with_context(|| format!("cannot open NetherNet operator key {}", path.display()));
        }
    };
    let operator = Operator::from_pkcs8_der(bedrock.operator_domain.clone(), &der)
        .with_context(|| format!("invalid NetherNet operator key in {}", path.display()))?;
    let level = world_dir
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Bedrock level")
        .to_owned();
    let trimmed_ip = bedrock.public_ip.trim();
    let public_ip = if trimmed_ip.is_empty() {
        None
    } else {
        Some(
            trimmed_ip
                .parse::<Ipv4Addr>()
                .with_context(|| format!("invalid bedrock.public_ip `{trimmed_ip}`"))?,
        )
    };
    Ok(StandardOptions {
        operator,
        level,
        public_ip,
    })
}

fn read_key(dir: &Path, name: &str) -> Result<Zeroizing<Vec<u8>>> {
    // Basenames only. The prefix also excludes Windows reserved device aliases.
    ensure!(
        name.starts_with("key-")
            && name.ends_with(".der")
            && name.len() <= 128
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)),
        "expected a key-*.der basename inside nethernet-keys"
    );
    let file = private_open(&dir.join(name), false)?;
    const LIMIT: usize = 16384;
    let mut bytes = Zeroizing::new(Vec::with_capacity(LIMIT + 1));
    file.take((LIMIT + 1) as u64).read_to_end(&mut bytes)?;
    ensure!((1..=LIMIT).contains(&bytes.len()), "invalid key file size");
    Ok(bytes)
}

#[cfg(unix)]
fn private_open(path: &Path, directory: bool) -> Result<File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    // SAFETY: geteuid has no arguments or preconditions.
    ensure!(
        meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0,
        "expected owner-only permissions for current user"
    );
    ensure!(
        if directory {
            meta.is_dir()
        } else {
            meta.is_file() && meta.nlink() == 1
        },
        "expected a private directory or regular key file"
    );
    Ok(file)
}

#[cfg(windows)]
fn private_open(path: &Path, directory: bool) -> Result<File> {
    use std::os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    };
    use std::ptr::{addr_of, null_mut};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LocalFree},
        Security::{
            Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
            *,
        },
        Storage::FileSystem::*,
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    let cwd = std::env::current_dir()?;
    let mut root: Vec<u16> = cwd.as_os_str().encode_wide().take(3).collect();
    root.push(0);
    // SAFETY: root is a NUL-terminated UTF-16 drive root.
    ensure!(
        root.len() == 4 && root[1] == b':' as u16 && unsafe { GetDriveTypeW(root.as_ptr()) } == 3,
        "nethernet-keys must be on a local fixed drive"
    );
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && if directory {
                meta.is_dir()
            } else {
                meta.is_file()
            },
        "expected a non-reparse directory or regular key file"
    );
    // SAFETY: use the actual open handle, not a second path lookup. The queried token
    // data is pointer-aligned and all SIDs remain backed by live storage through
    // comparison. Only ordinary allowed ACEs have their SidStart inspected.
    let private = unsafe {
        let mut token = null_mut();
        ensure!(
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) != 0,
            "cannot inspect current process identity"
        );
        let mut user = [0usize; 128];
        let mut len = 0;
        let ok = GetTokenInformation(
            token,
            TokenUser,
            user.as_mut_ptr().cast(),
            size_of_val(&user) as u32,
            &mut len,
        );
        CloseHandle(token);
        ensure!(ok != 0, "cannot read current process identity");
        let current = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let (mut owner, mut acl, mut descriptor) = (null_mut(), null_mut(), null_mut());
        ensure!(
            GetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                &mut acl,
                null_mut(),
                &mut descriptor
            ) == 0,
            "cannot inspect key permissions"
        );
        let ok = !owner.is_null()
            && EqualSid(current, owner) != 0
            && !acl.is_null()
            && (0..(*acl).AceCount).all(|index| {
                let mut ace = null_mut();
                if GetAce(acl, index.into(), &mut ace) == 0 {
                    return false;
                }
                match (*ace.cast::<ACE_HEADER>()).AceType {
                    1 => true, // ACCESS_DENIED_ACE_TYPE
                    0 => {
                        // ACCESS_ALLOWED_ACE_TYPE
                        let sid = addr_of!((*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart)
                            .cast_mut()
                            .cast();
                        EqualSid(sid, current) != 0
                            || IsWellKnownSid(sid, WinLocalSystemSid) != 0
                            || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
                    }
                    _ => false,
                }
            });
        LocalFree(descriptor);
        ok
    };
    ensure!(
        private,
        "expected current owner and a private DACL (user, SYSTEM and Administrators only)"
    );
    Ok(file)
}

#[cfg(not(any(unix, windows)))]
fn private_open(_: &Path, _: bool) -> Result<File> {
    anyhow::bail!("nethernet: private file checks unsupported on this platform")
}
