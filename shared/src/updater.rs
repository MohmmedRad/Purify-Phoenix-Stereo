use core::ffi::c_void;
use std::path::Path;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const GITHUB_OWNER: &str = "MohmmedRad";
pub const GITHUB_REPO: &str = "Purify-Phoenix-Stereo";
pub const GITHUB_REPO_URL: &str = "https://github.com/MohmmedRad/Purify-Phoenix-Stereo";
pub const GITHUB_RELEASES_URL: &str = "https://github.com/MohmmedRad/Purify-Phoenix-Stereo/releases/latest";
pub const RELEASE_ASSET: &str = "Purify-win64.zip";
pub const VERSION_FILE: &str = "version.txt";

const API_HEADERS: &str = "Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n";
const MAX_JSON: usize = 256 * 1024;
const MAX_DOWNLOAD: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateImportance {
    Critical,
    Recommended,
    Hotfix,
}

impl UpdateImportance {
    pub fn label(self) -> &'static str {
        match self {
            Self::Critical => "CRITICAL",
            Self::Recommended => "RECOMMENDED",
            Self::Hotfix => "HOTFIX",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub release_url: String,
    pub message: Option<String>,
    pub importance: UpdateImportance,
    pub installed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateCheckResult {
    UpToDate,
    UpdateAvailable(UpdateInfo),
    NoReleaseYet,
    Error(String),
}

pub fn format_tag(v: &str) -> String {
    let trimmed = v.trim();
    if trimmed.starts_with('v') || trimmed.starts_with('V') {
        format!("v{}", &trimmed[1..])
    } else {
        format!("v{trimmed}")
    }
}

pub fn parse_semver(s: &str) -> Option<(u32, u32, u32)> {
    let clean = s.trim().trim_start_matches(['v', 'V']);
    let core = clean.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts
        .next()
        .map(|p| p.parse::<u32>().ok())
        .unwrap_or(Some(0))?;
    let patch = parts
        .next()
        .map(|p| p.parse::<u32>().ok())
        .unwrap_or(Some(0))?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => false,
    }
}

fn extract_json_string(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let mut search_from = 0usize;
    while let Some(rel) = json[search_from..].find(&needle) {
        let after_key = search_from + rel + needle.len();
        let rest = json[after_key..].trim_start();
        if let Some(after_colon) = rest.strip_prefix(':') {
            let val_part = after_colon.trim_start();
            if let Some(after_quote) = val_part.strip_prefix('"') {
                let mut out = String::new();
                let mut chars = after_quote.chars();
                while let Some(ch) = chars.next() {
                    match ch {
                        '"' => return Some(out),
                        '\\' => {
                            if let Some(esc) = chars.next() {
                                match esc {
                                    '"' => out.push('"'),
                                    '\\' => out.push('\\'),
                                    '/' => out.push('/'),
                                    'n' => out.push('\n'),
                                    'r' => out.push('\r'),
                                    't' => out.push('\t'),
                                    other => out.push(other),
                                }
                            }
                        }
                        other => out.push(other),
                    }
                }
            }
        }
        search_from = after_key;
    }
    None
}

pub fn extract_release_message(body: &str) -> Option<String> {
    let bytes = body.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            let is_image = i > 0 && bytes[i - 1] == b'!';
            if let Some(rel_close) = body[i + 1..].find(']') {
                let close = i + 1 + rel_close;
                let next_byte = bytes.get(close + 1).copied();
                let is_md_link = matches!(next_byte, Some(b'(') | Some(b'['));
                let inner = &body[i + 1..close];
                let nested = inner.contains('[');
                let trimmed = inner.trim();
                let is_checkbox = trimmed.is_empty()
                    || trimmed.eq_ignore_ascii_case("x")
                    || trimmed == "-";

                if !is_image && !is_md_link && !nested && !is_checkbox {
                    let collapsed: String =
                        trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
                    if collapsed.chars().count() >= 2 {
                        let clipped = if collapsed.chars().count() > 120 {
                            let mut s: String = collapsed.chars().take(117).collect();
                            s.push_str("...");
                            s
                        } else {
                            collapsed
                        };
                        return Some(clipped);
                    }
                }
                i = close + 1;
                continue;
            }
        }
        i += 1;
    }
    None
}

