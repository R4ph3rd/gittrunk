//! `avatars` commands.
use std::collections::HashMap;
use std::time::Duration;

use tauri::Manager;

use crate::avatars::{RepoForge, Sources, MAX_SUBJECTS};
use crate::forge::{remote, tokens};
use crate::ipc::error::{AppError, AppResult, ErrorKind};
use crate::ipc::types::*;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);

#[tauri::command]
#[specta::specta]
pub async fn avatars_get(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::git::GitState>,
    cache: tauri::State<'_, crate::avatars::AvatarCache>,
    subjects: Vec<AvatarSubject>,
    size: u32,
) -> AppResult<Vec<Option<String>>> {
    if subjects.len() > MAX_SUBJECTS {
        return Err(AppError::new(
            ErrorKind::InvalidInput,
            format!("at most {MAX_SUBJECTS} avatars per request"),
        ));
    }
    let mode = match app.path().app_config_dir() {
        Ok(dir) => crate::settings::load(&dir).avatars,
        Err(_) => crate::settings::defaults().avatars,
    };
    if mode == AvatarMode::Off {
        return Ok(vec![None; subjects.len()]);
    }
    let forges = repo_forges(state.inner().clone(), &subjects).await;
    let dir = app.path().app_cache_dir().ok().map(|d| d.join("avatars"));
    let http = crate::http::client(REQUEST_TIMEOUT)?;
    Ok(cache
        .get_many(
            &http,
            dir.as_deref(),
            mode,
            &Sources::default(),
            &forges,
            &subjects,
            size,
        )
        .await)
}

/// The forge of every repository named by a `RepoAuthor` subject. Repositories
/// that are not open or have no GitHub/GitLab remote are left out.
async fn repo_forges(
    state: crate::git::GitState,
    subjects: &[AvatarSubject],
) -> HashMap<String, RepoForge> {
    let mut ids: Vec<String> = subjects
        .iter()
        .filter_map(|s| match s {
            AvatarSubject::RepoAuthor { repo, .. } => Some(repo.clone()),
            _ => None,
        })
        .collect();
    ids.sort();
    ids.dedup();
    if ids.is_empty() {
        return HashMap::new();
    }
    crate::git::blocking(move || {
        Ok(ids
            .into_iter()
            .filter_map(|id| {
                let fr = state
                    .with_repo(&id, |_, r| Ok(remote::detect(&remote::read_remotes(r))))
                    .ok()
                    .flatten()?;
                let token = match fr.kind {
                    ForgeKind::Github => {
                        tokens::resolve(
                            &tokens::SystemTokens,
                            &crate::git::remote::keychain::Keychain,
                            &fr.host,
                        )
                        .0
                    }
                    ForgeKind::Gitlab => None,
                };
                let forge = RepoForge {
                    kind: fr.kind,
                    gitlab_base: format!("https://{}", fr.host),
                    host: fr.host,
                    owner: fr.owner,
                    name: fr.name,
                    token,
                };
                Some((id, forge))
            })
            .collect())
    })
    .await
    .unwrap_or_default()
}
