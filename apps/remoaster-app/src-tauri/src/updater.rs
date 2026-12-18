use std::ffi::c_void;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const GITHUB_OWNER: &str = "Aetik-yue";
pub const GITHUB_REPO: &str = "remoaster";
pub const RELEASES_PAGE_URL: &str = "https://github.com/Aetik-yue/remoaster/releases";
const LATEST_API_URL: &str = "https://api.github.com/repos/Aetik-yue/remoaster/releases/latest";
const LATEST_WEB_URL: &str = "https://github.com/Aetik-yue/remoaster/releases/latest";

const INTERNET_OPEN_TYPE_PRECONFIG: u32 = 0;
const INTERNET_FLAG_RELOAD: u32 = 0x8000_0000;
const INTERNET_FLAG_NO_CACHE_WRITE: u32 = 0x0400_0000;
const INTERNET_FLAG_SECURE: u32 = 0x0080_0000;
const INTERNET_FLAG_NO_UI: u32 = 0x0000_0200;
const INTERNET_OPTION_CONNECT_TIMEOUT: u32 = 2;
const INTERNET_OPTION_RECEIVE_TIMEOUT: u32 = 6;
const INTERNET_OPTION_URL: u32 = 34;
const HTTP_QUERY_CONTENT_LENGTH: u32 = 5;
const HTTP_QUERY_STATUS_CODE: u32 = 19;
const HTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;

#[link(name = "wininet")]
unsafe extern "system" {
    fn InternetOpenW(
        lpsz_agent: *const u16,
        dw_access_type: u32,
        lpsz_proxy: *const u16,
        lpsz_proxy_bypass: *const u16,
        dw_flags: u32,
    ) -> *mut c_void;

    fn InternetOpenUrlW(
        h_internet: *mut c_void,
        lpsz_url: *const u16,
        lpsz_headers: *const u16,
        dw_headers_length: u32,
        dw_flags: u32,
        dw_context: usize,
    ) -> *mut c_void;

    fn InternetSetOptionW(
        h_internet: *mut c_void,
        dw_option: u32,
        lp_buffer: *const c_void,
        dw_buffer_length: u32,
    ) -> i32;

    fn InternetQueryOptionW(
        h_internet: *mut c_void,
        dw_option: u32,
        lp_buffer: *mut c_void,
        lpdw_buffer_length: *mut u32,
    ) -> i32;

    fn HttpQueryInfoW(
        h_request: *mut c_void,
        dw_info_level: u32,
        lp_buffer: *mut c_void,
        lpdw_buffer_length: *mut u32,
        lpdw_index: *mut u32,
    ) -> i32;

    fn InternetReadFile(
        h_file: *mut c_void,
        lp_buffer: *mut c_void,
        dw_number_of_bytes_to_read: u32,
        lpdw_number_of_bytes_read: *mut u32,
    ) -> i32;

    fn InternetCloseHandle(h_internet: *mut c_void) -> i32;
}

struct InetHandle(*mut c_void);

impl InetHandle {
    fn new(raw: *mut c_void) -> Option<Self> {
        if raw.is_null() {
            None
        } else {
            Some(Self(raw))
        }
    }

    fn as_ptr(&self) -> *mut c_void {
        self.0
    }
}

impl Drop for InetHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                InternetCloseHandle(self.0);
            }
        }
    }
}

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn query_http_u32(req: &InetHandle, info_level: u32) -> Option<u32> {
    let mut val: u32 = 0;
    let mut len: u32 = std::mem::size_of::<u32>() as u32;
    let mut idx: u32 = 0;
    let ok = unsafe {
        HttpQueryInfoW(
            req.as_ptr(),
            info_level | HTTP_QUERY_FLAG_NUMBER,
            &mut val as *mut u32 as *mut c_void,
            &mut len,
            &mut idx,
        )
    };
    if ok != 0 { Some(val) } else { None }
}

