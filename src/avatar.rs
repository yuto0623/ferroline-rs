//! 作者のアイコンを GitHub から取ってくる（仕様書 9 章: 設定でオンにしたときだけ）。
//!
//! 取り方は 2 つ。
//! 1. メールアドレスが GitHub の noreply アドレス（`12345+name@users.noreply.github.com`）なら、
//!    ユーザー ID から `avatars.githubusercontent.com/u/12345` を取る。送るのは ID だけ。
//! 2. そうでなければ、リモートが GitHub のときに限り、コミットのハッシュから API で作者のアイコンを調べる。
//!    送るのはリポジトリ名（owner/repo）とコミットのハッシュ。
//!
//! 取れた画像は `%APPDATA%\Ferroline\avatars\` に保存し、次からは通信しない。
//! 取れなかった作者も記録しておき、7 日間は問い合わせ直さない。

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::settings::config_dir;

/// 問い合わせに使う User-Agent（GitHub の API は必須）。個人の情報は入れない。
const USER_AGENT: &str = concat!("Ferroline/", env!("CARGO_PKG_VERSION"));
/// 取れなかった作者を問い合わせ直すまでの日数
const RETRY_AFTER_SECS: i64 = 7 * 24 * 60 * 60;
/// 画像の大きさ（px）。丸は 22px 前後なので、高 DPI でも足りる大きさにする。
const SIZE: u32 = 64;

/// GitHub の noreply アドレスからユーザー ID を取り出す。
///
/// `12345+name@users.noreply.github.com` → `Some(12345)`。古い形式（`name@users.noreply.github.com`）は ID がないので None。
pub fn noreply_user_id(email: &str) -> Option<u64> {
    let email = email.trim().to_ascii_lowercase();
    let local = email.strip_suffix("@users.noreply.github.com")?;
    let (id, _name) = local.split_once('+')?;
    id.parse().ok()
}

/// メールアドレスから、保存するファイル名に使う値を作る（FNV-1a、64 bit）。
pub fn cache_key(email: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in email.trim().to_ascii_lowercase().bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// GitHub のリポジトリ（owner, repo）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GitHubRepo {
    pub owner: String,
    pub repo: String,
}

impl GitHubRepo {
    /// `https://github.com/owner/repo` の形から作る。
    pub fn from_page_url(url: &str) -> Option<GitHubRepo> {
        let rest = url.strip_prefix("https://github.com/")?;
        let (owner, repo) = rest.split_once('/')?;
        Some(GitHubRepo {
            owner: owner.to_string(),
            repo: repo.to_string(),
        })
    }
}

/// アイコンを 1 人分取ってくる依頼。
#[derive(Debug, Clone)]
pub struct Request {
    pub email: String,
    /// その作者のコミット（API で引くときに使う）
    pub commit: String,
    pub github: Option<GitHubRepo>,
}

/// 結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// 保存した画像の場所
    Found(PathBuf),
    /// 取れなかった（頭文字のままにする）
    NotFound,
    /// 回数制限などで今は取れない（あとで試す）
    Later,
}

/// 取れなかった作者の記録。
#[derive(Debug, Default, Serialize, Deserialize)]
struct Misses {
    /// キー → 記録した UNIX 時刻
    #[serde(default)]
    misses: HashMap<String, i64>,
}

/// 保存先。
pub struct Cache {
    dir: PathBuf,
}

impl Default for Cache {
    fn default() -> Self {
        Cache::new(config_dir().join("avatars"))
    }
}

impl Cache {
    pub fn new(dir: PathBuf) -> Cache {
        Cache { dir }
    }

    pub fn image_path(&self, email: &str) -> PathBuf {
        self.dir.join(format!("{}.png", cache_key(email)))
    }

    fn misses_path(&self) -> PathBuf {
        self.dir.join("misses.json")
    }

