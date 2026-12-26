//! Builds source adapters for accounts from stored credentials.

use std::sync::Arc;

use second_brain_google::{GoogleApi, GoogleSource, OAuthClient, TokenProvider};
use second_brain_kernel::document::IngestSettings;
use second_brain_kernel::source::Source;
use second_brain_kernel::{AccountKind, Secret};
use second_brain_microsoft::{
    GraphApi, MicrosoftConfig, MicrosoftSource, RefreshSink, TokenProvider as MicrosoftTokens,
};
use second_brain_ondemand::{LocalSource, WebSource};
use second_brain_pipeline::{PipelineError, SourceFactory};
use second_brain_slack::SlackSource;
use second_brain_store::{Account, Catalog, SecretScope};

/// The CLI's source factory.
pub struct Factory;

pub const SLACK_TOKEN: &str = "slack.user_token";
/// The bot token of the digest (ADR-0025). Never used for reading.
pub const SLACK_BOT_TOKEN: &str = "slack.bot_token";
pub const GOOGLE_CLIENT: &str = "google.oauth_client";
pub const GOOGLE_REFRESH: &str = "google.refresh_token";
pub const MICROSOFT_REFRESH: &str = "microsoft.refresh_token";

/// The Google OAuth client of an account (account scope, then global).
pub fn google_client(
    cat: &Catalog,
    account: &Account,
) -> Result<Option<OAuthClient>, PipelineError> {
    let scope = SecretScope::Account(account.id.clone());
    let json = match cat.secret(&scope, GOOGLE_CLIENT)? {
        Some(s) => Some(s),
        None => cat.secret(&SecretScope::Global, GOOGLE_CLIENT)?,
    };
    json.map(|j| {
        OAuthClient::from_json(j.expose()).map_err(|e| PipelineError::Invalid(e.to_string()))
    })
    .transpose()
}

/// Token provider of a Google account, if credentials are stored.
pub fn google_tokens(
    cat: &Catalog,
    account: &Account,
) -> Result<Option<Arc<TokenProvider>>, PipelineError> {
    let Some(client) = google_client(cat, account)? else {
        return Ok(None);
    };
    let refresh: Option<Secret> =
        cat.secret(&SecretScope::Account(account.id.clone()), GOOGLE_REFRESH)?;
    Ok(refresh.map(|r| Arc::new(TokenProvider::new(client, r))))
}

/// Token provider of a Microsoft account, if credentials are stored.
///
/// Entra rotates refresh tokens, so the provider gets a sink that writes each new one
/// to the catalog (through its own connection; the catalog is in WAL mode with a busy
/// timeout) before the access token is used.
pub fn microsoft_tokens(
    cat: &Catalog,
    account: &Account,
) -> Result<Option<Arc<MicrosoftTokens>>, PipelineError> {
    let client = MicrosoftConfig::from_value(&account.config)
        .and_then(|c| c.client())
        .map_err(|e| PipelineError::Invalid(e.to_string()))?;
    let scope = SecretScope::Account(account.id.clone());
    let Some(refresh) = cat.secret(&scope, MICROSOFT_REFRESH)? else {
        return Ok(None);
    };
    let home = cat.home().clone();
    let sink: RefreshSink = Arc::new(move |token: &Secret| {
        let cat = Catalog::open_no_migrate(&home).map_err(|e| e.to_string())?;
        cat.set_secret(&scope, MICROSOFT_REFRESH, token)
            .map_err(|e| e.to_string())
    });
    Ok(Some(Arc::new(MicrosoftTokens::new(client, refresh, sink))))
}

/// The `ingest.*` settings.
pub fn ingest_settings(cat: &Catalog) -> Result<IngestSettings, PipelineError> {
    let d = IngestSettings::default();
    Ok(IngestSettings {
        max_file_bytes: cat.setting_or("ingest.max_file_bytes", d.max_file_bytes)?,
        max_text_chars: cat.setting_or("ingest.max_text_chars", d.max_text_chars)?,
        min_text_chars: cat.setting_or("ingest.min_text_chars", d.min_text_chars)?,
        extract_timeout_secs: cat
            .setting_or("ingest.extract_timeout_secs", d.extract_timeout_secs)?,
        keep_original: cat.setting_or("ingest.keep_original", d.keep_original)?,
        web_timeout_secs: cat.setting_or("ingest.web.timeout_secs", d.web_timeout_secs)?,
        web_max_redirects: cat.setting_or("ingest.web.max_redirects", d.web_max_redirects)?,
        web_allow_private: cat.setting_or("ingest.web.allow_private", d.web_allow_private)?,
        local_deny: cat.setting_or("ingest.local.deny", d.local_deny)?,
    })
}

impl SourceFactory for Factory {
    fn source(
        &self,
        account: &Account,
        cat: &Catalog,
    ) -> Result<Option<Arc<dyn Source>>, PipelineError> {
        match account.kind {
            AccountKind::Slack => {
                let token =
                    cat.secret_or_env(&SecretScope::Account(account.id.clone()), SLACK_TOKEN)?;
                let tz: String = cat.setting_or("slack.day_timezone", "UTC".to_string())?;
                Ok(Some(Arc::new(SlackSource::new(
                    account.ctx(),
                    token,
                    None,
                    tz,
                )?)))
            }
            AccountKind::Google => {
                let api = match google_tokens(cat, account)? {
                    Some(t) => Some(GoogleApi::new(t)?),
                    None => None,
                };
                Ok(Some(Arc::new(GoogleSource::new(
                    account.ctx(),
                    api,
                    ingest_settings(cat)?,
                )?)))
            }
            AccountKind::Microsoft => {
                let api = match microsoft_tokens(cat, account)? {
                    Some(t) => Some(GraphApi::new(t)?),
                    None => None,
                };
                Ok(Some(Arc::new(MicrosoftSource::new(
                    account.ctx(),
                    api,
                    ingest_settings(cat)?,
                ))))
            }
            AccountKind::Local => Ok(Some(Arc::new(LocalSource::new(
                account.ctx(),
                ingest_settings(cat)?,
                cat.home().root().to_path_buf(),
            )))),
            AccountKind::Web => Ok(Some(Arc::new(WebSource::new(
                account.ctx(),
                ingest_settings(cat)?,
            )?))),
            _ => Ok(None),
        }
    }
}
