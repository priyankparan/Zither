use crate::model::{parse_artist_title, parse_duration_text, Playlist, Track};
use crate::store::{LibraryStore, OAuthClientCredentials, OAuthTokens};
use rand::Rng;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::{self, BufRead, Write};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use url::Url;

const YTM_BASE: &str = "https://music.youtube.com/youtubei/v1";
const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const DEVICE_CODE_URL: &str = "https://oauth2.googleapis.com/device/code";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const YTM_SCOPE: &str = "https://www.googleapis.com/auth/youtube";
const YTM_SONGS_SEARCH_PARAMS: &str = "EgWKAQIIAWoMEA4QChADEAQQCRAF";

#[derive(Debug, Clone)]
pub struct DeviceCodeInfo {
    pub verification_url: String,
    pub open_url: String,
    pub user_code: String,
    pub device_code: String,
    pub interval: u64,
    pub expires_in: u64,
    pub browser_opened: bool,
}

#[derive(Debug, Clone)]
pub struct YtmPlaylistItemRef {
    pub video_id: String,
    pub set_video_id: Option<String>,
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn innertube_context() -> Value {
    json!({
        "client": {
            "clientName": "WEB_REMIX",
            "clientVersion": "1.20241120.01.00",
            "hl": "en",
            "gl": "US"
        },
        "user": {
            "lockedSafetyMode": false
        }
    })
}

fn sha256_bytes(input: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let mut msg = input.to_vec();
    let bit_len = (input.len() as u64) * 8;
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, b) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (dst, add) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *dst = dst.wrapping_add(add);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn base64url_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        }
    }
    out
}

fn random_urlsafe(len: usize) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";
    let mut rng = rand::thread_rng();
    (0..len)
        .map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char)
        .collect()
}

pub fn parse_loopback_code(http_request: &str, expected_state: &str) -> Result<String, String> {
    let first_line = http_request.lines().next().unwrap_or("");
    let target = first_line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| "Malformed OAuth callback request".to_string())?;
    let url = Url::parse(&format!("http://127.0.0.1{target}"))
        .map_err(|e| format!("Invalid OAuth callback URL: {e}"))?;
    if let Some((_, err)) = url.query_pairs().find(|(k, _)| k == "error") {
        return Err(format!("Google OAuth denied: {err}"));
    }
    let state = url
        .query_pairs()
        .find(|(k, _)| k == "state")
        .map(|(_, v)| v.to_string())
        .unwrap_or_default();
    if state != expected_state {
        return Err("OAuth state mismatch (CSRF check failed)".to_string());
    }
    url.query_pairs()
        .find(|(k, _)| k == "code")
        .map(|(_, v)| v.to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "OAuth callback missing code".to_string())
}

pub fn open_browser_url(url: &str) -> bool {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return false;
    }
    for bin in ["xdg-open", "gio", "sensible-browser"] {
        let mut cmd = Command::new(bin);
        if bin == "gio" {
            cmd.arg("open");
        }
        cmd.arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Ok(mut child) = cmd.spawn() {
            // Do not block the UI; verify it didn't immediately fail with exit code != 0
            std::thread::sleep(Duration::from_millis(25));
            match child.try_wait() {
                Ok(Some(status)) => {
                    if status.success() {
                        return true;
                    }
                }
                Ok(None) => return true,
                Err(_) => {}
            }
        }
    }
    false
}

#[derive(Clone)]
pub struct YTMusicClient {
    http: reqwest::Client,
    store: LibraryStore,
    tokens: Arc<Mutex<Option<OAuthTokens>>>,
    last_error: Arc<Mutex<Option<String>>>,
}