pub fn extract_release_importance(body: &str) -> UpdateImportance {
    let bytes = body.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            if let Some(rel_close) = body[i + 1..].find('}') {
                let close = i + 1 + rel_close;
                let raw = body[i + 1..close].trim().to_ascii_lowercase();
                let token = raw
                    .strip_prefix("importance:")
                    .or_else(|| raw.strip_prefix("level:"))
                    .unwrap_or(&raw)
                    .trim();
                match token {
                    "critical" | "required" | "mandatory" => return UpdateImportance::Critical,
                    "recommended" | "recommanded" => return UpdateImportance::Recommended,
                    "hotfix" | "silent" | "minor" => return UpdateImportance::Hotfix,
                    _ => {}
                }
                i = close + 1;
                continue;
            }
        }
        i += 1;
    }
    UpdateImportance::Recommended
}

pub fn parse_github_release_json(
    json: &str,
) -> Option<(String, String, Option<String>, UpdateImportance)> {
    let tag = extract_json_string(json, "tag_name")?;
    if tag.trim().is_empty() {
        return None;
    }
    let url = extract_json_string(json, "html_url")
        .filter(|u| u.starts_with("https://github.com/"))
        .unwrap_or_else(|| GITHUB_RELEASES_URL.to_string());
    let body = extract_json_string(json, "body");
    let message = body.as_deref().and_then(extract_release_message);
    let importance = body
        .as_deref()
        .map(extract_release_importance)
        .unwrap_or(UpdateImportance::Recommended);
    Some((tag, url, message, importance))
}

pub fn parse_tag_from_redirect_url(url: &str) -> Option<String> {
    let idx = url.find("/releases/tag/")?;
    let tail = &url[idx + "/releases/tag/".len()..];
    let tag = tail.split(['?', '#', '/']).next()?.trim();
    if tag.is_empty() {
        None
    } else {
        Some(tag.to_string())
    }
}

#[cfg(windows)]
mod winhttp {
    use super::c_void;

    pub type HINTERNET = *mut c_void;
    pub type BOOL = i32;
    pub type DWORD = u32;
    pub type WORD = u16;

    pub const FALSE: BOOL = 0;
    pub const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: DWORD = 4;
    pub const WINHTTP_ACCESS_TYPE_DEFAULT_PROXY: DWORD = 0;
    pub const INTERNET_DEFAULT_HTTPS_PORT: WORD = 443;
    pub const WINHTTP_FLAG_SECURE: DWORD = 0x0080_0000;

    pub const WINHTTP_QUERY_STATUS_CODE: DWORD = 19;
    pub const WINHTTP_QUERY_LOCATION: DWORD = 33;
    pub const WINHTTP_QUERY_FLAG_NUMBER: DWORD = 0x2000_0000;

    pub const WINHTTP_OPTION_DISABLE_FEATURE: DWORD = 63;
    pub const WINHTTP_DISABLE_REDIRECTS: DWORD = 0x0000_0002;

    #[link(name = "winhttp")]
    unsafe extern "system" {
        pub fn WinHttpOpen(
            pszAgentW: *const u16,
            dwAccessType: DWORD,
            pszProxyW: *const u16,
            pszProxyBypassW: *const u16,
            dwFlags: DWORD,
        ) -> HINTERNET;
        pub fn WinHttpSetTimeouts(
            hInternet: HINTERNET,
            nResolveTimeout: i32,
            nConnectTimeout: i32,
            nSendTimeout: i32,
            nReceiveTimeout: i32,
        ) -> BOOL;
        pub fn WinHttpConnect(
            hSession: HINTERNET,
            pswzServerName: *const u16,
            nServerPort: WORD,
            dwReserved: DWORD,
        ) -> HINTERNET;
        pub fn WinHttpOpenRequest(
            hConnect: HINTERNET,
            pwszVerb: *const u16,
            pwszObjectName: *const u16,
            pwszVersion: *const u16,
            pwszReferrer: *const u16,
            ppwszAcceptTypes: *const *const u16,
            dwFlags: DWORD,
        ) -> HINTERNET;
        pub fn WinHttpSetOption(
            hInternet: HINTERNET,
            dwOption: DWORD,
            lpBuffer: *const c_void,
            dwBufferLength: DWORD,
        ) -> BOOL;
        pub fn WinHttpSendRequest(
            hRequest: HINTERNET,
            lpszHeaders: *const u16,
            dwHeadersLength: DWORD,
            lpOptional: *mut c_void,
            dwOptionalLength: DWORD,
            dwTotalLength: DWORD,
            dwContext: usize,
        ) -> BOOL;
        pub fn WinHttpReceiveResponse(hRequest: HINTERNET, lpReserved: *mut c_void) -> BOOL;
        pub fn WinHttpQueryHeaders(
            hRequest: HINTERNET,
            dwInfoLevel: DWORD,
            pwszName: *const u16,
            lpBuffer: *mut c_void,
            lpdwBufferLength: *mut DWORD,
            lpdwIndex: *mut DWORD,
        ) -> BOOL;
        pub fn WinHttpQueryDataAvailable(
            hRequest: HINTERNET,
            lpdwNumberOfBytesAvailable: *mut DWORD,
        ) -> BOOL;
        pub fn WinHttpReadData(
            hRequest: HINTERNET,
            lpBuffer: *mut c_void,
            dwNumberOfBytesToRead: DWORD,
            lpdwNumberOfBytesRead: *mut DWORD,
        ) -> BOOL;
        pub fn WinHttpCloseHandle(hInternet: HINTERNET) -> BOOL;
    }
}