    /// 保存済みの画像があれば、その場所を返す。
    pub fn cached(&self, email: &str) -> Option<PathBuf> {
        let p = self.image_path(email);
        p.exists().then_some(p)
    }

    /// 最近「取れなかった」と記録した作者か。
    pub fn recently_missed(&self, email: &str, now: i64) -> bool {
        let m = self.load_misses();
        matches!(m.misses.get(&cache_key(email)), Some(&t) if now - t < RETRY_AFTER_SECS)
    }

    fn load_misses(&self) -> Misses {
        std::fs::read_to_string(self.misses_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn record_miss(&self, email: &str, now: i64) {
        let mut m = self.load_misses();
        m.misses.insert(cache_key(email), now);
        let _ = std::fs::create_dir_all(&self.dir);
        if let Ok(s) = serde_json::to_string(&m) {
            let _ = std::fs::write(self.misses_path(), s);
        }
    }

    fn store(&self, email: &str, data: &[u8]) -> std::io::Result<PathBuf> {
        std::fs::create_dir_all(&self.dir)?;
        let p = self.image_path(email);
        let tmp = p.with_extension("png.tmp");
        std::fs::write(&tmp, data)?;
        std::fs::rename(&tmp, &p)?;
        Ok(p)
    }
}

/// 通信をまとめる。API の回数制限に当たったら、その後は API を使わない。
pub struct Fetcher {
    agent: ureq::Agent,
    cache: Cache,
    api_blocked: bool,
}

#[derive(Deserialize)]
struct ApiCommit {
    author: Option<ApiUser>,
}

#[derive(Deserialize)]
struct ApiUser {
    avatar_url: String,
}

enum Fetch {
    Ok(Vec<u8>),
    NotFound,
    Limited,
    Failed,
}

impl Fetcher {
    pub fn new(cache: Cache) -> Fetcher {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .user_agent(USER_AGENT)
            .build();
        Fetcher {
            agent: config.into(),
            cache,
            api_blocked: false,
        }
    }

    pub fn cache(&self) -> &Cache {
        &self.cache
    }

    /// 1 人分を取ってくる（保存済みならそれを返す）。
    pub fn fetch(&mut self, req: &Request, now: i64) -> Outcome {
        if let Some(p) = self.cache.cached(&req.email) {
            return Outcome::Found(p);
        }
        if self.cache.recently_missed(&req.email, now) {
            return Outcome::NotFound;
        }

        // 1. noreply アドレス
        if let Some(id) = noreply_user_id(&req.email) {
            let url = format!("https://avatars.githubusercontent.com/u/{id}?s={SIZE}&v=4");
            match self.get_bytes(&url) {
                Fetch::Ok(data) => return self.save(&req.email, &data, now),
                Fetch::NotFound => {}
                Fetch::Limited | Fetch::Failed => return Outcome::Later,
            }
        }

        // 2. コミットから API で引く
        let Some(gh) = &req.github else {
            self.cache.record_miss(&req.email, now);
            return Outcome::NotFound;
        };
        if self.api_blocked {
            return Outcome::Later;
        }
        let api = format!(
            "https://api.github.com/repos/{}/{}/commits/{}",
            gh.owner, gh.repo, req.commit
        );
        let commit: ApiCommit = match self
            .agent
            .get(&api)
            .header("Accept", "application/vnd.github+json")
            .call()
        {
            Ok(mut res) => match res.body_mut().read_json() {
                Ok(c) => c,
                Err(_) => return Outcome::Later,
            },
            Err(ureq::Error::StatusCode(403 | 429)) => {
                self.api_blocked = true;
                return Outcome::Later;
            }
            // 非公開のリポジトリ（404）や、GitHub にないコミット（422）
            Err(ureq::Error::StatusCode(404 | 422)) => {
                self.cache.record_miss(&req.email, now);
                return Outcome::NotFound;
            }
            Err(_) => return Outcome::Later,
        };
        let Some(user) = commit.author else {
            // GitHub のアカウントに結び付いていないメールアドレス
            self.cache.record_miss(&req.email, now);
            return Outcome::NotFound;
        };
        let sep = if user.avatar_url.contains('?') {
            '&'
        } else {
            '?'
        };
        let url = format!("{}{sep}s={SIZE}", user.avatar_url);
        match self.get_bytes(&url) {
            Fetch::Ok(data) => self.save(&req.email, &data, now),
            Fetch::NotFound => {
                self.cache.record_miss(&req.email, now);
                Outcome::NotFound
            }
            Fetch::Limited | Fetch::Failed => Outcome::Later,
        }
    }

    fn save(&self, email: &str, data: &[u8], now: i64) -> Outcome {
        match self.cache.store(email, data) {
            Ok(p) => Outcome::Found(p),
            Err(_) => {
                self.cache.record_miss(email, now);
                Outcome::NotFound
            }
        }
    }

    fn get_bytes(&self, url: &str) -> Fetch {
        match self.agent.get(url).call() {
            Ok(mut res) => match res
                .body_mut()
                .with_config()
                .limit(2 * 1024 * 1024)
                .read_to_vec()
            {
                Ok(v) if !v.is_empty() => Fetch::Ok(v),
                _ => Fetch::Failed,
            },
            Err(ureq::Error::StatusCode(404)) => Fetch::NotFound,
            Err(ureq::Error::StatusCode(403 | 429)) => Fetch::Limited,
            Err(_) => Fetch::Failed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noreply_ids() {
        assert_eq!(
            noreply_user_id("12345+octo@users.noreply.github.com"),
            Some(12345)
        );
        assert_eq!(
            noreply_user_id("12345+Octo@Users.NoReply.GitHub.com"),
            Some(12345)
        );
        assert_eq!(noreply_user_id("octo@users.noreply.github.com"), None);
        assert_eq!(noreply_user_id("someone@example.com"), None);
    }

    #[test]
    fn cache_key_is_stable_and_case_insensitive() {
        assert_eq!(cache_key("A@Example.com"), cache_key(" a@example.com "));
        assert_ne!(cache_key("a@example.com"), cache_key("b@example.com"));
        assert_eq!(cache_key("a@example.com").len(), 16);
    }

    #[test]
    fn misses_expire() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().to_path_buf());
        assert!(!cache.recently_missed("x@example.com", 1000));
        cache.record_miss("x@example.com", 1000);
        assert!(cache.recently_missed("x@example.com", 1000 + 60));
        assert!(!cache.recently_missed("x@example.com", 1000 + RETRY_AFTER_SECS + 1));
    }

    #[test]
    fn github_repo_from_url() {
        assert_eq!(
            GitHubRepo::from_page_url("https://github.com/me/proj"),
            Some(GitHubRepo {
                owner: "me".into(),
                repo: "proj".into()
            })
        );
        assert_eq!(
            GitHubRepo::from_page_url("https://gitlab.com/me/proj"),
            None
        );
    }

    #[test]
    fn no_network_when_cached_or_missed() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().to_path_buf());
        cache.store("hit@example.com", b"png").unwrap();
        cache.record_miss("miss@example.com", 1000);
        let mut f = Fetcher::new(Cache::new(dir.path().to_path_buf()));
        let req = |email: &str| Request {
            email: email.into(),
            commit: "0".repeat(40),
            github: None,
        };
        assert!(matches!(
            f.fetch(&req("hit@example.com"), 1000),
            Outcome::Found(_)
        ));
        assert_eq!(f.fetch(&req("miss@example.com"), 1001), Outcome::NotFound);
        // GitHub でも noreply でもない作者は、通信せずに「なし」と記録する
        assert_eq!(f.fetch(&req("other@example.com"), 1002), Outcome::NotFound);
        assert!(f.cache().recently_missed("other@example.com", 1003));
    }
}