impl YTMusicClient {
    pub fn new(store: LibraryStore) -> Self {
        let loaded = store.load_oauth_tokens();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent("Mozilla/5.0 (X11; Linux x86_64) Zither/0.2")
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            http,
            store,
            tokens: Arc::new(Mutex::new(loaded)),
            last_error: Arc::new(Mutex::new(None)),
        }
    }

    pub fn is_authenticated(&self) -> bool {
        self.tokens
            .lock()
            .map(|g| g.as_ref().is_some_and(|t| !t.access_token.is_empty()))
            .unwrap_or(false)
    }

    pub fn reload_from_disk(&self) -> bool {
        let loaded = self.store.load_oauth_tokens();
        let ok = loaded.is_some();
        if let Ok(mut g) = self.tokens.lock() {
            *g = loaded;
        }
        ok
    }

    pub fn set_last_error(&self, err: Option<String>) {
        if let Ok(mut g) = self.last_error.lock() {
            *g = err;
        }
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().ok().and_then(|g| g.clone())
    }

    pub fn disconnect(&self) {
        if let Ok(mut g) = self.tokens.lock() {
            *g = None;
        }
        self.set_last_error(None);
        self.store.delete_oauth_tokens();
    }

    pub async fn run_loopback_oauth(&self) -> Result<(), String> {
        let creds = self
            .store
            .load_client_credentials()
            .ok_or_else(|| "Missing Google OAuth Client ID & Secret".to_string())?;
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("Failed to bind localhost OAuth port: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("Failed to read OAuth port: {e}"))?
            .port();
        let redirect_uri = format!("http://127.0.0.1:{port}");

        let state = random_urlsafe(24);
        let code_verifier = random_urlsafe(64);
        let code_challenge = base64url_encode(&sha256_bytes(code_verifier.as_bytes()));

        let mut auth_url = Url::parse(AUTH_URL).map_err(|e| format!("Invalid auth URL: {e}"))?;
        auth_url
            .query_pairs_mut()
            .append_pair("client_id", creds.client_id.trim())
            .append_pair("redirect_uri", &redirect_uri)
            .append_pair("response_type", "code")
            .append_pair("scope", YTM_SCOPE)
            .append_pair("access_type", "offline")
            .append_pair("prompt", "consent")
            .append_pair("state", &state)
            .append_pair("code_challenge", &code_challenge)
            .append_pair("code_challenge_method", "S256");

        if !open_browser_url(auth_url.as_str()) {
            return Err("Could not open browser for Google OAuth".to_string());
        }

        let (mut stream, _) = tokio::time::timeout(Duration::from_secs(300), listener.accept())
            .await
            .map_err(|_| "Timed out waiting for Google OAuth browser callback".to_string())?
            .map_err(|e| format!("OAuth callback accept failed: {e}"))?;

        let mut buf = [0u8; 4096];
        let n = stream
            .read(&mut buf)
            .await
            .map_err(|e| format!("Failed reading OAuth callback: {e}"))?;
        let req_text = String::from_utf8_lossy(&buf[..n]);
        let code_res = parse_loopback_code(&req_text, &state);

        let body = if code_res.is_ok() {
            "<html><body><h2>Zither connected to YouTube Music!</h2><p>You can close this tab and return to Zither.</p></body></html>"
        } else {
            "<html><body><h2>Zither OAuth failed</h2><p>Check the Zither terminal for details.</p></body></html>"
        };
        let http_resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(http_resp.as_bytes()).await;
        let _ = stream.shutdown().await;

        let code = code_res?;
        let resp = self
            .http
            .post(TOKEN_URL)
            .form(&[
                ("client_id", creds.client_id.as_str()),
                ("client_secret", creds.client_secret.as_str()),
                ("code", code.as_str()),
                ("grant_type", "authorization_code"),
                ("redirect_uri", redirect_uri.as_str()),
                ("code_verifier", code_verifier.as_str()),
            ])
            .send()
            .await
            .map_err(|e| format!("OAuth token exchange failed: {e}"))?;
        let status = resp.status();
        let data: Value = resp
            .json()
            .await
            .map_err(|e| format!("Invalid OAuth token response: {e}"))?;
        if !status.is_success() {
            let msg = data
                .get("error_description")
                .or_else(|| data.get("error"))
                .and_then(Value::as_str)
                .unwrap_or("OAuth token exchange failed");
            return Err(msg.to_string());
        }
        let access_token = data
            .get("access_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "OAuth response missing access_token".to_string())?
            .to_string();
        let refresh_token = data
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let expires_in = data.get("expires_in").and_then(Value::as_i64);
        let tokens = OAuthTokens {
            access_token,
            refresh_token,
            token_type: data
                .get("token_type")
                .and_then(Value::as_str)
                .map(str::to_string),
            expires_in,
            expires_at: expires_in.map(|sec| {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64 + sec)
                    .unwrap_or(sec)
            }),
            scope: data
                .get("scope")
                .and_then(Value::as_str)
                .map(str::to_string),
        };
        self.store.save_oauth_tokens(&tokens)?;
        if let Ok(mut g) = self.tokens.lock() {
            *g = Some(tokens);
        }
        self.set_last_error(None);
        Ok(())
    }

    pub async fn begin_browser_oauth(&self) -> Result<DeviceCodeInfo, String> {
        let creds = self
            .store
            .load_client_credentials()
            .ok_or_else(|| "Missing Google OAuth Client ID & Secret".to_string())?;

        let resp = self
            .http
            .post(DEVICE_CODE_URL)
            .form(&[
                ("client_id", creds.client_id.as_str()),
                ("scope", YTM_SCOPE),
            ])
            .send()
            .await
            .map_err(|e| format!("OAuth request failed: {e}"))?;

        let status = resp.status();
        let data: Value = resp
            .json()
            .await
            .map_err(|e| format!("Invalid OAuth device code response: {e}"))?;

        if !status.is_success() {
            let msg = data
                .get("error_description")
                .or_else(|| data.get("error"))
                .and_then(Value::as_str)
                .unwrap_or("Failed to obtain OAuth device code");
            return Err(msg.to_string());
        }

        let device_code = data
            .get("device_code")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Failed to obtain OAuth device code".to_string())?
            .to_string();

        let verification_url = data
            .get("verification_url")
            .or_else(|| data.get("verification_uri"))
            .and_then(Value::as_str)
            .unwrap_or("https://www.google.com/device")
            .to_string();
        let user_code = data
            .get("user_code")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        let open_url = if let Some(complete) = data
            .get("verification_url_complete")
            .and_then(Value::as_str)
            .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        {
            complete.to_string()
        } else if !user_code.is_empty() {
            let mut u = Url::parse(&verification_url)
                .unwrap_or_else(|_| Url::parse("https://www.google.com/device").unwrap());
            u.query_pairs_mut().append_pair("user_code", &user_code);
            u.to_string()
        } else {
            verification_url.clone()
        };

        let interval = data
            .get("interval")
            .and_then(Value::as_u64)
            .unwrap_or(5)
            .max(2);
        let expires_in = data
            .get("expires_in")
            .and_then(Value::as_u64)
            .unwrap_or(1800)
            .max(60);

        let browser_opened = open_browser_url(&open_url);

        Ok(DeviceCodeInfo {
            verification_url,
            open_url,
            user_code,
            device_code,
            interval,
            expires_in,
            browser_opened,
        })
    }

    pub async fn complete_browser_oauth(&self, device_code: &str) -> Result<bool, String> {
        let creds = self
            .store
            .load_client_credentials()
            .ok_or_else(|| "Missing Google OAuth Client ID & Secret".to_string())?;

        let resp = self
            .http
            .post(TOKEN_URL)
            .form(&[
                ("client_id", creds.client_id.as_str()),
                ("client_secret", creds.client_secret.as_str()),
                ("device_code", device_code),
                (
                    "grant_type",
                    "urn:ietf:params:oauth:grant-type:device_code",
                ),
            ])
            .send()
            .await
            .map_err(|e| format!("Token exchange failed: {e}"))?;

        let data: Value = resp
            .json()
            .await
            .map_err(|e| format!("Invalid OAuth token response: {e}"))?;

        if let Some(err) = data.get("error").and_then(Value::as_str) {
            let lower = err.to_lowercase();
            if lower == "authorization_pending" || lower == "slow_down" {
                return Ok(false);
            }
            let desc = data
                .get("error_description")
                .and_then(Value::as_str)
                .unwrap_or(err);
            return Err(desc.to_string());
        }

        let Some(access_token) = data.get("access_token").and_then(Value::as_str) else {
            return Ok(false);
        };
        let expires_in = data.get("expires_in").and_then(Value::as_i64);
        let tokens = OAuthTokens {
            access_token: access_token.to_string(),
            refresh_token: data
                .get("refresh_token")
                .and_then(Value::as_str)
                .map(str::to_string),
            token_type: data
                .get("token_type")
                .and_then(Value::as_str)
                .map(str::to_string),
            expires_in,
            expires_at: expires_in.map(|secs| now_unix() + secs),
            scope: data
                .get("scope")
                .and_then(Value::as_str)
                .map(str::to_string),
        };

        self.store.save_oauth_tokens(&tokens)?;
        if let Ok(mut g) = self.tokens.lock() {
            *g = Some(tokens);
        }
        self.set_last_error(None);
        Ok(true)
    }

    async fn refresh_token(&self, creds: &OAuthClientCredentials, refresh_tok: &str) -> Result<String, String> {
        let resp = self
            .http
            .post(TOKEN_URL)
            .form(&[
                ("client_id", creds.client_id.as_str()),
                ("client_secret", creds.client_secret.as_str()),
                ("refresh_token", refresh_tok),
                ("grant_type", "refresh_token"),
            ])
            .send()
            .await
            .map_err(|e| format!("Token refresh failed: {e}"))?;

        let status = resp.status();
        let data: Value = resp
            .json()
            .await
            .map_err(|e| format!("Invalid refresh response: {e}"))?;

        if !status.is_success() {
            let msg = data
                .get("error_description")
                .or_else(|| data.get("error"))
                .and_then(Value::as_str)
                .unwrap_or("OAuth token refresh rejected");
            return Err(msg.to_string());
        }

        let new_access = data
            .get("access_token")
            .and_then(Value::as_str)
            .ok_or_else(|| "Missing access_token in refresh response".to_string())?
            .to_string();
        let expires_in = data.get("expires_in").and_then(Value::as_i64);

        let updated = {
            let mut guard = self
                .tokens
                .lock()
                .map_err(|_| "Token lock poisoned".to_string())?;
            let existing_refresh = guard
                .as_ref()
                .and_then(|t| t.refresh_token.clone())
                .unwrap_or_else(|| refresh_tok.to_string());
            let new_tok = OAuthTokens {
                access_token: new_access.clone(),
                refresh_token: data
                    .get("refresh_token")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or(Some(existing_refresh)),
                token_type: data
                    .get("token_type")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| guard.as_ref().and_then(|t| t.token_type.clone())),
                expires_in,
                expires_at: expires_in.map(|s| now_unix() + s),
                scope: guard.as_ref().and_then(|t| t.scope.clone()),
            };
            *guard = Some(new_tok.clone());
            new_tok
        };

        let _ = self.store.save_oauth_tokens(&updated);
        Ok(new_access)
    }

    async fn access_token(&self, force_refresh: bool) -> Result<String, String> {
        let current = self
            .tokens
            .lock()
            .map_err(|_| "Token lock poisoned".to_string())?
            .clone()
            .ok_or_else(|| "Not connected to YouTube Music".to_string())?;

        let expired = current
            .expires_at
            .is_some_and(|exp| exp <= now_unix() + 60);

        if force_refresh || expired {
            if let (Some(creds), Some(ref_tok)) = (
                self.store.load_client_credentials(),
                current.refresh_token.as_deref(),
            ) {
                return self.refresh_token(&creds, ref_tok).await;
            }
        }

        Ok(current.access_token)
    }

    async fn innertube_post(&self, endpoint: &str, mut body: Value, require_auth: bool) -> Result<Value, String> {
        if let Some(obj) = body.as_object_mut() {
            obj.entry("context").or_insert_with(innertube_context);
        }

        let url = format!("{YTM_BASE}/{endpoint}?prettyPrint=false");
        let mut token = if require_auth {
            Some(self.access_token(false).await?)
        } else {
            self.access_token(false).await.ok()
        };

        for attempt in 0..2 {
            let mut req = self
                .http
                .post(&url)
                .header("Origin", "https://music.youtube.com")
                .header("Referer", "https://music.youtube.com/")
                .header("Content-Type", "application/json")
                .json(&body);

            if let Some(tok) = &token {
                req = req
                    .header("Authorization", format!("Bearer {tok}"))
                    .header("X-Goog-AuthUser", "0");
            }

            let resp = req
                .send()
                .await
                .map_err(|e| format!("YouTube Music request error: {e}"))?;

            if resp.status().as_u16() == 401 && attempt == 0 && token.is_some() {
                if let Ok(refreshed) = self.access_token(true).await {
                    token = Some(refreshed);
                    continue;
                }
            }

            if !resp.status().is_success() {
                let code = resp.status();
                let txt = resp.text().await.unwrap_or_default();
                return Err(format!("YouTube Music HTTP {code}: {}", txt.chars().take(180).collect::<String>()));
            }

            return resp
                .json::<Value>()
                .await
                .map_err(|e| format!("Invalid YouTube Music JSON: {e}"));
        }

        Err("YouTube Music authorization failed".to_string())
    }

    pub async fn search_songs(&self, query: &str, limit: usize) -> Result<Vec<Track>, String> {
        let resp = self
            .innertube_post(
                "search",
                json!({
                    "query": query,
                    "params": YTM_SONGS_SEARCH_PARAMS,
                }),
                false,
            )
            .await?;

        let mut tracks = Vec::new();
        let mut seen = HashSet::new();
        collect_renderer_tracks(&resp, &mut tracks, &mut seen, limit);
        Ok(tracks)
    }

    pub async fn get_radio_tracks(&self, seed_id: &str, limit: usize) -> Result<Vec<Track>, String> {
        let mut tracks = Vec::new();
        let mut seen = HashSet::new();
        seen.insert(seed_id.to_string());

        if let Ok(resp) = self
            .innertube_post(
                "next",
                json!({
                    "videoId": seed_id,
                    "playlistId": format!("RDAMVM{seed_id}"),
                    "isAudioOnly": true,
                }),
                false,
            )
            .await
        {
            collect_radio_tracks(&resp, &mut tracks, &mut seen, limit);
        }

        if !tracks.is_empty() {
            return Ok(tracks);
        }

        let url = format!("https://music.youtube.com/watch?v={seed_id}&list=RDAMVM{seed_id}");
        let fallback = tokio::task::spawn_blocking(move || search_via_ytdlp(&url, limit + 1))
            .await
            .map_err(|e| format!("Radio worker failed: {e}"))??;
        Ok(fallback
            .into_iter()
            .filter(|t| t.id != seed_id && t.duration.is_none_or(|d| d <= 900))
            .take(limit)
            .collect())
    }

    pub async fn get_playlist_tracks(&self, playlist_id: &str, limit: usize) -> Result<Vec<(Track, Option<String>)>, String> {
        let browse_id = if playlist_id.starts_with("VL")
            || playlist_id.starts_with("FE")
            || playlist_id == "LM"
        {
            playlist_id.to_string()
        } else {
            format!("VL{playlist_id}")
        };

        let resp = self
            .innertube_post(
                "browse",
                json!({ "browseId": browse_id }),
                self.is_authenticated(),
            )
            .await?;

        let mut items = Vec::new();
        let mut seen = HashSet::new();
        collect_renderer_tracks_with_set_id(&resp, &mut items, &mut seen, limit);
        Ok(items)
    }

    pub async fn sync_all(&self) -> Result<(Vec<Track>, Vec<Track>, Vec<Playlist>), String> {
        if !self.is_authenticated() {
            return Err("Not connected to YouTube Music".to_string());
        }

        let liked_resp = self
            .innertube_post("browse", json!({ "browseId": "FEmusic_liked_videos" }), true)
            .await?;
        let mut liked_tracks = Vec::new();
        let mut seen_liked = HashSet::new();
        collect_renderer_tracks(&liked_resp, &mut liked_tracks, &mut seen_liked, 100);

        let hist_resp = self
            .innertube_post("browse", json!({ "browseId": "FEmusic_history" }), true)
            .await?;
        let mut hist_tracks = Vec::new();
        let mut seen_hist = HashSet::new();
        collect_renderer_tracks(&hist_resp, &mut hist_tracks, &mut seen_hist, 50);

        let lib_resp = self
            .innertube_post("browse", json!({ "browseId": "FEmusic_liked_playlists" }), true)
            .await?;
        let mut playlist_metas = Vec::new();
        collect_playlist_metas(&lib_resp, &mut playlist_metas);

        let mut remote_playlists = Vec::new();
        for (pl_id, title) in playlist_metas.into_iter().take(50) {
            if pl_id == "LM" || pl_id == "SE" || pl_id.is_empty() || title.is_empty() {
                continue;
            }
            let tracks = match self.get_playlist_tracks(&pl_id, 100).await {
                Ok(items) => items.into_iter().map(|(t, _)| t).collect(),
                Err(_) => Vec::new(),
            };
            remote_playlists.push(Playlist {
                name: title,
                remote_id: Some(pl_id),
                tracks,
            });
        }

        self.set_last_error(None);
        Ok((liked_tracks, hist_tracks, remote_playlists))
    }

    pub async fn rate_song(&self, video_id: &str, like: bool) -> Result<(), String> {
        let endpoint = if like { "like/like" } else { "like/removelike" };
        self.innertube_post(
            endpoint,
            json!({ "target": { "videoId": video_id } }),
            true,
        )
        .await?;
        Ok(())
    }

    pub async fn create_playlist(
        &self,
        title: &str,
        description: &str,
        video_ids: &[String],
    ) -> Result<Option<String>, String> {
        let mut body = json!({
            "title": title,
            "description": description,
            "privacyStatus": "PRIVATE"
        });
        if !video_ids.is_empty() {
            if let Some(obj) = body.as_object_mut() {
                obj.insert("videoIds".to_string(), json!(video_ids));
            }
        }
        let resp = self
            .innertube_post("playlist/create", body, true)
            .await?;
        Ok(resp
            .get("playlistId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string))
    }

    pub async fn delete_playlist(&self, playlist_id: &str) -> Result<(), String> {
        self.innertube_post(
            "playlist/delete",
            json!({ "playlistId": playlist_id }),
            true,
        )
        .await?;
        Ok(())
    }

    pub async fn add_playlist_items(
        &self,
        playlist_id: &str,
        video_ids: &[String],
    ) -> Result<(), String> {
        if video_ids.is_empty() {
            return Ok(());
        }
        let actions: Vec<Value> = video_ids
            .iter()
            .map(|vid| json!({ "action": "ACTION_ADD_VIDEO", "addedVideoId": vid }))
            .collect();
        self.innertube_post(
            "browse/edit_playlist",
            json!({ "playlistId": playlist_id, "actions": actions }),
            true,
        )
        .await?;
        Ok(())
    }

    pub async fn remove_playlist_item(&self, playlist_id: &str, video_id: &str) -> Result<(), String> {
        let items = self.get_playlist_tracks(playlist_id, 100).await?;
        let actions: Vec<Value> = items
            .into_iter()
            .filter(|(t, set_id)| t.id == video_id && set_id.is_some())
            .map(|(t, set_id)| {
                json!({
                    "action": "ACTION_REMOVE_VIDEO",
                    "removedVideoId": t.id,
                    "setVideoId": set_id.unwrap()
                })
            })
            .collect();
        if actions.is_empty() {
            return Ok(());
        }
        self.innertube_post(
            "browse/edit_playlist",
            json!({ "playlistId": playlist_id, "actions": actions }),
            true,
        )
        .await?;
        Ok(())
    }

    pub async fn record_history_item(&self, video_id: &str) -> Result<(), String> {
        if !self.is_authenticated() {
            return Ok(());
        }
        let resp = self
            .innertube_post("player", json!({ "videoId": video_id }), true)
            .await?;
        let Some(base_url) = resp
            .pointer("/playbackTracking/videostatsPlaybackUrl/baseUrl")
            .and_then(Value::as_str)
        else {
            return Ok(());
        };
        let tok = self.access_token(false).await?;
        let mut url = Url::parse(base_url).map_err(|e| format!("Invalid tracking URL: {e}"))?;
        url.query_pairs_mut()
            .append_pair("ver", "2")
            .append_pair("c", "WEB_REMIX")
            .append_pair("cpn", "Zither0000000001");
        let _ = self
            .http
            .get(url)
            .header("Authorization", format!("Bearer {tok}"))
            .header("Origin", "https://music.youtube.com")
            .send()
            .await;
        Ok(())
    }

    pub async fn run_cli_oauth(&self) -> Result<(), String> {
        if self.store.load_client_credentials().is_none() {
            println!("YouTube Music OAuth setup (Google Cloud 'Desktop app' or 'TVs and Limited Input' client)");
            let stdin = io::stdin();
            let mut lines = stdin.lock().lines();
            print!("Client ID: ");
            let _ = io::stdout().flush();
            let cid = lines
                .next()
                .transpose()
                .map_err(|e| e.to_string())?
                .unwrap_or_default()
                .trim()
                .to_string();
            print!("Client Secret: ");
            let _ = io::stdout().flush();
            let csec = lines
                .next()
                .transpose()
                .map_err(|e| e.to_string())?
                .unwrap_or_default()
                .trim()
                .to_string();
            self.store.save_client_credentials(&cid, &csec)?;
        }

        let info = match self.begin_browser_oauth().await {
            Ok(i) => i,
            Err(err) => {
                let lower = err.to_lowercase();
                if lower.contains("unauthorized_client")
                    || lower.contains("not enabled")
                    || lower.contains("invalid")
                {
                    println!("Using Desktop Loopback OAuth — opening browser...");
                    self.run_loopback_oauth().await?;
                    println!("YouTube Music connected!");
                    return Ok(());
                }
                return Err(err);
            }
        };
        if info.browser_opened {
            println!("Browser opened for Google OAuth authorization.");
        } else {
            println!("Open this URL in your browser: {}", info.open_url);
        }
        println!("Verification URL: {}", info.verification_url);
        println!("User Code: {}", info.user_code);
        println!("Waiting for authorization...");

        let deadline = tokio::time::Instant::now() + Duration::from_secs(info.expires_in);
        while tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_secs(info.interval)).await;
            if self.complete_browser_oauth(&info.device_code).await? {
                println!(
                    "Connected! OAuth token saved to {}",
                    self.store.data_dir().join("oauth.json").display()
                );
                return Ok(());
            }
        }
        Err("OAuth code expired before authorization completed".to_string())
    }
}