#[cfg(windows)]
fn wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

#[cfg(windows)]
struct HttpResponse {
    status: u32,
    location: Option<String>,
    body: Vec<u8>,
}

#[cfg(windows)]
fn https_get(
    host: &str,
    path: &str,
    extra_headers: Option<&str>,
    follow_redirects: bool,
    max_body: usize,
) -> Result<HttpResponse, String> {
    use winhttp::*;

    let agent = wide_z(&format!("Purify/{APP_VERSION}"));
    let mut session = unsafe {
        WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            core::ptr::null(),
            core::ptr::null(),
            0,
        )
    };
    if session.is_null() {
        session = unsafe {
            WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                core::ptr::null(),
                core::ptr::null(),
                0,
            )
        };
    }
    if session.is_null() {
        return Err("WinHttpOpen failed".to_string());
    }

    unsafe {
        WinHttpSetTimeouts(session, 4000, 5000, 5000, 6000);
    }

    let host_w = wide_z(host);
    let conn = unsafe { WinHttpConnect(session, host_w.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0) };
    if conn.is_null() {
        unsafe { WinHttpCloseHandle(session) };
        return Err(format!("WinHttpConnect({host}) failed"));
    }

    let verb = wide_z("GET");
    let path_w = wide_z(path);
    let req = unsafe {
        WinHttpOpenRequest(
            conn,
            verb.as_ptr(),
            path_w.as_ptr(),
            core::ptr::null(),
            core::ptr::null(),
            core::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    };
    if req.is_null() {
        unsafe {
            WinHttpCloseHandle(conn);
            WinHttpCloseHandle(session);
        }
        return Err("WinHttpOpenRequest failed".to_string());
    }

    if !follow_redirects {
        let flag = WINHTTP_DISABLE_REDIRECTS;
        unsafe {
            WinHttpSetOption(
                req,
                WINHTTP_OPTION_DISABLE_FEATURE,
                (&flag as *const DWORD) as *const c_void,
                core::mem::size_of::<DWORD>() as DWORD,
            );
        }
    }

    let hdr_w = extra_headers.map(wide_z);
    let (hdr_ptr, hdr_len) = match &hdr_w {
        Some(v) => (v.as_ptr(), (v.len() - 1) as DWORD),
        None => (core::ptr::null(), 0),
    };

    let sent = unsafe {
        WinHttpSendRequest(
            req,
            hdr_ptr,
            hdr_len,
            core::ptr::null_mut(),
            0,
            0,
            0,
        )
    };
    if sent == FALSE {
        unsafe {
            WinHttpCloseHandle(req);
            WinHttpCloseHandle(conn);
            WinHttpCloseHandle(session);
        }
        return Err("WinHttpSendRequest failed (offline or blocked)".to_string());
    }

    if unsafe { WinHttpReceiveResponse(req, core::ptr::null_mut()) } == FALSE {
        unsafe {
            WinHttpCloseHandle(req);
            WinHttpCloseHandle(conn);
            WinHttpCloseHandle(session);
        }
        return Err("WinHttpReceiveResponse failed".to_string());
    }

    let mut status: DWORD = 0;
    let mut status_len = core::mem::size_of::<DWORD>() as DWORD;
    unsafe {
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            core::ptr::null(),
            (&mut status as *mut DWORD) as *mut c_void,
            &mut status_len,
            core::ptr::null_mut(),
        );
    }

    let mut loc_buf = [0u16; 512];
    let mut loc_bytes = (loc_buf.len() * 2) as DWORD;
    let loc_ok = unsafe {
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_LOCATION,
            core::ptr::null(),
            loc_buf.as_mut_ptr() as *mut c_void,
            &mut loc_bytes,
            core::ptr::null_mut(),
        )
    };
    let location = if loc_ok != FALSE && loc_bytes > 0 {
        let chars = (loc_bytes as usize) / 2;
        let s = String::from_utf16_lossy(&loc_buf[..chars.min(loc_buf.len())]);
        Some(s.trim_end_matches('\0').to_string())
    } else {
        None
    };

    let mut body_bytes = Vec::new();
    if max_body > 0 {
        while body_bytes.len() < max_body {
            let mut avail: DWORD = 0;
            if unsafe { WinHttpQueryDataAvailable(req, &mut avail) } == FALSE || avail == 0 {
                break;
            }
            let to_read = (avail as usize).min(16 * 1024);
            let mut chunk = vec![0u8; to_read];
            let mut read_n: DWORD = 0;
            if unsafe {
                WinHttpReadData(
                    req,
                    chunk.as_mut_ptr() as *mut c_void,
                    to_read as DWORD,
                    &mut read_n,
                )
            } == FALSE
                || read_n == 0
            {
                break;
            }
            body_bytes.extend_from_slice(&chunk[..read_n as usize]);
        }
    }

    unsafe {
        WinHttpCloseHandle(req);
        WinHttpCloseHandle(conn);
        WinHttpCloseHandle(session);
    }

    Ok(HttpResponse {
        status,
        location,
        body: body_bytes,
    })
}

