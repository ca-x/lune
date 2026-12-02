use std::{sync::Arc, time::Duration};

use aimux_core::generate::{GenerateTextOptions, generate_text};
use aimux_provider_utils::{Fetch, FetchError, FetchRequest, FetchResponse};
use aimux_providers::openai::{OpenAIProviderSettings, create_openai};
use axum::{
    Extension, Json,
    extract::{Query, State},
    http::Method,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use super::{
    AppState, Error, Provider, Result, input, invalid_response, services::endpoint,
    settings::string, upstream_error,
};
use crate::{account::User, plugins::ViewerCheck};

pub(crate) const PLUGIN_ID: &str = "ai-recommend";
const LIMIT: usize = 4 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Clone, Copy)]
pub(crate) struct AiRecommendations;

pub(crate) fn validate_settings(raw: &Value, current: &Value) -> Result<()> {
    let new = &raw["AIRecommendConfig"];
    let old = &current["AIRecommendConfig"];
    let old_target = endpoint(string(old, "apiUrl"), "/chat/completions").ok();
    let target = endpoint(string(new, "apiUrl"), "/chat/completions").ok();
    let key = string(new, "apiKey");
    if !key.is_empty()
        && key == string(old, "apiKey")
        && old_target.is_some()
        && target != old_target
    {
        return Err(Error::bad("Enter a new key for the changed model endpoint"));
    }
    if new["enabled"] == true {
        if target.is_none() {
            return Err(Error::bad("Enter an HTTP(S) model service address"));
        }
        if string(new, "model").is_empty()
            || key.is_empty()
            || axum::http::HeaderValue::from_str(key).is_err()
        {
            return Err(Error::bad("Enter a valid AI model and API key"));
        }
    }
    Ok(())
}

struct ChatEndpoint {
    client: &'static reqwest::Client,
    url: Url,
}

#[async_trait::async_trait]
impl Fetch for ChatEndpoint {
    async fn fetch(&self, request: FetchRequest) -> std::result::Result<FetchResponse, FetchError> {
        // Keep the exact legacy endpoint, including any gateway query parameters.
        if request.method != Method::POST
            || request.url.origin() != self.url.origin()
            || request.url.path() != "/chat/completions"
            || request.url.query().is_some()
        {
            return Err(FetchError::Other("Unexpected AI request".into()));
        }
        let unavailable = |_| FetchError::Other("AI provider unavailable".into());
        let too_large = || FetchError::Other("AI provider response exceeded limit".into());
        let mut response = self
            .client
            .post(self.url.clone())
            .headers(request.headers)
            .body(request.body)
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(unavailable)?;
        if response.status().is_redirection() {
            return Err(FetchError::Other(
                "AI provider redirected the request".into(),
            ));
        }
        if response
            .content_length()
            .is_some_and(|size| size > LIMIT as u64)
        {
            return Err(too_large());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(unavailable)? {
            if chunk.len() > LIMIT - bytes.len() {
                return Err(too_large());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(FetchResponse::from_bytes(
            response.status(),
            response.headers().clone(),
            response.url().clone(),
            bytes.into(),
        ))
    }
}

impl AiRecommendations {
    async fn generate(&self, ai: &Value, prompt: &str, instructions: &str) -> Result<String> {
        let url = endpoint(string(ai, "apiUrl"), "/chat/completions")?;
        let unavailable = |_| upstream_error("AI provider unavailable");
        let provider = create_openai(OpenAIProviderSettings {
            base_url: Some(url.origin().ascii_serialization()),
            api_key: Some(string(ai, "apiKey").into()),
            fetch: Some(Arc::new(ChatEndpoint {
                client: crate::integrations::client()?,
                url,
            })),
            ..Default::default()
        })
        .map_err(unavailable)?;
        let model = provider.chat(string(ai, "model"));
        let result = tokio::time::timeout(
            TIMEOUT,
            generate_text(
                &model,
                prompt,
                GenerateTextOptions {
                    instructions: Some(instructions.into()),
                    max_output_tokens: Some(
                        ai["maxTokens"].as_u64().unwrap_or(1200).clamp(1, 8192) as u32,
                    ),
                    temperature: ai["temperature"].as_f64().map(|t| t.clamp(0., 2.)),
                    max_retries: Some(0),
                    ..Default::default()
                },
            ),
        )
        .await
        .map_err(|_| upstream_error("AI provider timed out"))?
        .map_err(unavailable)?;
        let content = result.text();
        let content = content.trim();
        if content.is_empty() {
            return Err(invalid_response());
        }
        Ok(content.to_owned())
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub(super) enum Language {
    #[default]
    Zh,
    En,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Prompt {
    prompt: String,
    #[serde(default)]
    lang: Language,
}

#[derive(Serialize)]
pub(super) struct Recommendation {
    text: String,
}

pub(super) async fn recommend(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(viewer): Query<ViewerCheck>,
    Json(params): Json<Prompt>,
) -> Result<Json<Recommendation>> {
    viewer.verify(&user)?;
    if !crate::plugins::enabled(&state, &user.username, PLUGIN_ID).await? {
        return Err(Error::forbidden());
    }
    let config = Provider::Ai.config(&state).await?;
    let prompt = input(&params.prompt, 2000)?;
    let system = match params.lang {
        Language::Zh => {
            "你是月白的观影推荐助手。用中文推荐符合观众要求的真实电影或电视剧，给出片名、年份及简短理由。"
        }
        Language::En => {
            "You recommend films and TV shows for Lune viewers. Write in English. Give real titles, release years and brief reasons tailored to the viewer's request."
        }
    };
    let service = state.plugins.service::<AiRecommendations>()?;
    Ok(Json(Recommendation {
        text: service
            .generate(&config["AIRecommendConfig"], prompt, system)
            .await?,
    }))
}