fn query_final_url(req: &InetHandle) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    let mut byte_len = (buf.len() * 2) as u32;
    let ok = unsafe {
        InternetQueryOptionW(
            req.as_ptr(),
            INTERNET_OPTION_URL,
            buf.as_mut_ptr() as *mut c_void,
            &mut byte_len,
        )
    };
    if ok == 0 {
        return None;
    }
    let u16_len = (byte_len as usize) / 2;
    let trimmed_len = buf[..u16_len.min(buf.len())]
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(u16_len.min(buf.len()));
    Some(String::from_utf16_lossy(&buf[..trimmed_len]))
}

fn open_wininet_session(timeout_ms: u32) -> Result<InetHandle, String> {
    let agent = to_wide_nul(&format!("Remoaster/{}", env!("CARGO_PKG_VERSION")));
    let session = InetHandle::new(unsafe {
        InternetOpenW(
            agent.as_ptr(),
            INTERNET_OPEN_TYPE_PRECONFIG,
            std::ptr::null(),
            std::ptr::null(),
            0,
        )
    })
    .ok_or_else(|| "无法初始化 Windows 网络会话 (WinINet)".to_string())?;

    unsafe {
        let t = timeout_ms;
        InternetSetOptionW(
            session.as_ptr(),
            INTERNET_OPTION_CONNECT_TIMEOUT,
            &t as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        InternetSetOptionW(
            session.as_ptr(),
            INTERNET_OPTION_RECEIVE_TIMEOUT,
            &t as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
    }
    Ok(session)
}

fn open_url(session: &InetHandle, url: &str, headers: &str) -> Result<InetHandle, String> {
    let url_w = to_wide_nul(url);
    let headers_w = to_wide_nul(headers);
    let headers_len = if headers.is_empty() {
        0
    } else {
        (headers_w.len() - 1) as u32
    };
    let flags = INTERNET_FLAG_RELOAD
        | INTERNET_FLAG_NO_CACHE_WRITE
        | INTERNET_FLAG_SECURE
        | INTERNET_FLAG_NO_UI;

    InetHandle::new(unsafe {
        InternetOpenUrlW(
            session.as_ptr(),
            url_w.as_ptr(),
            if headers.is_empty() {
                std::ptr::null()
            } else {
                headers_w.as_ptr()
            },
            headers_len,
            flags,
            0,
        )
    })
    .ok_or_else(|| format!("网络请求失败，无法连接到更新服务器: {url}"))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub tag_name: String,
    pub has_update: bool,
    pub release_name: String,
    pub release_notes: String,
    pub published_at: Option<String>,
    pub release_url: String,
    pub installer_name: Option<String>,
    pub installer_url: Option<String>,
    pub installer_size: Option<u64>,
    pub portable_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateDownloadProgress {
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: Option<f32>,
    pub message: String,
}

#[derive(Debug, Deserialize)]
struct GithubReleaseDto {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GithubAssetDto>,
}

#[derive(Debug, Deserialize)]
struct GithubAssetDto {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

pub fn current_app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => false,
    }
}

pub fn is_allowed_download_url(url: &str) -> bool {
    let trimmed = url.trim();
    if !trimmed.starts_with("https://") {
        return false;
    }
    let expected_prefix = format!(
        "https://github.com/{GITHUB_OWNER}/{GITHUB_REPO}/releases/download/"
    );
    trimmed.starts_with(&expected_prefix)
        || trimmed.starts_with("https://objects.githubusercontent.com/")
        || trimmed.starts_with("https://release-assets.githubusercontent.com/")
}

fn extract_tag_from_release_url(url: &str) -> Option<String> {
    let marker = "/releases/tag/";
    let idx = url.find(marker)?;
    let rest = &url[idx + marker.len()..];
    let tag = rest.split(['?', '#', '/']).next()?.trim();
    if tag.is_empty() {
        None
    } else {
        Some(tag.to_string())
    }
}

fn build_result_from_api_json(current: &str, body: &str) -> Result<UpdateCheckResult, String> {
    let dto: GithubReleaseDto =
        serde_json::from_str(body).map_err(|e| format!("解析 GitHub Release 信息失败: {e}"))?;
    let latest_version = dto
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    let has_update = is_newer_version(current, &dto.tag_name);

    let installer = dto
        .assets
        .iter()
        .find(|a| {
            let low = a.name.to_ascii_lowercase();
            low.ends_with("-setup.exe") || low.ends_with(".msi")
        })
        .or_else(|| {
            dto.assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
        });

    let portable = dto.assets.iter().find(|a| {
        let low = a.name.to_ascii_lowercase();
        low.contains("portable") && low.ends_with(".zip")
    });

    Ok(UpdateCheckResult {
        current_version: current.to_string(),
        latest_version: latest_version.clone(),
        tag_name: dto.tag_name.clone(),
        has_update,
        release_name: dto
            .name
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| format!("Remoaster v{latest_version}")),
        release_notes: dto.body.unwrap_or_default(),
        published_at: dto.published_at,
        release_url: dto
            .html_url
            .unwrap_or_else(|| format!("{RELEASES_PAGE_URL}/tag/{}", dto.tag_name)),
        installer_name: installer.map(|a| a.name.clone()),
        installer_url: installer.map(|a| a.browser_download_url.clone()),
        installer_size: installer.map(|a| a.size),
        portable_url: portable.map(|a| a.browser_download_url.clone()),
    })
}

fn check_via_github_api(session: &InetHandle, current: &str) -> Result<UpdateCheckResult, String> {
    let headers = "Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n";
    let req = open_url(session, LATEST_API_URL, headers)?;
    let status = query_http_u32(&req, HTTP_QUERY_STATUS_CODE).unwrap_or(0);
    if status != 200 {
        return Err(format!("GitHub API 返回状态码 {status}"));
    }

    let mut body = Vec::with_capacity(16 * 1024);
    let mut chunk = [0u8; 8192];
    loop {
        let mut read_bytes = 0u32;
        let ok = unsafe {
            InternetReadFile(
                req.as_ptr(),
                chunk.as_mut_ptr() as *mut c_void,
                chunk.len() as u32,
                &mut read_bytes,
            )
        };
        if ok == 0 {
            return Err("读取 GitHub Release 响应中断".into());
        }
        if read_bytes == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read_bytes as usize]);
        if body.len() > 2 * 1024 * 1024 {
            return Err("更新接口响应过大".into());
        }
    }
    let text = String::from_utf8(body).map_err(|e| format!("响应编码错误: {e}"))?;
    build_result_from_api_json(current, &text)
}