#[cfg(windows)]
pub fn check_for_update_against(current: &str) -> UpdateCheckResult {
    let api_path = format!("/repos/{GITHUB_OWNER}/{GITHUB_REPO}/releases/latest");

    let (tag, url, message, importance) =
        match https_get("api.github.com", &api_path, Some(API_HEADERS), true, MAX_JSON) {
            Ok(resp) if resp.status == 200 => match parse_github_release_json(&String::from_utf8_lossy(&resp.body)) {
                Some(quad) => quad,
                None => return UpdateCheckResult::Error("unexpected GitHub release JSON".to_string()),
            },
            Ok(resp) if resp.status == 404 => return UpdateCheckResult::NoReleaseYet,
            Ok(_) | Err(_) => {
                let web_path = format!("/{GITHUB_OWNER}/{GITHUB_REPO}/releases/latest");
                match https_get("github.com", &web_path, None, false, 0) {
                    Ok(resp) if (300..400).contains(&resp.status) => {
                        if let Some(loc) = resp.location {
                            if let Some(tag) = parse_tag_from_redirect_url(&loc) {
                                (tag, loc, None, UpdateImportance::Recommended)
                            } else {
                                return UpdateCheckResult::NoReleaseYet;
                            }
                        } else {
                            return UpdateCheckResult::NoReleaseYet;
                        }
                    }
                    Ok(resp) if resp.status == 404 => return UpdateCheckResult::NoReleaseYet,
                    Ok(resp) => {
                        return UpdateCheckResult::Error(format!(
                            "GitHub returned HTTP {}",
                            resp.status
                        ))
                    }
                    Err(e) => return UpdateCheckResult::Error(e),
                }
            }
        };

    if is_newer_version(current, &tag) {
        UpdateCheckResult::UpdateAvailable(UpdateInfo {
            current_version: format_tag(current),
            latest_version: format_tag(&tag),
            release_url: url,
            message,
            importance,
            installed: false,
        })
    } else {
        UpdateCheckResult::UpToDate
    }
}

pub fn installed_newer(dir: &Path, current: &str) -> Option<String> {
    let tag = std::fs::read_to_string(dir.join(VERSION_FILE)).ok()?;
    is_newer_version(current, tag.trim()).then(|| format_tag(tag.trim()))
}