pub async fn search_tracks(
    query: &str,
    limit: usize,
    ytmusic: Option<&YTMusicClient>,
) -> Result<Vec<Track>, String> {
    let target = query.trim();
    if target.is_empty() {
        return Ok(Vec::new());
    }

    if let Some(client) = ytmusic {
        if target.starts_with("http://") || target.starts_with("https://") {
            if let Ok(url) = Url::parse(target) {
                if let Some((_, pl_id)) = url.query_pairs().find(|(k, _)| k == "list") {
                    if let Ok(items) = client.get_playlist_tracks(&pl_id, limit.max(100)).await {
                        if !items.is_empty() {
                            return Ok(items.into_iter().map(|(t, _)| t).collect());
                        }
                    }
                }
            }
        } else {
            if let Ok(res) = client.search_songs(target, limit).await {
                if !res.is_empty() {
                    return Ok(res);
                }
            }
        }
    }

    let query_owned = target.to_string();
    tokio::task::spawn_blocking(move || search_via_ytdlp(&query_owned, limit))
        .await
        .map_err(|e| format!("Search worker failed: {e}"))?
}

fn search_via_ytdlp(target: &str, limit: usize) -> Result<Vec<Track>, String> {
    let is_url = target.starts_with("http://") || target.starts_with("https://");
    let ytdlp_target = if is_url {
        target.to_string()
    } else {
        format!("ytsearch{limit}:{target} official audio")
    };

    let out = Command::new("yt-dlp")
        .args([
            &ytdlp_target,
            "--flat-playlist",
            "--dump-single-json",
            "--no-warnings",
            "--no-cache-dir",
        ])
        .output()
        .map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                "yt-dlp not found in PATH".to_string()
            } else {
                format!("Failed to launch yt-dlp: {e}")
            }
        })?;

    let stdout = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() || stdout.trim().is_empty() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let msg = stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("yt-dlp failed");
        return Err(msg.to_string());
    }

    parse_ytdlp_json_str(&stdout)
}