/// Zero-rate-limit fallback using `https://github.com/<owner>/<repo>/releases/latest` redirect.
fn check_via_web_redirect(session: &InetHandle, current: &str) -> Result<UpdateCheckResult, String> {
    let req = open_url(session, LATEST_WEB_URL, "")?;
    let status = query_http_u32(&req, HTTP_QUERY_STATUS_CODE).unwrap_or(0);
    if status != 200 {
        return Err(format!("GitHub Releases 页面返回状态码 {status}"));
    }
    let final_url = query_final_url(&req)
        .ok_or_else(|| "无法读取最新发布页重定向地址".to_string())?;
    let tag_name = extract_tag_from_release_url(&final_url)
        .ok_or_else(|| format!("未从发布页地址解析到版本号: {final_url}"))?;
    let latest_version = tag_name.trim_start_matches(['v', 'V']).to_string();
    let has_update = is_newer_version(current, &tag_name);

    let installer_name = format!("Remoaster_{latest_version}_x64-setup.exe");
    let installer_url = format!(
        "https://github.com/{GITHUB_OWNER}/{GITHUB_REPO}/releases/download/{tag_name}/{installer_name}"
    );
    let portable_url = format!(
        "https://github.com/{GITHUB_OWNER}/{GITHUB_REPO}/releases/download/{tag_name}/Remoaster_{latest_version}_x64-portable.zip"
    );

    Ok(UpdateCheckResult {
        current_version: current.to_string(),
        latest_version: latest_version.clone(),
        tag_name,
        has_update,
        release_name: format!("Remoaster v{latest_version}"),
        release_notes: "通过发布页直连检测到新版本，点击下方按钮即可直接下载并安装。".into(),
        published_at: None,
        release_url: final_url,
        installer_name: Some(installer_name),
        installer_url: Some(installer_url),
        installer_size: None,
        portable_url: Some(portable_url),
    })
}