fn release_asset_digest(json: &str) -> Option<String> {
    let at = json.find(&format!("\"{RELEASE_ASSET}\""))?;
    let digest = extract_json_string(&json[at..], "digest")?;
    let hex = digest.strip_prefix("sha256:")?.to_ascii_lowercase();
    (hex.len() == 64).then_some(hex)
}

#[cfg(windows)]
pub fn download_newer_release(current: &str) -> Result<Option<(String, Vec<u8>)>, String> {
    let api_path = format!("/repos/{GITHUB_OWNER}/{GITHUB_REPO}/releases/latest");
    let resp = https_get("api.github.com", &api_path, Some(API_HEADERS), true, MAX_JSON)?;
    if resp.status != 200 {
        return Err(format!("GitHub returned HTTP {}", resp.status));
    }
    let json = String::from_utf8_lossy(&resp.body);
    let (tag, ..) = parse_github_release_json(&json).ok_or("unexpected GitHub release JSON")?;
    let tag = format_tag(&tag);
    if !is_newer_version(current, &tag) {
        return Ok(None);
    }
    if !tag.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')) {
        return Err(format!("unexpected release name {tag}"));
    }
    let digest = release_asset_digest(&json).ok_or("the release has no checksum")?;
    let path = format!("/{GITHUB_OWNER}/{GITHUB_REPO}/releases/download/{tag}/{RELEASE_ASSET}");
    let file = https_get("github.com", &path, None, true, MAX_DOWNLOAD)?;
    if file.status != 200 {
        return Err(format!("the download returned HTTP {}", file.status));
    }
    if sha256_hex(&file.body) != digest {
        return Err("the download does not match its checksum".to_string());
    }
    Ok(Some((tag, file.body)))
}

fn sha256_hex(data: &[u8]) -> String {
    const PRIMES: [u32; 64] = {
        let mut primes = [0u32; 64];
        let (mut n, mut found) = (2u32, 0);
        while found < 64 {
            let (mut d, mut prime) = (2, true);
            while d * d <= n {
                if n % d == 0 {
                    prime = false;
                }
                d += 1;
            }
            if prime {
                primes[found] = n;
                found += 1;
            }
            n += 1;
        }
        primes
    };
    const fn root_bits(n: u32, power: u32) -> u32 {
        let (mut low, mut high) = (0u128, 1u128 << 37);
        let target = (n as u128) << (32 * power);
        while high - low > 1 {
            let mid = (low + high) / 2;
            let value = if power == 2 { mid * mid } else { mid * mid * mid };
            if value <= target {
                low = mid;
            } else {
                high = mid;
            }
        }
        low as u32
    }
    let k = PRIMES.map(|p| root_bits(p, 3));
    let mut h: [u32; 8] = core::array::from_fn(|i| root_bits(PRIMES[i], 2));

    let mut message = data.to_vec();
    message.push(0x80);
    message.resize((message.len() + 8).next_multiple_of(64) - 8, 0);
    message.extend((data.len() as u64 * 8).to_be_bytes());
    for block in message.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (slot, b) in w.iter_mut().zip(block.chunks_exact(4)) {
            *slot = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        }
        for i in 16..64 {
            let (a, b) = (w[i - 15], w[i - 2]);
            let s0 = a.rotate_right(7) ^ a.rotate_right(18) ^ (a >> 3);
            let s1 = b.rotate_right(17) ^ b.rotate_right(19) ^ (b >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let choice = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7]
                .wrapping_add(s1)
                .wrapping_add(choice)
                .wrapping_add(k[i])
                .wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let majority = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            v.copy_within(0..7, 1);
            v[4] = v[4].wrapping_add(t1);
            v[0] = t1.wrapping_add(s0).wrapping_add(majority);
        }
        for (a, b) in h.iter_mut().zip(v) {
            *a = a.wrapping_add(b);
        }
    }
    h.iter().map(|v| format!("{v:08x}")).collect()
}

