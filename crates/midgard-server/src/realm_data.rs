//! Realm data from git: a shallow, sparse checkout of `db/`, `conf/`, `npc/`, `src/config/` and `src/custom/` (YAML
//! databases, rates, monster spawns, renewal switch). MidgardCP never needs the rest of an rAthena tree.
//!
//! A token for private repositories is passed to git as an HTTP header through `GIT_CONFIG_*` environment variables:
//! it is never written to `.git/config`, never part of the URL and never on the command line.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use base64::Engine;
use midgard_core::{RealmConfig, config::RealmData};
use tokio::process::Command;

const SPARSE: &[&str] = &["db", "conf", "npc", "src/config", "src/custom"];
const GIT_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Synced {
    pub commit: String,
    /// `false` when the checkout was already at that commit.
    pub changed: bool,
}

/// Syncs a realm whose data source is git; other sources are left alone (`Ok(None)`).
pub async fn sync_realm(realm: &RealmConfig) -> Result<Option<Synced>> {
    let Some(RealmData::Git {
        url,
        branch,
        token_env,
        checkout,
        ..
    }) = &realm.data
    else {
        return Ok(None);
    };
    let dir = checkout
        .as_deref()
        .context("git checkout directory not resolved")?;
    // An empty variable means "no token" (public repository; compose files always pass the variable).
    let token = match token_env {
        Some(var) => Some(
            std::env::var(var).with_context(|| format!("realm {}: {var} is not set", realm.id))?,
        )
        .filter(|t| !t.trim().is_empty()),
        None => None,
    };
    sync(url, branch, token.as_deref(), dir)
        .await
        .map(Some)
        .with_context(|| format!("realm {}: git sync", realm.id))
}

pub async fn sync(url: &str, branch: &str, token: Option<&str>, dir: &Path) -> Result<Synced> {
    if branch.starts_with('-') || url.starts_with('-') {
        bail!("invalid url or branch");
    }
    let before = if dir.join(".git").exists() {
        head(dir).await.ok()
    } else {
        None
    };
    if before.is_none() {
        if dir.exists() {
            tokio::fs::remove_dir_all(dir)
                .await
                .with_context(|| format!("clean {}", dir.display()))?;
        }
        if let Some(parent) = dir.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let d = dir.to_string_lossy().into_owned();
        git(
            None,
            token,
            &[
                "clone",
                "--depth",
                "1",
                "--filter=blob:none",
                "--sparse",
                "--single-branch",
                "--branch",
                branch,
                "--",
                url,
                &d,
            ],
        )
        .await?;
        let mut args = vec!["sparse-checkout", "set"];
        args.extend_from_slice(SPARSE);
        git(Some(dir), None, &args).await?;
    } else {
        git(
            Some(dir),
            token,
            &["fetch", "--depth", "1", "origin", branch],
        )
        .await?;
        git(
            Some(dir),
            None,
            &["reset", "--hard", "--quiet", "FETCH_HEAD"],
        )
        .await?;
    }
    let commit = head(dir).await?;
    Ok(Synced {
        changed: before.as_deref() != Some(commit.as_str()),
        commit,
    })
}

async fn head(dir: &Path) -> Result<String> {
    Ok(git(Some(dir), None, &["rev-parse", "HEAD"])
        .await?
        .trim()
        .to_string())
}

async fn git(dir: Option<&Path>, token: Option<&str>, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new("git");
    if let Some(d) = dir {
        cmd.arg("-C").arg(d);
    }
    cmd.args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(t) = token {
        let basic = base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{t}"));
        cmd.env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "http.extraHeader")
            .env(
                "GIT_CONFIG_VALUE_0",
                format!("Authorization: Basic {basic}"),
            );
    }
    let out = tokio::time::timeout(GIT_TIMEOUT, cmd.output())
        .await
        .context("git timed out")?
        .context("cannot run git (is it installed?)")?;
    if !out.status.success() {
        let mut err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if let Some(t) = token {
            err = err.replace(t, "<token>");
        }
        bail!("git {} failed: {err}", args.first().unwrap_or(&""));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn run(dir: &Path, args: &[&str]) {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }

    #[tokio::test]
    async fn sparse_clone_then_incremental_fetch() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        for f in [
            "db/item_db.yml",
            "conf/battle_athena.conf",
            "src/config/renewal.hpp",
            "src/custom/defines_pre.hpp",
            "src/map/map.cpp",
            "npc/x.txt",
            "doc/x.txt",
        ] {
            let p = src.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "v1").unwrap();
        }
        run(&src, &["init", "-q", "-b", "development"]).await;
        run(&src, &["config", "uploadpack.allowFilter", "true"]).await;
        run(&src, &["add", "."]).await;
        run(&src, &["commit", "-q", "-m", "one"]).await;
        let url = format!("file://{}", src.display());
        let dst = tmp.path().join("data/realms/hr");

        let first = sync(&url, "development", None, &dst).await.unwrap();
        assert!(first.changed);
        assert_eq!(
            std::fs::read_to_string(dst.join("db/item_db.yml")).unwrap(),
            "v1"
        );
        assert!(dst.join("src/config/renewal.hpp").exists());
        assert!(
            dst.join("src/custom/defines_pre.hpp").exists(),
            "PRERE can be set here"
        );
        assert!(dst.join("npc/x.txt").exists(), "spawns are in npc/");
        assert!(
            !dst.join("src/map/map.cpp").exists() && !dst.join("doc").exists(),
            "only db, conf, npc, src/config, src/custom"
        );

        let again = sync(&url, "development", None, &dst).await.unwrap();
        assert_eq!(
            again,
            Synced {
                commit: first.commit.clone(),
                changed: false
            }
        );

        std::fs::write(src.join("db/item_db.yml"), "v2").unwrap();
        run(&src, &["commit", "-q", "-am", "two"]).await;
        // A local edit in the checkout must not survive (the checkout mirrors the branch).
        std::fs::write(dst.join("db/item_db.yml"), "local").unwrap();
        let second = sync(&url, "development", None, &dst).await.unwrap();
        assert!(second.changed && second.commit != first.commit);
        assert_eq!(
            std::fs::read_to_string(dst.join("db/item_db.yml")).unwrap(),
            "v2"
        );

        assert!(sync(&url, "--upload-pack=x", None, &dst).await.is_err());
    }

    #[tokio::test]
    async fn token_never_appears_in_errors_or_config() {
        let tmp = tempfile::tempdir().unwrap();
        let dst = tmp.path().join("x");
        let err = sync("file:///does/not/exist", "main", Some("s3cr3t-token"), &dst)
            .await
            .unwrap_err();
        assert!(!format!("{err:#}").contains("s3cr3t-token"));
    }
}