pub fn check_for_updates_blocking() -> Result<UpdateCheckResult, String> {
    let current = current_app_version();
    let session = open_wininet_session(10_000)?;
    match check_via_github_api(&session, current) {
        Ok(res) => Ok(res),
        Err(api_err) => check_via_web_redirect(&session, current).map_err(|web_err| {
            format!("检查更新失败（请检查网络连接或代理设置）：API: {api_err}；兜底: {web_err}")
        }),
    }
}

pub fn download_installer_blocking<F>(
    download_url: &str,
    dest_dir: &Path,
    file_name: &str,
    expected_size: Option<u64>,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(UpdateDownloadProgress),
{
    if !is_allowed_download_url(download_url) {
        return Err("拒绝下载非官方 GitHub Release 来源的安装包".into());
    }

    let safe_name: String = file_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect();
    if safe_name.is_empty() || !safe_name.to_ascii_lowercase().ends_with(".exe") {
        return Err("无效的安装包文件名".into());
    }

    std::fs::create_dir_all(dest_dir).map_err(|e| format!("创建更新缓存目录失败: {e}"))?;
    let final_path = dest_dir.join(&safe_name);
    let part_path = dest_dir.join(format!("{safe_name}.part"));
    let _ = std::fs::remove_file(&part_path);

    on_progress(UpdateDownloadProgress {
        stage: "connecting".into(),
        downloaded_bytes: 0,
        total_bytes: expected_size,
        percent: Some(0.0),
        message: "正在连接 GitHub 下载服务器...".into(),
    });

    let session = open_wininet_session(30_000)?;
    let req = open_url(&session, download_url, "Accept: application/octet-stream\r\n")?;
    let status = query_http_u32(&req, HTTP_QUERY_STATUS_CODE).unwrap_or(0);
    if status != 200 {
        return Err(format!("下载安装包失败，服务器返回 HTTP {status}"));
    }

    let header_len = query_http_u32(&req, HTTP_QUERY_CONTENT_LENGTH).map(u64::from);
    let total_bytes = header_len.or(expected_size).filter(|&n| n > 0);

    let mut file = File::create(&part_path).map_err(|e| format!("创建临时安装包失败: {e}"))?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut downloaded: u64 = 0;
    let mut first_two = [0u8; 2];
    let mut first_filled = 0usize;
    let mut last_emit_bytes: u64 = 0;

    loop {
        let mut read_bytes = 0u32;
        let ok = unsafe {
            InternetReadFile(
                req.as_ptr(),
                buf.as_mut_ptr() as *mut c_void,
                buf.len() as u32,
                &mut read_bytes,
            )
        };
        if ok == 0 {
            drop(file);
            let _ = std::fs::remove_file(&part_path);
            return Err("下载过程连接中断，请重试".into());
        }
        if read_bytes == 0 {
            break;
        }
        let n = read_bytes as usize;
        if first_filled < 2 {
            let take = (2 - first_filled).min(n);
            first_two[first_filled..first_filled + take].copy_from_slice(&buf[..take]);
            first_filled += take;
        }
        file.write_all(&buf[..n])
            .map_err(|e| format!("写入临时安装包失败: {e}"))?;
        downloaded += n as u64;

        if downloaded.saturating_sub(last_emit_bytes) >= 64 * 1024
            || total_bytes.is_some_and(|t| downloaded >= t)
        {
            last_emit_bytes = downloaded;
            let percent = total_bytes.map(|t| ((downloaded as f32 / t as f32) * 100.0).min(100.0));
            on_progress(UpdateDownloadProgress {
                stage: "downloading".into(),
                downloaded_bytes: downloaded,
                total_bytes,
                percent,
                message: "正在下载新版安装包...".into(),
            });
        }
    }

    file.flush()
        .map_err(|e| format!("刷新安装包文件缓冲失败: {e}"))?;
    drop(file);

    if downloaded < 100 * 1024 || first_two != *b"MZ" {
        let _ = std::fs::remove_file(&part_path);
        return Err("下载的文件不是有效的 Windows 安装程序，可能被网络劫持或拦截".into());
    }
    if let Some(exp) = expected_size
        && exp > 0
        && downloaded != exp
    {
        let _ = std::fs::remove_file(&part_path);
        return Err(format!(
            "安装包大小校验不匹配（预期 {exp} 字节，实际 {downloaded} 字节），请重试"
        ));
    }

    let _ = std::fs::remove_file(&final_path);
    std::fs::rename(&part_path, &final_path).map_err(|e| format!("保存安装包失败: {e}"))?;

    on_progress(UpdateDownloadProgress {
        stage: "launching".into(),
        downloaded_bytes: downloaded,
        total_bytes: Some(downloaded),
        percent: Some(100.0),
        message: "下载完成，正在启动安装程序...".into(),
    });

    Ok(final_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_parsing_and_comparison() {
        assert_eq!(parse_semver("v0.1.4"), Some((0, 1, 4)));
        assert_eq!(parse_semver("0.1.10"), Some((0, 1, 10)));
        assert_eq!(parse_semver("V1.2.3-beta.1"), Some((1, 2, 3)));
        assert!(is_newer_version("0.1.4", "v0.1.5"));
        assert!(is_newer_version("0.1.9", "v0.1.10"));
        assert!(!is_newer_version("0.1.4", "v0.1.4"));
        assert!(!is_newer_version("0.2.0", "v0.1.9"));
    }

    #[test]
    fn release_url_validation_and_tag_extraction() {
        assert!(is_allowed_download_url(
            "https://github.com/Aetik-yue/remoaster/releases/download/v0.1.5/Remoaster_0.1.5_x64-setup.exe"
        ));
        assert!(is_allowed_download_url(
            "https://objects.githubusercontent.com/github-production-release-asset/foo"
        ));
        assert!(!is_allowed_download_url("http://github.com/Aetik-yue/remoaster/releases/download/v0.1.5/a.exe"));
        assert!(!is_allowed_download_url("https://evil.example.com/setup.exe"));

        assert_eq!(
            extract_tag_from_release_url("https://github.com/Aetik-yue/remoaster/releases/tag/v0.1.4"),
            Some("v0.1.4".to_string())
        );
    }

    #[test]
    fn api_json_parsing_picks_setup_installer_and_portable_zip() {
        let json = r###"{
            "tag_name": "v0.2.0",
            "name": "Remoaster v0.2.0",
            "body": "## 更新说明\n- 新增检查更新",
            "html_url": "https://github.com/Aetik-yue/remoaster/releases/tag/v0.2.0",
            "published_at": "2026-12-18T12:00:00Z",
            "assets": [
                {
                    "name": "Remoaster_0.2.0_x64-portable.zip",
                    "browser_download_url": "https://github.com/Aetik-yue/remoaster/releases/download/v0.2.0/Remoaster_0.2.0_x64-portable.zip",
                    "size": 4800000
                },
                {
                    "name": "Remoaster_0.2.0_x64-setup.exe",
                    "browser_download_url": "https://github.com/Aetik-yue/remoaster/releases/download/v0.2.0/Remoaster_0.2.0_x64-setup.exe",
                    "size": 3500000
                }
            ]
        }"###;
        let res = build_result_from_api_json("0.1.4", json).unwrap();
        assert!(res.has_update);
        assert_eq!(res.latest_version, "0.2.0");
        assert_eq!(res.installer_name.as_deref(), Some("Remoaster_0.2.0_x64-setup.exe"));
        assert_eq!(res.installer_size, Some(3500000));
        assert!(res.portable_url.is_some());
    }

    #[test]
    #[ignore = "requires live internet access to github.com"]
    fn live_wininet_check_for_updates() {
        let res = check_for_updates_blocking().expect("live GitHub update check should succeed");
        println!("Live check_for_updates result: {res:?}");
        assert!(!res.latest_version.is_empty());
        assert!(res.installer_url.is_some());
    }
}