#[cfg(windows)]
pub fn check_for_update() -> UpdateCheckResult {
    check_for_update_against(APP_VERSION)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_the_standard_values() {
        assert_eq!(sha256_hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(sha256_hex(&[b'a'; 119]), "31eba51c313a5c08226adf18d4a359cfdfd8d2e816b13f4af952f7ea6584dcfb");
    }

    #[test]
    fn finds_the_checksum_of_the_ready_build() {
        let digest = "ab".repeat(32);
        let json = format!(
            r#"{{"assets":[{{"name":"Purify-source.zip","digest":"sha256:00"}},{{"name":"Purify-win64.zip","size":1,"digest":"sha256:{digest}"}}]}}"#
        );
        assert_eq!(release_asset_digest(&json), Some(digest));
        assert_eq!(release_asset_digest(r#"{"name":"Purify-win64.zip","digest":null}"#), None);
    }

    #[test]
    fn semver_comparison() {
        assert!(is_newer_version("1.0.0", "v1.0.1"));
        assert!(is_newer_version("v1.0.0", "1.1.0"));
        assert!(is_newer_version("1.2.9", "v1.10.0"));
        assert!(is_newer_version("1.0.0", "v2.0.0-beta.1"));
        assert!(!is_newer_version("1.0.0", "v1.0.0"));
        assert!(!is_newer_version("v1.2.0", "v1.1.9"));
        assert!(!is_newer_version("1.0.0", "not-a-version"));
    }

    #[test]
    fn github_json_parsing() {
        let sample = r#"{
            "url": "https://api.github.com/repos/MohmmedRad/Purify-Phoenix-Stereo/releases/123",
            "html_url": "https://github.com/MohmmedRad/Purify-Phoenix-Stereo/releases/tag/v1.2.0",
            "tag_name": "v1.2.0",
            "name": "Purify stereo v1.2.0",
            "body": "{critical}\r\n[Discord Phoenix 2.0 + smoother audio boost!]\r\n\r\n- [x] Fixed Canary\r\n- See [docs](https://github.com/MohmmedRad/Purify-Phoenix-Stereo)"
        }"#;
        let (tag, url, msg, importance) = parse_github_release_json(sample).unwrap();
        assert_eq!(tag, "v1.2.0");
        assert_eq!(
            url,
            "https://github.com/MohmmedRad/Purify-Phoenix-Stereo/releases/tag/v1.2.0"
        );
        assert_eq!(
            msg.as_deref(),
            Some("Discord Phoenix 2.0 + smoother audio boost!")
        );
        assert_eq!(importance, UpdateImportance::Critical);
    }

    #[test]
    fn release_importance_levels() {
        assert_eq!(
            extract_release_importance("{critical}\n[Must update]"),
            UpdateImportance::Critical
        );
        assert_eq!(
            extract_release_importance("{CRITICAL}"),
            UpdateImportance::Critical
        );
        assert_eq!(
            extract_release_importance("{recommended} [Perf boost]"),
            UpdateImportance::Recommended
        );
        assert_eq!(
            extract_release_importance("{Recommanded} [Typo tolerant]"),
            UpdateImportance::Recommended
        );
        assert_eq!(
            extract_release_importance("{hotfix} [Small tweak]"),
            UpdateImportance::Hotfix
        );
        assert_eq!(
            extract_release_importance("{level:hotfix}"),
            UpdateImportance::Hotfix
        );
        assert_eq!(
            extract_release_importance("No tag specified in release notes"),
            UpdateImportance::Recommended
        );
    }

    #[test]
    fn release_message_pattern_filtering() {
        let body = "- [x] Done\n- [ ] Todo\nSee [website](https://example.com) and ![img](a.png)\n[Lock-free audio & Phoenix 2.0 support]";
        assert_eq!(
            extract_release_message(body).as_deref(),
            Some("Lock-free audio & Phoenix 2.0 support")
        );

        let plain = "Just normal release notes with [a link](https://example.com) and [x] task.";
        assert_eq!(extract_release_message(plain), None);

        let long = format!("[{}]", "A".repeat(150));
        let extracted = extract_release_message(&long).unwrap();
        assert_eq!(extracted.len(), 120);
        assert!(extracted.ends_with("..."));
    }

    #[test]
    fn redirect_url_parsing() {
        let loc = "https://github.com/MohmmedRad/Purify-Phoenix-Stereo/releases/tag/v1.3.4";
        assert_eq!(parse_tag_from_redirect_url(loc).as_deref(), Some("v1.3.4"));
        assert_eq!(
            parse_tag_from_redirect_url("https://github.com/MohmmedRad/Purify-Phoenix-Stereo/releases"),
            None
        );
    }
}