pub fn parse_ytdlp_json_str(raw: &str) -> Result<Vec<Track>, String> {
    let data: Value =
        serde_json::from_str(raw).map_err(|_| "Invalid JSON response from yt-dlp".to_string())?;
    let Some(obj) = data.as_object() else {
        return Ok(Vec::new());
    };

    let entries: Vec<&Value> = if let Some(arr) = obj.get("entries").and_then(Value::as_array) {
        arr.iter().collect()
    } else if obj.get("id").is_some() {
        vec![&data]
    } else {
        Vec::new()
    };

    let mut tracks = Vec::new();
    for entry in entries {
        let Some(eobj) = entry.as_object() else {
            continue;
        };
        let Some(vid_val) = eobj.get("id") else {
            continue;
        };
        let vid = match vid_val {
            Value::String(s) => s.trim().to_string(),
            Value::Number(n) => n.to_string(),
            _ => continue,
        };
        if vid.is_empty() {
            continue;
        }
        let url_str = eobj
            .get("url")
            .and_then(Value::as_str)
            .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
            .map(str::to_string)
            .unwrap_or_else(|| format!("https://www.youtube.com/watch?v={vid}"));

        let raw_title = eobj
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or(&vid);
        let channel = eobj
            .get("channel")
            .or_else(|| eobj.get("uploader"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let (artist, title) = parse_artist_title(raw_title, channel);

        let duration = match eobj.get("duration") {
            Some(Value::Number(n)) => n
                .as_u64()
                .or_else(|| n.as_f64().filter(|f| f.is_finite() && *f >= 0.0).map(|f| f as u64)),
            _ => None,
        };

        tracks.push(Track {
            id: vid,
            title,
            artist,
            url: url_str,
            duration,
        });
    }
    Ok(tracks)
}

fn join_runs_text(val: &Value) -> String {
    let Some(runs) = val.get("runs").and_then(Value::as_array) else {
        return String::new();
    };
    runs.iter()
        .filter_map(|r| r.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("")
}

pub fn parse_innertube_responsive_item(item: &Value) -> Option<(Track, Option<String>)> {
    if !item.is_object() {
        return None;
    }
    let video_id = item
        .pointer("/playlistItemData/videoId")
        .or_else(|| item.pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId"))
        .or_else(|| item.pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text/runs/0/navigationEndpoint/watchEndpoint/videoId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();

    let set_video_id = item
        .pointer("/playlistItemData/playlistSetVideoId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let title = item
        .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text")
        .map(join_runs_text)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| video_id.clone());

    let mut artists = Vec::new();
    let mut duration = None;

    if let Some(runs) = item
        .pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text/runs")
        .and_then(Value::as_array)
    {
        for run in runs {
            let text = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
            if text.is_empty() || text == "•" || text == "·" || text == "&" || text == "," {
                continue;
            }
            let has_browse = run
                .pointer("/navigationEndpoint/browseEndpoint/browseId")
                .and_then(Value::as_str)
                .is_some();
            if let Some(parsed_dur) = parse_duration_text(text) {
                duration = Some(parsed_dur);
            } else if has_browse || artists.is_empty() {
                if !text.ends_with("views") && !text.ends_with("plays") {
                    artists.push(text.to_string());
                }
            }
        }
    }

    if duration.is_none() {
        if let Some(fixed_cols) = item.get("fixedColumns").and_then(Value::as_array) {
            for col in fixed_cols {
                if let Some(text) = col.pointer("/musicResponsiveListItemFixedColumnRenderer/text") {
                    let s = join_runs_text(text);
                    if let Some(d) = parse_duration_text(&s) {
                        duration = Some(d);
                        break;
                    }
                }
            }
        }
    }

    let artist = if artists.is_empty() {
        "Unknown".to_string()
    } else {
        artists.join(", ")
    };

    Some((
        Track {
            id: video_id.clone(),
            title,
            artist,
            url: format!("https://music.youtube.com/watch?v={video_id}"),
            duration,
        },
        set_video_id,
    ))
}

fn parse_playlist_panel_video_renderer(item: &Value) -> Option<Track> {
    let vid = item.get("videoId")?.as_str()?.trim();
    if vid.is_empty() {
        return None;
    }
    let title = item
        .get("title")
        .map(join_runs_text)
        .unwrap_or_default()
        .trim()
        .to_string();
    if title.is_empty() {
        return None;
    }
    let artist = item
        .get("longBylineText")
        .or_else(|| item.get("shortBylineText"))
        .and_then(|v| v.get("runs"))
        .and_then(Value::as_array)
        .and_then(|runs| {
            runs.iter()
                .filter_map(|r| r.get("text").and_then(Value::as_str))
                .map(str::trim)
                .find(|s| !s.is_empty() && *s != "•" && *s != ",")
                .map(str::to_string)
        })
        .unwrap_or_else(|| "YouTube Music".to_string());
    let duration = item
        .get("lengthText")
        .map(join_runs_text)
        .and_then(|s| parse_duration_text(&s));
    if duration.is_some_and(|d| d > 900) {
        return None;
    }
    Some(Track {
        id: vid.to_string(),
        title,
        artist,
        url: format!("https://music.youtube.com/watch?v={vid}"),
        duration,
    })
}

fn collect_radio_tracks(
    node: &Value,
    out: &mut Vec<Track>,
    seen: &mut HashSet<String>,
    limit: usize,
) {
    if out.len() >= limit {
        return;
    }
    match node {
        Value::Object(map) => {
            if let Some(item) = map.get("playlistPanelVideoRenderer") {
                if let Some(track) = parse_playlist_panel_video_renderer(item) {
                    if seen.insert(track.id.clone()) {
                        out.push(track);
                        if out.len() >= limit {
                            return;
                        }
                    }
                }
            }
            for v in map.values() {
                collect_radio_tracks(v, out, seen, limit);
                if out.len() >= limit {
                    return;
                }
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_radio_tracks(v, out, seen, limit);
                if out.len() >= limit {
                    return;
                }
            }
        }
        _ => {}
    }
}

fn collect_renderer_tracks(
    node: &Value,
    out: &mut Vec<Track>,
    seen: &mut HashSet<String>,
    limit: usize,
) {
    if out.len() >= limit {
        return;
    }
    match node {
        Value::Object(map) => {
            if let Some(item) = map.get("musicResponsiveListItemRenderer") {
                if let Some((track, _)) = parse_innertube_responsive_item(item) {
                    if seen.insert(track.id.clone()) {
                        out.push(track);
                        if out.len() >= limit {
                            return;
                        }
                    }
                }
            }
            for v in map.values() {
                collect_renderer_tracks(v, out, seen, limit);
                if out.len() >= limit {
                    return;
                }
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_renderer_tracks(v, out, seen, limit);
                if out.len() >= limit {
                    return;
                }
            }
        }
        _ => {}
    }
}

fn collect_renderer_tracks_with_set_id(
    node: &Value,
    out: &mut Vec<(Track, Option<String>)>,
    seen: &mut HashSet<String>,
    limit: usize,
) {
    if out.len() >= limit {
        return;
    }
    match node {
        Value::Object(map) => {
            if let Some(item) = map.get("musicResponsiveListItemRenderer") {
                if let Some((track, set_id)) = parse_innertube_responsive_item(item) {
                    if seen.insert(track.id.clone()) {
                        out.push((track, set_id));
                        if out.len() >= limit {
                            return;
                        }
                    }
                }
            }
            for v in map.values() {
                collect_renderer_tracks_with_set_id(v, out, seen, limit);
                if out.len() >= limit {
                    return;
                }
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_renderer_tracks_with_set_id(v, out, seen, limit);
                if out.len() >= limit {
                    return;
                }
            }
        }
        _ => {}
    }
}

fn collect_playlist_metas(node: &Value, out: &mut Vec<(String, String)>) {
    match node {
        Value::Object(map) => {
            if let Some(item) = map.get("musicTwoRowItemRenderer") {
                let browse_id = item
                    .pointer("/navigationEndpoint/browseEndpoint/browseId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if let Some(pl_id) = browse_id.strip_prefix("VL") {
                    let title = item
                        .get("title")
                        .map(join_runs_text)
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    if !pl_id.is_empty() && !title.is_empty() {
                        out.push((pl_id.to_string(), title));
                    }
                }
            }
            for v in map.values() {
                collect_playlist_metas(v, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_playlist_metas(v, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_s256_and_state_validation_work() {
        let verifier = b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = base64url_encode(&sha256_bytes(verifier));
        assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");

        let ok_req = "GET /?code=abc123&state=xyz HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n";
        assert_eq!(parse_loopback_code(ok_req, "xyz").unwrap(), "abc123");

        let bad_req = "GET /?code=abc123&state=wrong HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n";
        assert!(parse_loopback_code(bad_req, "xyz")
            .unwrap_err()
            .contains("CSRF"));
    }

    #[test]
    fn parses_ytm_radio_panel_and_filters_long_compilations() {
        let song = serde_json::json!({
            "videoId": "abc123",
            "title": { "runs": [{ "text": "Yellow" }] },
            "longBylineText": { "runs": [{ "text": "Coldplay" }, { "text": " • " }, { "text": "Parachutes" }] },
            "lengthText": { "runs": [{ "text": "4:27" }] }
        });
        let track = parse_playlist_panel_video_renderer(&song).expect("valid song");
        assert_eq!(track.artist, "Coldplay");
        assert_eq!(track.title, "Yellow");
        assert_eq!(track.duration, Some(267));
        assert_eq!(track.url, "https://music.youtube.com/watch?v=abc123");

        let compilation = serde_json::json!({
            "videoId": "long999",
            "title": { "runs": [{ "text": "3 Hour Chill Mix" }] },
            "longBylineText": { "runs": [{ "text": "Random Channel" }] },
            "lengthText": { "runs": [{ "text": "3:00:00" }] }
        });
        assert!(parse_playlist_panel_video_renderer(&compilation).is_none());
    }
}
